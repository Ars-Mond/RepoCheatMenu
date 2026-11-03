//! The [`mono_class!`] macro that declares typed views over managed classes.

/// Declares a managed class binding.
///
/// Each class becomes a `#[repr(transparent)]` wrapper around an object pointer, so it can be passed straight through `extern "C"` hook and thunk signatures.
/// Members are resolved by name when `resolve()` is called:
///
/// - `field name: Type = c"managedName";` — accessor returning a raw pointer into the object; reading it is `unsafe` and requires a non-null, live object.
/// - `static name: Type = c"managedName";` — accessor returning the address of the static storage.
/// - `method name = (c"ManagedName", query);` — accessor returning the compiled [`crate::mono::Method`]; `query` is a [`crate::mono::MethodQuery`].
/// - `literal name = c"Literal";` — accessor returning the value of an enum literal.
///
/// Every class also exposes `class()` and `type_object()` for `GetComponent(Type)`-style calls.
macro_rules! mono_class {
    (
        $(#[$attr:meta])*
        $vis:vis struct $name:ident in $meta_mod:ident = ($asm:expr, $ns:literal, $cls:literal) {
            $( field $field:ident : $fty:ty = $fname:literal; )*
            $( static $sfield:ident : $sty:ty = $sname:literal; )*
            $( method $method:ident = ($mname:literal, $query:expr); )*
            $( literal $lit:ident = $lname:literal; )*
        }
    ) => {
        mod $meta_mod {
            #[allow(unused_imports, reason = "not every class uses every import")]
            use super::*;

            pub(super) struct Meta {
                pub(super) class: usize,
                pub(super) type_object: usize,
                $( pub(super) $field: usize, )*
                $( pub(super) $sfield: usize, )*
                $( pub(super) $method: $crate::mono::Method, )*
                $( pub(super) $lit: i32, )*
            }

            pub(super) static META: std::sync::OnceLock<Meta> = std::sync::OnceLock::new();
        }

        $(#[$attr])*
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis struct $name(pub(crate) $crate::mono::ObjPtr);

        #[allow(dead_code, reason = "bindings expose every member they declare, not all are used by every feature")]
        impl $name {
            /// Resolves the class and its members.
            ///
            /// # Errors
            ///
            /// Returns [`crate::mono::MonoError`] if the assembly, class or any member is missing.
            pub(crate) fn resolve() -> Result<(), $crate::mono::MonoError> {
                let class = $crate::mono::Image::find($asm)?.class($ns, $cls)?;
                let meta = $meta_mod::Meta {
                    class: class.raw() as usize,
                    type_object: class.type_object()? as usize,
                    $( $field: class.field_offset($fname)?, )*
                    $( $sfield: class.static_field_address($sname)?, )*
                    $( $method: class.method($mname, $query)?, )*
                    $( $lit: class.enum_value($lname)?, )*
                };
                // A second resolve yields identical metadata, so keeping the first one is fine.
                let _ = $meta_mod::META.set(meta);
                Ok(())
            }

            fn meta() -> &'static $meta_mod::Meta {
                $meta_mod::META.get().expect("classes are resolved before any hook or UI code reads them")
            }

            /// Raw class pointer.
            pub(crate) fn class() -> *mut $crate::mono::MonoClass {
                Self::meta().class as *mut $crate::mono::MonoClass
            }

            /// The `System.Type` object of this class.
            pub(crate) fn type_object() -> $crate::mono::ObjPtr {
                Self::meta().type_object as $crate::mono::ObjPtr
            }

            /// Returns `Some(self)` if the wrapped pointer is not null.
            pub(crate) fn non_null(self) -> Option<Self> {
                (!self.0.is_null()).then_some(self)
            }

            /// The wrapped object pointer.
            pub(crate) fn obj(self) -> $crate::mono::ObjPtr {
                self.0
            }

            $(
                #[doc = concat!("Pointer to the `", stringify!($fname), "` field.")]
                pub(crate) fn $field(self) -> *mut $fty {
                    self.0.cast::<u8>().wrapping_add(Self::meta().$field).cast()
                }
            )*

            $(
                #[doc = concat!("Address of the static `", stringify!($sname), "` field.")]
                pub(crate) fn $sfield() -> *mut $sty {
                    (Self::meta().$sfield as *mut u8).cast()
                }
            )*

            $(
                #[doc = concat!("The compiled `", stringify!($mname), "` method.")]
                pub(crate) fn $method() -> $crate::mono::Method {
                    Self::meta().$method
                }
            )*

            $(
                #[doc = concat!("Value of the `", stringify!($lname), "` enum literal.")]
                pub(crate) fn $lit() -> i32 {
                    Self::meta().$lit
                }
            )*
        }
    };
}

/// Calls a method thunk and turns a thrown managed exception into [`crate::game::unity::CallError`].
///
/// Expands to `unsafe` operations without an `unsafe` block, so every use must sit inside one, with the caller guaranteeing that the signature matches the method and that the current thread is attached to the runtime.
macro_rules! call_thunk {
    ($method:expr, $label:literal, fn($($ty:ty),* $(,)?) -> $ret:ty, ($($arg:expr),* $(,)?)) => {{
        let mut exception: $crate::mono::ObjPtr = std::ptr::null_mut();
        let thunk = $method.thunk::<unsafe extern "C" fn($($ty,)* *mut $crate::mono::ObjPtr) -> $ret>();
        let result = thunk($($arg,)* &mut exception);
        if exception.is_null() {
            Ok(result)
        } else {
            Err($crate::game::unity::CallError::Exception($label))
        }
    }};
}

pub(crate) use {call_thunk, mono_class};
