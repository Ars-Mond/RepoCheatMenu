//! Bindings to the embedded Mono runtime used by Unity.
//!
//! Exported `mono_*` functions are resolved once from the runtime module (`mono-2.0-bdwgc.dll`) and wrapped into small handle types: [`Image`], [`Class`] and [`Method`].
//! The module also knows the memory layout of the few managed types the mod reads directly: strings, arrays, `List<T>` and `Dictionary<TKey, TValue>`.
//! Game classes are described on top of these handles in [`crate::game::classes`] and engine classes in [`crate::game::unity`].

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fmt;
use std::num::NonZeroUsize;
use std::ptr::NonNull;
use std::sync::OnceLock;

use hudhook::windows::Win32::Foundation::{CloseHandle, HMODULE};
use hudhook::windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use hudhook::windows::Win32::System::LibraryLoader::GetProcAddress;
use hudhook::windows::core::PCSTR;

/// Declares opaque runtime types that are only handled through pointers.
macro_rules! opaque {
    ($($(#[$attr:meta])* $name:ident;)*) => {$(
        $(#[$attr])*
        #[repr(C)]
        pub(crate) struct $name {
            _opaque: [u8; 0],
        }
    )*};
}

opaque! {
    /// Opaque `MonoDomain`.
    MonoDomain;
    /// Opaque `MonoAssembly`.
    MonoAssembly;
    /// Opaque `MonoImage`.
    MonoImage;
    /// Opaque `MonoClass`.
    MonoClass;
    /// Opaque `MonoClassField`.
    MonoClassField;
    /// Opaque `MonoMethod`.
    MonoMethod;
    /// Opaque `MonoMethodSignature`.
    MonoMethodSignature;
    /// Opaque `MonoType`.
    MonoType;
    /// Opaque `MonoVTable`.
    MonoVTable;
    /// Opaque `MonoThread`.
    MonoThread;
}

/// Header of every managed object; game objects are only handled through pointers to it.
#[repr(C)]
pub(crate) struct MonoObject {
    _vtable: *mut MonoVTable,
    _sync: *mut c_void,
}

/// Raw pointer to a managed object.
pub(crate) type ObjPtr = *mut MonoObject;

/// `System.Boolean` as laid out in managed memory and passed by JIT code.
///
/// It is read as `u8` rather than `bool`, because any byte other than 0 or 1 would be undefined behaviour for a Rust `bool`.
pub(crate) type MonoBool = u8;

/// Size of [`MonoObject`]: offset of the first field of a boxed value or of a managed object.
pub(crate) const OBJECT_HEADER: usize = size_of::<MonoObject>();

/// `FIELD_ATTRIBUTE_STATIC` from ECMA-335 II.23.1.5.
const FIELD_ATTRIBUTE_STATIC: u32 = 0x0010;

/// Offset of `MonoString::length`; the UTF-16 characters follow it.
const STRING_LENGTH_OFFSET: usize = OBJECT_HEADER;
/// Offset of `MonoArray::max_length`.
const ARRAY_LENGTH_OFFSET: usize = OBJECT_HEADER + size_of::<usize>();
/// Offset of the first element of a `MonoArray`; elements are 8-byte aligned.
const ARRAY_DATA_OFFSET: usize = OBJECT_HEADER + 2 * size_of::<usize>();

type GFunc = unsafe extern "C" fn(data: *mut c_void, user_data: *mut c_void);

/// Error raised while looking up runtime metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MonoError {
    /// The runtime does not export the named function.
    MissingExport(&'static CStr),
    /// The root domain does not exist yet.
    NoDomain,
    /// No loaded assembly has the given image name.
    AssemblyNotFound(&'static CStr),
    /// The class does not exist in the image.
    ClassNotFound {
        namespace: &'static CStr,
        name: &'static CStr,
    },
    /// The class has no field with the given name.
    FieldNotFound {
        class: &'static CStr,
        field: &'static CStr,
    },
    /// The field is expected to be static but is not, or vice versa.
    FieldKindMismatch {
        class: &'static CStr,
        field: &'static CStr,
    },
    /// The class has no method matching the name and the query.
    MethodNotFound {
        class: &'static CStr,
        method: &'static CStr,
    },
    /// The JIT failed to compile the method or produce its thunk.
    CompileFailed {
        class: &'static CStr,
        method: &'static CStr,
    },
    /// The runtime could not create the class vtable or reflection object.
    TypeUnavailable(&'static CStr),
    /// Several bindings failed; every failure is listed.
    Multiple(Vec<MonoError>),
}

impl MonoError {
    /// Combines the results of several independent resolutions, keeping every error.
    ///
    /// # Errors
    ///
    /// Returns the single error, or [`MonoError::Multiple`] if more than one resolution failed.
    pub(crate) fn collect(
        results: impl IntoIterator<Item = Result<(), MonoError>>,
    ) -> Result<(), MonoError> {
        let mut errors: Vec<MonoError> = results
            .into_iter()
            .filter_map(Result::err)
            .flat_map(|error| match error {
                MonoError::Multiple(inner) => inner,
                single => vec![single],
            })
            .collect();
        match errors.len() {
            0 => Ok(()),
            1 => Err(errors.remove(0)),
            _ => Err(MonoError::Multiple(errors)),
        }
    }
}

impl fmt::Display for MonoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingExport(name) => write!(f, "runtime export {name:?} not found"),
            Self::NoDomain => write!(f, "mono root domain is not created yet"),
            Self::AssemblyNotFound(name) => write!(f, "assembly {name:?} is not loaded"),
            Self::ClassNotFound { namespace, name } => {
                write!(f, "class {namespace:?}.{name:?} not found")
            }
            Self::FieldNotFound { class, field } => {
                write!(f, "field {class:?}.{field:?} not found")
            }
            Self::FieldKindMismatch { class, field } => {
                write!(
                    f,
                    "field {class:?}.{field:?} has unexpected static/instance kind"
                )
            }
            Self::MethodNotFound { class, method } => {
                write!(f, "method {class:?}.{method:?} not found")
            }
            Self::CompileFailed { class, method } => {
                write!(f, "failed to compile {class:?}.{method:?}")
            }
            Self::TypeUnavailable(class) => write!(f, "runtime type of {class:?} is unavailable"),
            Self::Multiple(errors) => {
                write!(f, "{} bindings failed:", errors.len())?;
                errors
                    .iter()
                    .try_for_each(|error| write!(f, "\n  - {error}"))
            }
        }
    }
}

impl std::error::Error for MonoError {}

/// Function table of the Mono embedding API.
pub(crate) struct Api {
    pub(crate) runtime_invoke_ptr: *mut c_void,
    runtime_invoke:
        unsafe extern "C" fn(*mut MonoMethod, *mut c_void, *mut *mut c_void, *mut ObjPtr) -> ObjPtr,
    get_root_domain: unsafe extern "C" fn() -> *mut MonoDomain,
    get_object_class: unsafe extern "C" fn() -> *mut MonoClass,
    thread_attach: unsafe extern "C" fn(*mut MonoDomain) -> *mut MonoThread,
    thread_detach: unsafe extern "C" fn(*mut MonoThread),
    assembly_foreach: unsafe extern "C" fn(GFunc, *mut c_void),
    assembly_get_image: unsafe extern "C" fn(*mut MonoAssembly) -> *mut MonoImage,
    image_get_name: unsafe extern "C" fn(*mut MonoImage) -> *const c_char,
    class_from_name:
        unsafe extern "C" fn(*mut MonoImage, *const c_char, *const c_char) -> *mut MonoClass,
    class_get_field_from_name:
        unsafe extern "C" fn(*mut MonoClass, *const c_char) -> *mut MonoClassField,
    class_get_method_from_name:
        unsafe extern "C" fn(*mut MonoClass, *const c_char, c_int) -> *mut MonoMethod,
    class_get_methods: unsafe extern "C" fn(*mut MonoClass, *mut *mut c_void) -> *mut MonoMethod,
    class_get_parent: unsafe extern "C" fn(*mut MonoClass) -> *mut MonoClass,
    class_get_type: unsafe extern "C" fn(*mut MonoClass) -> *mut MonoType,
    class_get_element_class: unsafe extern "C" fn(*mut MonoClass) -> *mut MonoClass,
    class_array_element_size: unsafe extern "C" fn(*mut MonoClass) -> c_int,
    class_vtable: unsafe extern "C" fn(*mut MonoDomain, *mut MonoClass) -> *mut MonoVTable,
    vtable_get_static_field_data: unsafe extern "C" fn(*mut MonoVTable) -> *mut c_void,
    field_get_offset: unsafe extern "C" fn(*mut MonoClassField) -> u32,
    field_get_flags: unsafe extern "C" fn(*mut MonoClassField) -> u32,
    field_static_get_value: unsafe extern "C" fn(*mut MonoVTable, *mut MonoClassField, *mut c_void),
    compile_method: unsafe extern "C" fn(*mut MonoMethod) -> *mut c_void,
    method_get_unmanaged_thunk: unsafe extern "C" fn(*mut MonoMethod) -> *mut c_void,
    method_get_name: unsafe extern "C" fn(*mut MonoMethod) -> *const c_char,
    method_signature: unsafe extern "C" fn(*mut MonoMethod) -> *mut MonoMethodSignature,
    signature_get_return_type: unsafe extern "C" fn(*mut MonoMethodSignature) -> *mut MonoType,
    signature_get_params:
        unsafe extern "C" fn(*mut MonoMethodSignature, *mut *mut c_void) -> *mut MonoType,
    type_get_name: unsafe extern "C" fn(*mut MonoType) -> *mut c_char,
    type_get_object: unsafe extern "C" fn(*mut MonoDomain, *mut MonoType) -> ObjPtr,
    free: unsafe extern "C" fn(*mut c_void),
    object_new: unsafe extern "C" fn(*mut MonoDomain, *mut MonoClass) -> ObjPtr,
    object_get_class: unsafe extern "C" fn(ObjPtr) -> *mut MonoClass,
    runtime_object_init: unsafe extern "C" fn(ObjPtr),
    value_box: unsafe extern "C" fn(*mut MonoDomain, *mut MonoClass, *mut c_void) -> ObjPtr,
    string_new: unsafe extern "C" fn(*mut MonoDomain, *const c_char) -> ObjPtr,
    array_new: unsafe extern "C" fn(*mut MonoDomain, *mut MonoClass, usize) -> ObjPtr,
    gc_wbarrier_set_arrayref: unsafe extern "C" fn(ObjPtr, *mut c_void, ObjPtr),
    gchandle_new: unsafe extern "C" fn(ObjPtr, MonoBool) -> GcHandle,
    gchandle_new_weakref: unsafe extern "C" fn(ObjPtr, MonoBool) -> GcHandle,
    gchandle_get_target: unsafe extern "C" fn(GcHandle) -> ObjPtr,
    gchandle_free: unsafe extern "C" fn(GcHandle),
}

/// A GC handle of the `mono_gchandle_*_v2` functions.
///
/// Unity's Mono hands out handles as addresses inside its handle pages. The legacy `mono_gchandle_*` functions take and return them as `uint32_t`, which cuts off the upper half on 64-bit and makes the runtime read a wrong address.
type GcHandle = usize;

// SAFETY: the table only holds addresses of runtime exports, which are immutable and callable from any thread attached to the runtime.
unsafe impl Send for Api {}
// SAFETY: see the `Send` impl; the table is never mutated after construction.
unsafe impl Sync for Api {}

static API: OnceLock<Api> = OnceLock::new();

/// Finds the Mono runtime module among the modules of the current process.
///
/// Unity ships it as `mono-2.0-bdwgc.dll`, but the name has changed between versions, so any module whose name contains `mono` is accepted.
pub(crate) fn find_runtime_module() -> Option<HMODULE> {
    // SAFETY: a module snapshot of the current process has no preconditions; the handle is closed below.
    let snapshot = unsafe {
        CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, std::process::id())
    }
    .ok()?;

    let mut entry = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = None;
    // SAFETY: `entry.dwSize` is initialized as the API requires and `snapshot` is a valid snapshot handle.
    let mut ok = unsafe { Module32FirstW(snapshot, &mut entry) }.is_ok();
    while ok {
        let len = entry
            .szModule
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szModule.len());
        let name = String::from_utf16_lossy(&entry.szModule[..len]).to_ascii_lowercase();
        if name.contains("mono") {
            found = Some(entry.hModule);
            break;
        }
        // SAFETY: same as for Module32FirstW.
        ok = unsafe { Module32NextW(snapshot, &mut entry) }.is_ok();
    }

    // SAFETY: `snapshot` is owned by this function and not used afterwards.
    let _ = unsafe { CloseHandle(snapshot) };
    found
}

/// Reinterprets an export address as the function pointer type `F`.
///
/// # Safety
///
/// `ptr` must be the address of a function whose signature and calling convention are those of `F`.
unsafe fn fn_from_ptr<F: Copy>(ptr: *mut c_void) -> F {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    // SAFETY: the caller guarantees that `F` describes the function at `ptr`; the sizes are checked above.
    unsafe { std::mem::transmute_copy::<*mut c_void, F>(&ptr) }
}

/// Resolves the Mono API from `module` and stores it for [`api`].
///
/// # Errors
///
/// Returns [`MonoError::MissingExport`] if the module lacks one of the required exports.
pub(crate) fn load(module: HMODULE) -> Result<(), MonoError> {
    let proc = |name: &'static CStr| -> Result<*mut c_void, MonoError> {
        // SAFETY: `module` is a loaded module handle and `name` is NUL-terminated.
        unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }
            .map(|f| f as *mut c_void)
            .ok_or(MonoError::MissingExport(name))
    };

    macro_rules! resolve {
        ($name:literal) => {{
            let ptr = proc($name)?;
            // SAFETY: the export is a C function of the Mono embedding API whose signature matches the destination field type.
            unsafe { fn_from_ptr(ptr) }
        }};
    }

    let api = Api {
        runtime_invoke_ptr: proc(c"mono_runtime_invoke")?,
        runtime_invoke: resolve!(c"mono_runtime_invoke"),
        get_root_domain: resolve!(c"mono_get_root_domain"),
        get_object_class: resolve!(c"mono_get_object_class"),
        thread_attach: resolve!(c"mono_thread_attach"),
        thread_detach: resolve!(c"mono_thread_detach"),
        assembly_foreach: resolve!(c"mono_assembly_foreach"),
        assembly_get_image: resolve!(c"mono_assembly_get_image"),
        image_get_name: resolve!(c"mono_image_get_name"),
        class_from_name: resolve!(c"mono_class_from_name"),
        class_get_field_from_name: resolve!(c"mono_class_get_field_from_name"),
        class_get_method_from_name: resolve!(c"mono_class_get_method_from_name"),
        class_get_methods: resolve!(c"mono_class_get_methods"),
        class_get_parent: resolve!(c"mono_class_get_parent"),
        class_get_type: resolve!(c"mono_class_get_type"),
        class_get_element_class: resolve!(c"mono_class_get_element_class"),
        class_array_element_size: resolve!(c"mono_class_array_element_size"),
        class_vtable: resolve!(c"mono_class_vtable"),
        vtable_get_static_field_data: resolve!(c"mono_vtable_get_static_field_data"),
        field_get_offset: resolve!(c"mono_field_get_offset"),
        field_get_flags: resolve!(c"mono_field_get_flags"),
        field_static_get_value: resolve!(c"mono_field_static_get_value"),
        compile_method: resolve!(c"mono_compile_method"),
        method_get_unmanaged_thunk: resolve!(c"mono_method_get_unmanaged_thunk"),
        method_get_name: resolve!(c"mono_method_get_name"),
        method_signature: resolve!(c"mono_method_signature"),
        signature_get_return_type: resolve!(c"mono_signature_get_return_type"),
        signature_get_params: resolve!(c"mono_signature_get_params"),
        type_get_name: resolve!(c"mono_type_get_name"),
        type_get_object: resolve!(c"mono_type_get_object"),
        free: resolve!(c"mono_free"),
        object_new: resolve!(c"mono_object_new"),
        object_get_class: resolve!(c"mono_object_get_class"),
        runtime_object_init: resolve!(c"mono_runtime_object_init"),
        value_box: resolve!(c"mono_value_box"),
        string_new: resolve!(c"mono_string_new"),
        array_new: resolve!(c"mono_array_new"),
        gc_wbarrier_set_arrayref: resolve!(c"mono_gc_wbarrier_set_arrayref"),
        gchandle_new: resolve!(c"mono_gchandle_new_v2"),
        gchandle_new_weakref: resolve!(c"mono_gchandle_new_weakref_v2"),
        gchandle_get_target: resolve!(c"mono_gchandle_get_target_v2"),
        gchandle_free: resolve!(c"mono_gchandle_free_v2"),
    };
    // A repeated load keeps the first table; both point into the same module.
    let _ = API.set(api);
    Ok(())
}

/// Returns the API table.
///
/// # Panics
///
/// Panics if [`load`] has not succeeded. Startup calls it before anything else touches the runtime.
pub(crate) fn api() -> &'static Api {
    API.get()
        .expect("mono::load runs before any other runtime access")
}

/// Returns the root application domain.
///
/// # Errors
///
/// Returns [`MonoError::NoDomain`] if the runtime has not created it yet.
pub(crate) fn root_domain() -> Result<NonNull<MonoDomain>, MonoError> {
    // SAFETY: mono_get_root_domain has no preconditions.
    NonNull::new(unsafe { (api().get_root_domain)() }).ok_or(MonoError::NoDomain)
}

/// Registration of the calling thread with the runtime; the thread is detached when the guard is dropped.
pub(crate) struct AttachedThread(NonNull<MonoThread>);

impl Drop for AttachedThread {
    fn drop(&mut self) {
        // SAFETY: the thread was attached by `attach_current_thread` on this same thread; the guard is `!Send` because it holds a raw pointer.
        unsafe { (api().thread_detach)(self.0.as_ptr()) };
    }
}

/// Registers the calling thread with the runtime. Required before touching managed objects from a non-Unity thread.
///
/// # Errors
///
/// Returns [`MonoError::NoDomain`] if the root domain does not exist yet or the runtime refuses to attach the thread.
pub(crate) fn attach_current_thread() -> Result<AttachedThread, MonoError> {
    let domain = root_domain()?;
    // SAFETY: `domain` is the live root domain.
    let thread = unsafe { (api().thread_attach)(domain.as_ptr()) };
    NonNull::new(thread)
        .map(AttachedThread)
        .ok_or(MonoError::NoDomain)
}

/// Returns the name of a method, or an empty string if the runtime returns none.
///
/// # Safety
///
/// `method` must be a valid `MonoMethod` pointer.
pub(crate) unsafe fn method_name<'a>(method: *mut MonoMethod) -> &'a CStr {
    // SAFETY: the caller guarantees that `method` is valid; the runtime returns a pointer to metadata that lives as long as the image.
    let name = unsafe { (api().method_get_name)(method) };
    if name.is_null() {
        c""
    } else {
        // SAFETY: a non-null name is a NUL-terminated string owned by the runtime.
        unsafe { CStr::from_ptr(name) }
    }
}

/// Returns the full name of a type, e.g. `System.Int32` or `UnityEngine.Component[]`.
///
/// # Safety
///
/// `ty` must be a valid `MonoType` pointer.
unsafe fn type_name(ty: *mut MonoType) -> String {
    let api = api();
    // SAFETY: the caller guarantees `ty` is valid; the result is a g_malloc'ed C string or null.
    let raw = unsafe { (api.type_get_name)(ty) };
    if raw.is_null() {
        return String::new();
    }
    // SAFETY: a non-null result is NUL-terminated.
    let name = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: the string was allocated by the runtime and is released exactly once.
    unsafe { (api.free)(raw.cast()) };
    name
}

/// Builds the signature string of a method in the form `Return(Param1,Param2)`.
///
/// # Safety
///
/// `method` must be a valid `MonoMethod` pointer.
unsafe fn method_signature(method: *mut MonoMethod) -> String {
    let api = api();
    // SAFETY: `method` is valid; its signature is owned by the runtime.
    let sig = unsafe { (api.method_signature)(method) };
    if sig.is_null() {
        return String::new();
    }
    // SAFETY: `sig` is a live signature.
    let mut text = unsafe { type_name((api.signature_get_return_type)(sig)) };
    text.push('(');
    let mut iter: *mut c_void = std::ptr::null_mut();
    let mut first = true;
    loop {
        // SAFETY: `iter` is the opaque cursor required by mono_signature_get_params.
        let param = unsafe { (api.signature_get_params)(sig, &mut iter) };
        if param.is_null() {
            break;
        }
        if !first {
            text.push(',');
        }
        first = false;
        // SAFETY: `param` was returned by the runtime for this signature.
        text.push_str(&unsafe { type_name(param) });
    }
    text.push(')');
    text
}

/// How to choose among overloads of a method.
#[derive(Clone, Copy, Debug)]
pub(crate) enum MethodQuery {
    /// The first method with this many parameters; `-1` matches any overload.
    Params(c_int),
    /// The method whose signature, as built by `Return(Param1,Param2)` from runtime type names, equals the string.
    Signature(&'static str),
}

/// Matches any overload.
pub(crate) const ANY: MethodQuery = MethodQuery::Params(-1);

/// A loaded assembly image.
#[derive(Clone, Copy)]
pub(crate) struct Image(NonNull<MonoImage>);

impl Image {
    /// Finds a loaded assembly by its image name, e.g. `Assembly-CSharp`.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::AssemblyNotFound`] if no loaded assembly has that name.
    pub(crate) fn find(name: &'static CStr) -> Result<Self, MonoError> {
        struct Search {
            name: &'static CStr,
            found: *mut MonoImage,
        }

        unsafe extern "C" fn visit(assembly: *mut c_void, user_data: *mut c_void) {
            // SAFETY: `user_data` is the `Search` passed to mono_assembly_foreach below and outlives the call.
            let search = unsafe { &mut *user_data.cast::<Search>() };
            if !search.found.is_null() {
                return;
            }
            let api = api();
            // SAFETY: the runtime passes a live assembly to the callback.
            let image = unsafe { (api.assembly_get_image)(assembly.cast()) };
            if image.is_null() {
                return;
            }
            // SAFETY: `image` is a live image; its name is a runtime-owned C string.
            let image_name = unsafe { (api.image_get_name)(image) };
            // SAFETY: checked for null; the string is NUL-terminated.
            if !image_name.is_null() && unsafe { CStr::from_ptr(image_name) } == search.name {
                search.found = image;
            }
        }

        let mut search = Search {
            name,
            found: std::ptr::null_mut(),
        };
        // SAFETY: `visit` matches GFunc and only dereferences `search` during this call.
        unsafe { (api().assembly_foreach)(visit, (&raw mut search).cast()) };
        NonNull::new(search.found)
            .map(Self)
            .ok_or(MonoError::AssemblyNotFound(name))
    }

    /// Finds a class in this image. Nested classes use `Outer/Inner` names.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::ClassNotFound`] if the class does not exist.
    pub(crate) fn class(
        self,
        namespace: &'static CStr,
        name: &'static CStr,
    ) -> Result<Class, MonoError> {
        // SAFETY: the image is live and both strings are NUL-terminated.
        let class =
            unsafe { (api().class_from_name)(self.0.as_ptr(), namespace.as_ptr(), name.as_ptr()) };
        NonNull::new(class)
            .map(|ptr| Class { ptr, name })
            .ok_or(MonoError::ClassNotFound { namespace, name })
    }
}

/// A managed class.
#[derive(Clone, Copy)]
pub(crate) struct Class {
    ptr: NonNull<MonoClass>,
    name: &'static CStr,
}

impl Class {
    /// Raw class pointer.
    pub(crate) fn raw(self) -> *mut MonoClass {
        self.ptr.as_ptr()
    }

    /// The `MonoType` describing this class; reflection objects point to it.
    pub(crate) fn mono_type(self) -> *mut MonoType {
        // SAFETY: the class is live.
        unsafe { (api().class_get_type)(self.ptr.as_ptr()) }
    }

    /// Size of one element of an array of this class: the unboxed size for value types, a pointer for reference types.
    pub(crate) fn array_element_size(self) -> usize {
        // SAFETY: the class is live.
        usize::try_from(unsafe { (api().class_array_element_size)(self.ptr.as_ptr()) }).unwrap_or(0)
    }

    /// Returns the class vtable in the root domain, creating it (and running the static constructor) if needed.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::NoDomain`] or [`MonoError::TypeUnavailable`].
    pub(crate) fn vtable(self) -> Result<*mut MonoVTable, MonoError> {
        let domain = root_domain()?;
        // SAFETY: domain and class are live.
        let vtable = unsafe { (api().class_vtable)(domain.as_ptr(), self.ptr.as_ptr()) };
        if vtable.is_null() {
            Err(MonoError::TypeUnavailable(self.name))
        } else {
            Ok(vtable)
        }
    }

    /// Returns the `System.Type` object of this class, as passed to `GetComponent(Type)`.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::NoDomain`] or [`MonoError::TypeUnavailable`].
    pub(crate) fn type_object(self) -> Result<ObjPtr, MonoError> {
        let domain = root_domain()?;
        // SAFETY: domain and type are live; the runtime caches reflection objects per domain, so the object stays alive.
        let object = unsafe { (api().type_get_object)(domain.as_ptr(), self.mono_type()) };
        if object.is_null() {
            Err(MonoError::TypeUnavailable(self.name))
        } else {
            Ok(object)
        }
    }

    fn field(self, name: &'static CStr) -> Result<(*mut MonoClassField, bool), MonoError> {
        // SAFETY: the class is live and `name` is NUL-terminated.
        let field = unsafe { (api().class_get_field_from_name)(self.ptr.as_ptr(), name.as_ptr()) };
        if field.is_null() {
            return Err(MonoError::FieldNotFound {
                class: self.name,
                field: name,
            });
        }
        // SAFETY: `field` was just returned by the runtime for this class.
        let is_static = unsafe { (api().field_get_flags)(field) } & FIELD_ATTRIBUTE_STATIC != 0;
        Ok((field, is_static))
    }

    /// Returns the byte offset of an instance field from the start of the object (the object header included).
    ///
    /// Base classes are searched too.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::FieldNotFound`] or [`MonoError::FieldKindMismatch`] if the field is missing or static.
    pub(crate) fn field_offset(self, name: &'static CStr) -> Result<usize, MonoError> {
        let (field, is_static) = self.field(name)?;
        if is_static {
            return Err(MonoError::FieldKindMismatch {
                class: self.name,
                field: name,
            });
        }
        // SAFETY: `field` belongs to this class.
        Ok(unsafe { (api().field_get_offset)(field) } as usize)
    }

    /// Returns the offset of a field of a value type within its unboxed data.
    ///
    /// # Errors
    ///
    /// Same as [`Class::field_offset`].
    pub(crate) fn value_field_offset(self, name: &'static CStr) -> Result<usize, MonoError> {
        // The runtime reports value type field offsets as if the value were boxed.
        Ok(self.field_offset(name)?.saturating_sub(OBJECT_HEADER))
    }

    /// Returns the address of a static field's storage.
    ///
    /// The class vtable is created on demand, which may run the static constructor, so call this from a thread attached to the runtime.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::FieldNotFound`], [`MonoError::FieldKindMismatch`], [`MonoError::NoDomain`] or [`MonoError::TypeUnavailable`].
    pub(crate) fn static_field_address(self, name: &'static CStr) -> Result<usize, MonoError> {
        let (field, is_static) = self.field(name)?;
        if !is_static {
            return Err(MonoError::FieldKindMismatch {
                class: self.name,
                field: name,
            });
        }
        let vtable = self.vtable()?;
        // SAFETY: `vtable` is live. Static data of the Boehm GC used by Unity never moves, so the address stays valid.
        let data = unsafe { (api().vtable_get_static_field_data)(vtable) };
        if data.is_null() {
            return Err(MonoError::TypeUnavailable(self.name));
        }
        // SAFETY: `field` belongs to this class.
        let offset = unsafe { (api().field_get_offset)(field) } as usize;
        Ok(data as usize + offset)
    }

    /// Returns the value of an enum literal, e.g. `Idle` of `ExtractionPoint/State`.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::FieldNotFound`] or [`MonoError::FieldKindMismatch`] if the literal is missing, or an error from [`Class::vtable`].
    pub(crate) fn enum_value(self, name: &'static CStr) -> Result<i32, MonoError> {
        let (field, is_static) = self.field(name)?;
        if !is_static {
            return Err(MonoError::FieldKindMismatch {
                class: self.name,
                field: name,
            });
        }
        let vtable = self.vtable()?;
        let mut value: i32 = 0;
        // SAFETY: the game enums read here are backed by `int`, so the runtime writes exactly 4 bytes into `value`.
        unsafe { (api().field_static_get_value)(vtable, field, (&raw mut value).cast()) };
        Ok(value)
    }

    /// Finds a method (searching base classes too) and compiles it.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::MethodNotFound`] or [`MonoError::CompileFailed`].
    pub(crate) fn method(
        self,
        name: &'static CStr,
        query: MethodQuery,
    ) -> Result<Method, MonoError> {
        let api = api();
        let method = match query {
            MethodQuery::Params(count) => self.find_by_param_count(name, count),
            MethodQuery::Signature(signature) => self.find_by_signature(name, signature),
        };
        if method.is_null() {
            return Err(MonoError::MethodNotFound {
                class: self.name,
                method: name,
            });
        }
        // SAFETY: `method` is a valid method of a loaded class.
        let native = unsafe { (api.compile_method)(method) };
        // SAFETY: same as above.
        let thunk = unsafe { (api.method_get_unmanaged_thunk)(method) };
        if native.is_null() || thunk.is_null() {
            return Err(MonoError::CompileFailed {
                class: self.name,
                method: name,
            });
        }
        Ok(Method {
            handle: method as usize,
            native: native as usize,
            thunk: thunk as usize,
        })
    }

    /// Finds a method by name and parameter count in this class or its base classes.
    ///
    /// `mono_class_get_method_from_name` only looks at the class itself, while some game classes inherit their members from a generic base (e.g. `PrefabRef : PrefabRef<GameObject>`), so the base chain is walked here.
    fn find_by_param_count(self, name: &CStr, count: c_int) -> *mut MonoMethod {
        let api = api();
        let mut class = self.ptr.as_ptr();
        while !class.is_null() {
            // SAFETY: `class` is live and `name` is NUL-terminated; for generic instances the runtime inflates the method found in the definition.
            let method = unsafe { (api.class_get_method_from_name)(class, name.as_ptr(), count) };
            if !method.is_null() {
                return method;
            }
            // SAFETY: `class` is live; the root class has a null parent, which ends the loop.
            class = unsafe { (api.class_get_parent)(class) };
        }
        std::ptr::null_mut()
    }

    fn find_by_signature(self, name: &CStr, signature: &str) -> *mut MonoMethod {
        let api = api();
        let mut class = self.ptr.as_ptr();
        while !class.is_null() {
            let mut iter: *mut c_void = std::ptr::null_mut();
            loop {
                // SAFETY: `class` is live and `iter` is the opaque cursor of mono_class_get_methods.
                let method = unsafe { (api.class_get_methods)(class, &mut iter) };
                if method.is_null() {
                    break;
                }
                // SAFETY: `method` was returned by the runtime.
                if unsafe { method_name(method) } == name
                    && unsafe { method_signature(method) } == signature
                {
                    return method;
                }
            }
            // SAFETY: `class` is live; the root class has a null parent, which ends the loop.
            class = unsafe { (api.class_get_parent)(class) };
        }
        std::ptr::null_mut()
    }
}

/// A compiled managed method.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Method {
    handle: usize,
    native: usize,
    thunk: usize,
}

impl Method {
    /// Address of the JIT-compiled code, used as a hook target.
    ///
    /// The code follows the platform ABI with `this` as the first argument and no hidden method argument.
    pub(crate) fn native(self) -> *mut c_void {
        self.native as *mut c_void
    }

    /// Returns the unmanaged thunk typed as `F`.
    ///
    /// A thunk takes the managed arguments (`this` first for instance methods) followed by an out-pointer that receives a thrown exception.
    /// Value type arguments are passed as pointers to boxed values (see [`Boxed`]) and value type results are returned boxed.
    ///
    /// # Safety
    ///
    /// `F` must be an `extern "C"` function pointer with the method's parameters plus a trailing `*mut ObjPtr`, and the call must happen on a thread attached to the runtime.
    pub(crate) unsafe fn thunk<F: Copy>(self) -> F {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        // SAFETY: the caller guarantees `F` is the thunk's function pointer type; sizes match.
        unsafe { std::mem::transmute_copy::<usize, F>(&self.thunk) }
    }

    /// Invokes the method through `mono_runtime_invoke`, which goes through the same path as reflection calls.
    ///
    /// `args` holds pointers to the arguments: to the value for value types, the object itself for reference types.
    ///
    /// # Errors
    ///
    /// Returns the thrown exception object.
    ///
    /// # Safety
    ///
    /// `this` must be a live instance of the declaring class (or null for static methods), `args` must match the parameters, and the call must happen on an attached thread.
    pub(crate) unsafe fn invoke(
        self,
        this: ObjPtr,
        args: &mut [*mut c_void],
    ) -> Result<ObjPtr, ObjPtr> {
        let mut exception: ObjPtr = std::ptr::null_mut();
        let params = if args.is_empty() {
            std::ptr::null_mut()
        } else {
            args.as_mut_ptr()
        };
        // SAFETY: forwarded from the caller.
        let result = unsafe {
            (api().runtime_invoke)(
                self.handle as *mut MonoMethod,
                this.cast(),
                params,
                &mut exception,
            )
        };
        if exception.is_null() {
            Ok(result)
        } else {
            Err(exception)
        }
    }
}

/// A value type boxed on the native stack, as expected by thunks for value type arguments.
///
/// The layout matches a managed boxed object: object header followed by the value.
#[repr(C)]
pub(crate) struct Boxed<T: Copy> {
    vtable: *mut MonoVTable,
    sync: *mut c_void,
    value: T,
}

impl<T: Copy> Boxed<T> {
    /// Boxes `value` with the vtable of its managed type.
    pub(crate) fn new(vtable: *mut MonoVTable, value: T) -> Self {
        Self {
            vtable,
            sync: std::ptr::null_mut(),
            value,
        }
    }

    /// Pointer to pass to a thunk.
    pub(crate) fn as_ptr(&self) -> *const Self {
        self
    }

    /// Reads the value out of a boxed object returned by a thunk.
    ///
    /// # Safety
    ///
    /// `object` must be null or a boxed value of type `T`.
    pub(crate) unsafe fn unbox(object: *const Self) -> Option<T> {
        // SAFETY: guaranteed by the caller.
        unsafe { object.as_ref() }.map(|boxed| boxed.value)
    }
}

/// Reads a managed `System.String`.
///
/// # Safety
///
/// `string` must be null or a live `System.String`.
pub(crate) unsafe fn read_string(string: ObjPtr) -> Option<String> {
    if string.is_null() {
        return None;
    }
    let base = string.cast::<u8>();
    // SAFETY: a live string has an `int` length after the header, followed by that many UTF-16 units.
    let chars = unsafe {
        let len = usize::try_from(base.add(STRING_LENGTH_OFFSET).cast::<i32>().read()).ok()?;
        std::slice::from_raw_parts(base.add(STRING_LENGTH_OFFSET + 4).cast::<u16>(), len)
    };
    Some(String::from_utf16_lossy(chars))
}

/// Creates a managed string. Returns null if the domain is not ready or `text` contains a NUL.
pub(crate) fn new_string(text: &str) -> ObjPtr {
    let (Ok(domain), Ok(text)) = (root_domain(), CString::new(text)) else {
        return std::ptr::null_mut();
    };
    // SAFETY: the domain is live and `text` is NUL-terminated UTF-8.
    unsafe { (api().string_new)(domain.as_ptr(), text.as_ptr()) }
}

/// Allocates an object of `class` and runs its parameterless constructor. Returns null on failure.
///
/// # Safety
///
/// Must be called on an attached thread; `class` must be a reference type with a parameterless constructor.
pub(crate) unsafe fn new_object(class: *mut MonoClass) -> ObjPtr {
    let Ok(domain) = root_domain() else {
        return std::ptr::null_mut();
    };
    // SAFETY: forwarded from the caller.
    unsafe {
        let object = (api().object_new)(domain.as_ptr(), class);
        if !object.is_null() {
            (api().runtime_object_init)(object);
        }
        object
    }
}

/// Allocates an object of `class` without running any constructor. Returns null on failure.
///
/// # Safety
///
/// Must be called on an attached thread with a live `class`.
pub(crate) unsafe fn alloc_object(class: *mut MonoClass) -> ObjPtr {
    let Ok(domain) = root_domain() else {
        return std::ptr::null_mut();
    };
    // SAFETY: forwarded from the caller.
    unsafe { (api().object_new)(domain.as_ptr(), class) }
}

/// Boxes `value` on the managed heap. Returns null on failure.
///
/// # Safety
///
/// `class` must be the value type class whose layout is `T`; must be called on an attached thread.
pub(crate) unsafe fn box_value<T: Copy>(class: *mut MonoClass, value: &T) -> ObjPtr {
    let Ok(domain) = root_domain() else {
        return std::ptr::null_mut();
    };
    // SAFETY: the runtime copies `size_of::<T>()` bytes from `value`, as guaranteed by the caller.
    unsafe {
        (api().value_box)(
            domain.as_ptr(),
            class,
            std::ptr::from_ref(value).cast_mut().cast(),
        )
    }
}

/// Creates a `System.Object[]` holding `items`. Returns null on failure.
///
/// # Safety
///
/// Every item must be null or a live managed object; must be called on an attached thread.
pub(crate) unsafe fn new_object_array(items: &[ObjPtr]) -> ObjPtr {
    let Ok(domain) = root_domain() else {
        return std::ptr::null_mut();
    };
    let api = api();
    // SAFETY: the domain is live and System.Object is always loaded.
    let array = unsafe { (api.array_new)(domain.as_ptr(), (api.get_object_class)(), items.len()) };
    if array.is_null() {
        return array;
    }
    for (index, &item) in items.iter().enumerate() {
        // SAFETY: the array has `items.len()` reference slots; the write barrier keeps the incremental GC informed.
        unsafe {
            let slot = array
                .cast::<u8>()
                .add(ARRAY_DATA_OFFSET + index * size_of::<ObjPtr>());
            (api.gc_wbarrier_set_arrayref)(array, slot.cast(), item);
        }
    }
    array
}

/// Creates a strong GC handle so the object survives while native code holds a pointer to it. The handle is never freed.
///
/// # Safety
///
/// `object` must be a live managed object; must be called on an attached thread.
pub(crate) unsafe fn pin(object: ObjPtr) {
    if !object.is_null() {
        // SAFETY: forwarded from the caller.
        unsafe { (api().gchandle_new)(object, 0) };
    }
}

/// A weak GC handle: refers to a managed object without keeping it alive.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WeakHandle(NonZeroUsize);

impl WeakHandle {
    /// Creates a weak handle to `object`, or `None` for null.
    ///
    /// # Safety
    ///
    /// `object` must be null or a live managed object; must be called on an attached thread.
    pub(crate) unsafe fn new(object: ObjPtr) -> Option<Self> {
        if object.is_null() {
            return None;
        }
        // SAFETY: forwarded from the caller.
        let handle = unsafe { (api().gchandle_new_weakref)(object, 0) };
        NonZeroUsize::new(handle).map(Self)
    }

    /// The object, or null once it was collected.
    ///
    /// # Safety
    ///
    /// Must be called on an attached thread.
    pub(crate) unsafe fn target(&self) -> ObjPtr {
        // SAFETY: the handle stays valid until it is dropped.
        unsafe { (api().gchandle_get_target)(self.0.get()) }
    }
}

impl Drop for WeakHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from `new` and is freed exactly once, here; handles are only created and dropped on the main thread, which is attached.
        unsafe { (api().gchandle_free)(self.0.get()) };
    }
}

/// Returns the class of a managed object.
///
/// # Safety
///
/// `object` must be a live managed object.
unsafe fn class_of(object: ObjPtr) -> *mut MonoClass {
    // SAFETY: forwarded from the caller.
    unsafe { (api().object_get_class)(object) }
}

/// Returns the runtime class of a managed object, e.g. a constructed generic such as `List<string>` that cannot be looked up by name; `name` labels it in errors.
///
/// # Safety
///
/// `object` must be a live managed object.
pub(crate) unsafe fn object_class(object: ObjPtr, name: &'static CStr) -> Option<Class> {
    // SAFETY: forwarded from the caller.
    NonNull::new(unsafe { class_of(object) }).map(|ptr| Class { ptr, name })
}

/// Returns the elements of a managed array of `T`.
///
/// # Safety
///
/// `array` must be null or a live single-dimensional array whose elements have the layout of `T`, and must stay alive while the slice is used.
pub(crate) unsafe fn array_slice<'a, T>(array: ObjPtr) -> &'a [T] {
    if array.is_null() {
        return &[];
    }
    let base = array.cast::<u8>();
    // SAFETY: a live array stores its length after the bounds pointer and the elements at ARRAY_DATA_OFFSET.
    unsafe {
        let len = base.add(ARRAY_LENGTH_OFFSET).cast::<usize>().read();
        std::slice::from_raw_parts(base.add(ARRAY_DATA_OFFSET).cast::<T>(), len)
    }
}

/// Returns the elements of a managed array of `T` for writing.
///
/// # Safety
///
/// Same as [`array_slice`]. In addition, `T` must be a value type that holds no references, so the writes need no GC write barrier, and nothing else may read or write the elements while the slice is used.
pub(crate) unsafe fn array_slice_mut<'a, T>(array: ObjPtr) -> &'a mut [T] {
    if array.is_null() {
        return &mut [];
    }
    let base = array.cast::<u8>();
    // SAFETY: a live array stores its length after the bounds pointer and the elements at ARRAY_DATA_OFFSET; exclusive access is guaranteed by the caller.
    unsafe {
        let len = base.add(ARRAY_LENGTH_OFFSET).cast::<usize>().read();
        std::slice::from_raw_parts_mut(base.add(ARRAY_DATA_OFFSET).cast::<T>(), len)
    }
}

/// Field offsets of `System.Collections.Generic.List<T>`.
#[derive(Clone, Copy)]
struct ListLayout {
    items: usize,
    size: usize,
}

static LIST_LAYOUT: OnceLock<Option<ListLayout>> = OnceLock::new();

fn list_layout(list: ObjPtr) -> Option<ListLayout> {
    *LIST_LAYOUT.get_or_init(|| {
        let api = api();
        // SAFETY: the caller of `list_slice` guarantees `list` is a live List<T>.
        let class = unsafe { class_of(list) };
        let offset = |name: &CStr| {
            // SAFETY: `class` is live and `name` is NUL-terminated.
            let field = unsafe { (api.class_get_field_from_name)(class, name.as_ptr()) };
            // SAFETY: checked for null; the field belongs to `class`.
            (!field.is_null()).then(|| unsafe { (api.field_get_offset)(field) } as usize)
        };
        let layout = ListLayout {
            items: offset(c"_items")?,
            size: offset(c"_size")?,
        };
        Some(layout)
    })
}

/// Returns the elements of a managed `List<T>`: object pointers for reference types, or the values themselves for value types such as `int`.
///
/// # Safety
///
/// `list` must be null or a live `List<T>` whose elements have the layout of `T`, and must stay alive and unmodified while the slice is used.
pub(crate) unsafe fn list_slice<'a, T>(list: ObjPtr) -> &'a [T] {
    if list.is_null() {
        return &[];
    }
    // The fields of List<T> (an array reference and integers) do not depend on T, so every instantiation shares one layout, resolved once from the first list seen.
    let Some(layout) = list_layout(list) else {
        return &[];
    };
    let base = list.cast::<u8>();
    // SAFETY: the offsets were resolved from the List<T> class; `_items` is an array with at least `_size` elements.
    unsafe {
        let items = base.add(layout.items).cast::<ObjPtr>().read();
        let size = usize::try_from(base.add(layout.size).cast::<i32>().read()).unwrap_or(0);
        let all = array_slice::<T>(items);
        all.get(..size).unwrap_or(all)
    }
}

/// Returns the live key/value pairs of a `Dictionary<TKey, TValue>` whose keys and values are reference types.
///
/// # Safety
///
/// `dict` must be null or a live dictionary with reference type keys and values.
pub(crate) unsafe fn dictionary_pairs(dict: ObjPtr) -> Vec<(ObjPtr, ObjPtr)> {
    // SAFETY: forwarded from the caller.
    unsafe { dictionary_pairs_inner(dict) }.unwrap_or_default()
}

/// Returns the live key/value pairs of a `Dictionary<TKey, TValue>` whose keys are reference types and whose values are a value type with the layout of `V`, such as `Dictionary<string, int>` read as `V = i32`.
///
/// # Safety
///
/// `dict` must be null or a live dictionary with reference type keys and values laid out as `V`.
pub(crate) unsafe fn dictionary_value_pairs<V: Copy>(dict: ObjPtr) -> Vec<(ObjPtr, V)> {
    // SAFETY: forwarded from the caller.
    unsafe { dictionary_pairs_inner(dict) }.unwrap_or_default()
}

unsafe fn dictionary_pairs_inner<V: Copy>(dict: ObjPtr) -> Option<Vec<(ObjPtr, V)>> {
    if dict.is_null() {
        return None;
    }
    let api = api();
    let field_offset = |class: *mut MonoClass, names: &[&CStr]| {
        names.iter().find_map(|name| {
            // SAFETY: `class` is live and `name` is NUL-terminated.
            let field = unsafe { (api.class_get_field_from_name)(class, name.as_ptr()) };
            // SAFETY: checked for null; the field belongs to `class`.
            (!field.is_null()).then(|| unsafe { (api.field_get_offset)(field) } as usize)
        })
    };

    // Field names differ between the Mono and .NET Core class libraries, so both spellings are tried.
    // SAFETY: `dict` is a live dictionary.
    let dict_class = unsafe { class_of(dict) };
    let entries_offset = field_offset(dict_class, &[c"_entries", c"entries"])?;
    let count_offset = field_offset(dict_class, &[c"_count", c"count"])?;
    let base = dict.cast::<u8>();
    // SAFETY: the offsets belong to the dictionary class.
    let (entries, count) = unsafe {
        (
            base.add(entries_offset).cast::<ObjPtr>().read(),
            usize::try_from(base.add(count_offset).cast::<i32>().read()).ok()?,
        )
    };
    if entries.is_null() {
        return Some(Vec::new());
    }

    // The entry struct layout is read from the runtime rather than assumed.
    // SAFETY: `entries` is a live `Entry[]`.
    let entry_class = unsafe { (api.class_get_element_class)(class_of(entries)) };
    let value_offset = |names: &[&CStr]| {
        field_offset(entry_class, names).map(|offset| offset.saturating_sub(OBJECT_HEADER))
    };
    let hash = value_offset(&[c"hashCode"])?;
    let key = value_offset(&[c"key"])?;
    let value = value_offset(&[c"value"])?;
    // SAFETY: `entry_class` is the element class of a live array.
    let stride = usize::try_from(unsafe { (api.class_array_element_size)(entry_class) }).ok()?;

    let entries_base = entries.cast::<u8>();
    // SAFETY: `entries` is a live array; its length bounds the loop below.
    let len = unsafe { entries_base.add(ARRAY_LENGTH_OFFSET).cast::<usize>().read() };
    let pairs = (0..count.min(len))
        .filter_map(|index| {
            // SAFETY: `index` is within the array; offsets were resolved from the entry class.
            unsafe {
                let entry = entries_base.add(ARRAY_DATA_OFFSET + index * stride);
                // Free slots have a negative hash code.
                (entry.add(hash).cast::<i32>().read() >= 0).then(|| {
                    (
                        entry.add(key).cast::<ObjPtr>().read(),
                        entry.add(value).cast::<V>().read_unaligned(),
                    )
                })
            }
        })
        .collect();
    Some(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weak_handles_keep_the_full_pointer_width() {
        // Unity's Mono hands out GC handles as addresses inside handle pages; a 32-bit handle loses the upper half and crashes the runtime when used.
        assert_eq!(size_of::<WeakHandle>(), size_of::<usize>());
        assert_eq!(size_of::<Option<WeakHandle>>(), size_of::<usize>());
    }

    #[test]
    fn collect_keeps_every_error() {
        assert_eq!(MonoError::collect([Ok(()), Ok(())]), Ok(()));
        assert_eq!(
            MonoError::collect([Ok(()), Err(MonoError::NoDomain)]),
            Err(MonoError::NoDomain)
        );
        let nested =
            MonoError::Multiple(vec![MonoError::NoDomain, MonoError::AssemblyNotFound(c"A")]);
        let combined =
            MonoError::collect([Err(nested), Ok(()), Err(MonoError::TypeUnavailable(c"B"))]);
        assert_eq!(
            combined,
            Err(MonoError::Multiple(vec![
                MonoError::NoDomain,
                MonoError::AssemblyNotFound(c"A"),
                MonoError::TypeUnavailable(c"B"),
            ]))
        );
        let text = combined.expect_err("three errors").to_string();
        assert!(text.starts_with("3 bindings failed:"));
        assert_eq!(text.lines().count(), 4);
    }
}
