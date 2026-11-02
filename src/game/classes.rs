//! Typed views over game and engine classes.
//!
//! Each class is a `#[repr(transparent)]` wrapper around an object pointer, so it can be passed straight through `extern "C"` hook signatures.
//! Field offsets, static field addresses and compiled methods are resolved by name at startup through [`resolve_all`], which keeps the bindings working across game updates as long as the names stay the same.

use std::ffi::c_int;
use std::sync::OnceLock;

use crate::mono::{Image, Method, MonoBool, MonoError, ObjPtr};

/// Declares a managed class binding.
///
/// Field accessors return raw pointers into the object; reading them is `unsafe` and requires a non-null, live object.
/// Static field accessors return the address of the static storage.
/// Method accessors return the compiled [`Method`].
macro_rules! mono_class {
    (
        $(#[$attr:meta])*
        $vis:vis struct $name:ident in $meta_mod:ident = ($asm:literal, $ns:literal, $cls:literal) {
            $( field $field:ident : $fty:ty = $fname:literal; )*
            $( static $sfield:ident : $sty:ty = $sname:literal; )*
            $( method $method:ident = ($mname:literal, $argc:expr); )*
        }
    ) => {
        mod $meta_mod {
            #[allow(unused_imports, reason = "not every class uses every import")]
            use super::*;

            pub(super) struct Meta {
                $( pub(super) $field: usize, )*
                $( pub(super) $sfield: usize, )*
                $( pub(super) $method: Method, )*
            }

            pub(super) static META: OnceLock<Meta> = OnceLock::new();
        }

        $(#[$attr])*
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis struct $name(pub(crate) ObjPtr);

        #[allow(dead_code, reason = "bindings expose more members than the ported features use so far")]
        impl $name {
            /// Resolves offsets and methods of this class.
            ///
            /// # Errors
            ///
            /// Returns [`MonoError`] if the assembly, class or any member is missing.
            pub(crate) fn resolve() -> Result<(), MonoError> {
                let class = Image::find($asm)?.class($ns, $cls)?;
                let meta = $meta_mod::Meta {
                    $( $field: class.field_offset($fname)?, )*
                    $( $sfield: class.static_field_address($sname)?, )*
                    $( $method: class.method($mname, $argc)?, )*
                };
                // A second resolve yields identical metadata, so keeping the first one is fine.
                let _ = $meta_mod::META.set(meta);
                Ok(())
            }

            fn meta() -> &'static $meta_mod::Meta {
                $meta_mod::META.get().expect("classes are resolved before any hook or UI code reads them")
            }

            /// Returns `Some(self)` if the wrapped pointer is not null.
            pub(crate) fn non_null(self) -> Option<Self> {
                (!self.0.is_null()).then_some(self)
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
                pub(crate) fn $method() -> Method {
                    Self::meta().$method
                }
            )*
        }
    };
}

/// Matches any overload when passed as a parameter count.
const ANY: c_int = -1;

mono_class! {
    /// `PlayerAvatar`: the root component of every player, local or remote.
    pub(crate) struct PlayerAvatar in player_avatar = (c"Assembly-CSharp", c"", c"PlayerAvatar") {
        field player_health: PlayerHealth = c"playerHealth";
        field is_local: MonoBool = c"isLocal";
        field is_crouching: MonoBool = c"isCrouching";
        static instance: PlayerAvatar = c"instance";
        method player_death = (c"PlayerDeath", ANY);
    }
}

mono_class! {
    /// `PlayerHealth`: health state of a player.
    pub(crate) struct PlayerHealth in player_health = (c"Assembly-CSharp", c"", c"PlayerHealth") {
        field health: i32 = c"health";
        field max_health: i32 = c"maxHealth";
        method hurt = (c"Hurt", ANY);
        method heal_other = (c"HealOther", ANY);
    }
}

mono_class! {
    /// `PlayerController`: movement and stamina of the local player.
    pub(crate) struct PlayerController in player_controller = (c"Assembly-CSharp", c"", c"PlayerController") {
        field energy_current: f32 = c"EnergyCurrent";
        field energy_start: f32 = c"EnergyStart";
        field move_speed: f32 = c"MoveSpeed";
        field sprint_speed: f32 = c"SprintSpeed";
        field crouch_speed: f32 = c"CrouchSpeed";
        field jump_extra: i32 = c"JumpExtra";
        method fixed_update = (c"FixedUpdate", 0);
        method update = (c"Update", 0);
    }
}

mono_class! {
    /// `PlayerTumble`: ragdoll ("tumble") state of a player.
    pub(crate) struct PlayerTumble in player_tumble = (c"Assembly-CSharp", c"", c"PlayerTumble") {
        field player_avatar: PlayerAvatar = c"playerAvatar";
        method tumble_request = (c"TumbleRequest", ANY);
    }
}

mono_class! {
    /// `FlashlightController`: the head flashlight of a player.
    pub(crate) struct FlashlightController in flashlight_controller = (c"Assembly-CSharp", c"", c"FlashlightController") {
        field spotlight: Light = c"spotlight";
        method update = (c"Update", 0);
    }
}

mono_class! {
    /// `UnityEngine.Light`.
    pub(crate) struct Light in light = (c"UnityEngine.CoreModule", c"UnityEngine", c"Light") {
        method get_intensity = (c"get_intensity", 0);
        method set_intensity = (c"set_intensity", 1);
        method get_spot_angle = (c"get_spotAngle", 0);
        method set_spot_angle = (c"set_spotAngle", 1);
    }
}

/// Resolves every binding declared in this module.
///
/// Must run on a thread attached to the runtime, because static field lookup may execute class constructors.
///
/// # Errors
///
/// Returns the first [`MonoError`] encountered.
pub(crate) fn resolve_all() -> Result<(), MonoError> {
    PlayerAvatar::resolve()?;
    PlayerHealth::resolve()?;
    PlayerController::resolve()?;
    PlayerTumble::resolve()?;
    FlashlightController::resolve()?;
    Light::resolve()?;
    Ok(())
}
