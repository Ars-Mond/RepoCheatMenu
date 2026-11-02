//! Bindings to the embedded Mono runtime used by Unity.
//!
//! Exported `mono_*` functions are resolved once from the runtime module (`mono-2.0-bdwgc.dll`) and wrapped into small handle types: [`Image`], [`Class`] and [`Method`].
//! Game classes are described on top of these handles in [`crate::game::classes`].

use std::ffi::{CStr, c_char, c_int, c_void};
use std::fmt;
use std::ptr::NonNull;
use std::sync::OnceLock;

use hudhook::windows::Win32::Foundation::{CloseHandle, HMODULE};
use hudhook::windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use hudhook::windows::Win32::System::LibraryLoader::GetProcAddress;
use hudhook::windows::core::PCSTR;

/// Opaque `MonoDomain`.
#[repr(C)]
pub(crate) struct MonoDomain {
    _opaque: [u8; 0],
}

/// Opaque `MonoAssembly`.
#[repr(C)]
pub(crate) struct MonoAssembly {
    _opaque: [u8; 0],
}

/// Opaque `MonoImage`.
#[repr(C)]
pub(crate) struct MonoImage {
    _opaque: [u8; 0],
}

/// Opaque `MonoClass`.
#[repr(C)]
pub(crate) struct MonoClass {
    _opaque: [u8; 0],
}

/// Opaque `MonoClassField`.
#[repr(C)]
pub(crate) struct MonoClassField {
    _opaque: [u8; 0],
}

/// Opaque `MonoMethod`.
#[repr(C)]
pub(crate) struct MonoMethod {
    _opaque: [u8; 0],
}

/// Opaque `MonoVTable`.
#[repr(C)]
pub(crate) struct MonoVTable {
    _opaque: [u8; 0],
}

/// Opaque `MonoThread`.
#[repr(C)]
pub(crate) struct MonoThread {
    _opaque: [u8; 0],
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

/// `FIELD_ATTRIBUTE_STATIC` from ECMA-335 II.23.1.5.
const FIELD_ATTRIBUTE_STATIC: u32 = 0x0010;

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
    /// The class has no method with the given name and parameter count.
    MethodNotFound {
        class: &'static CStr,
        method: &'static CStr,
    },
    /// The JIT failed to compile the method or produce its thunk.
    CompileFailed {
        class: &'static CStr,
        method: &'static CStr,
    },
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
        }
    }
}

impl std::error::Error for MonoError {}

/// Function table of the Mono embedding API.
pub(crate) struct Api {
    pub(crate) runtime_invoke: *mut c_void,
    get_root_domain: unsafe extern "C" fn() -> *mut MonoDomain,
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
    class_vtable: unsafe extern "C" fn(*mut MonoDomain, *mut MonoClass) -> *mut MonoVTable,
    vtable_get_static_field_data: unsafe extern "C" fn(*mut MonoVTable) -> *mut c_void,
    field_get_offset: unsafe extern "C" fn(*mut MonoClassField) -> u32,
    field_get_flags: unsafe extern "C" fn(*mut MonoClassField) -> u32,
    compile_method: unsafe extern "C" fn(*mut MonoMethod) -> *mut c_void,
    method_get_unmanaged_thunk: unsafe extern "C" fn(*mut MonoMethod) -> *mut c_void,
    method_get_name: unsafe extern "C" fn(*mut MonoMethod) -> *const c_char,
}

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
        runtime_invoke: proc(c"mono_runtime_invoke")?,
        get_root_domain: resolve!(c"mono_get_root_domain"),
        thread_attach: resolve!(c"mono_thread_attach"),
        thread_detach: resolve!(c"mono_thread_detach"),
        assembly_foreach: resolve!(c"mono_assembly_foreach"),
        assembly_get_image: resolve!(c"mono_assembly_get_image"),
        image_get_name: resolve!(c"mono_image_get_name"),
        class_from_name: resolve!(c"mono_class_from_name"),
        class_get_field_from_name: resolve!(c"mono_class_get_field_from_name"),
        class_get_method_from_name: resolve!(c"mono_class_get_method_from_name"),
        class_vtable: resolve!(c"mono_class_vtable"),
        vtable_get_static_field_data: resolve!(c"mono_vtable_get_static_field_data"),
        field_get_offset: resolve!(c"mono_field_get_offset"),
        field_get_flags: resolve!(c"mono_field_get_flags"),
        compile_method: resolve!(c"mono_compile_method"),
        method_get_unmanaged_thunk: resolve!(c"mono_method_get_unmanaged_thunk"),
        method_get_name: resolve!(c"mono_method_get_name"),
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

    /// Finds a class in this image.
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

    /// Returns the address of a static field's storage.
    ///
    /// The class vtable is created on demand, which may run the static constructor, so call this from a thread attached to the runtime.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::FieldNotFound`], [`MonoError::FieldKindMismatch`] or [`MonoError::NoDomain`].
    pub(crate) fn static_field_address(self, name: &'static CStr) -> Result<usize, MonoError> {
        let (field, is_static) = self.field(name)?;
        if !is_static {
            return Err(MonoError::FieldKindMismatch {
                class: self.name,
                field: name,
            });
        }
        let api = api();
        let domain = root_domain()?;
        // SAFETY: domain and class are live; the runtime returns the vtable of the class in that domain.
        let vtable = unsafe { (api.class_vtable)(domain.as_ptr(), self.ptr.as_ptr()) };
        if vtable.is_null() {
            return Err(MonoError::FieldNotFound {
                class: self.name,
                field: name,
            });
        }
        // SAFETY: `vtable` is live. Static data of the Boehm GC used by Unity never moves, so the address stays valid.
        let data = unsafe { (api.vtable_get_static_field_data)(vtable) };
        if data.is_null() {
            return Err(MonoError::FieldNotFound {
                class: self.name,
                field: name,
            });
        }
        // SAFETY: `field` belongs to this class.
        let offset = unsafe { (api.field_get_offset)(field) } as usize;
        Ok(data as usize + offset)
    }

    /// Finds a method (searching base classes too) and compiles it.
    ///
    /// `param_count` of `-1` matches any overload.
    ///
    /// # Errors
    ///
    /// Returns [`MonoError::MethodNotFound`] or [`MonoError::CompileFailed`].
    pub(crate) fn method(
        self,
        name: &'static CStr,
        param_count: c_int,
    ) -> Result<Method, MonoError> {
        let api = api();
        // SAFETY: the class is live and `name` is NUL-terminated.
        let method = unsafe {
            (api.class_get_method_from_name)(self.ptr.as_ptr(), name.as_ptr(), param_count)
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
            native: native as usize,
            thunk: thunk as usize,
        })
    }
}

/// A compiled managed method.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Method {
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
    ///
    /// # Safety
    ///
    /// `F` must be an `extern "C"` function pointer with the method's parameters plus a trailing `*mut ObjPtr`, and the call must happen on a thread attached to the runtime.
    pub(crate) unsafe fn thunk<F: Copy>(self) -> F {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        // SAFETY: the caller guarantees `F` is the thunk's function pointer type; sizes match.
        unsafe { std::mem::transmute_copy::<usize, F>(&self.thunk) }
    }
}

/// Logs a managed exception produced by a thunk call. Returns `true` if one was thrown.
pub(crate) fn report_exception(exception: ObjPtr, context: &str) -> bool {
    if exception.is_null() {
        return false;
    }
    crate::log_error!("managed exception in {context} (object {exception:p})");
    true
}
