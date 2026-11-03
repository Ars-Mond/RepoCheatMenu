//! Native entry points of Unity's player loop.
//!
//! The default player loop is a tree of `PlayerLoopSystem` structs; leaf systems carry a pointer to a native variable holding their update function.
//! Hooking those functions gives callbacks around the whole script Update phase and right before a frame is presented.

use std::ffi::{CStr, c_void};

use super::unity::PlayerLoop;
use crate::mono::{self, Image, MonoError, MonoType, ObjPtr};

/// Native update functions of the player loop steps the mod hooks.
pub(crate) struct LoopFunctions {
    /// `Update.ScriptRunBehaviourUpdate`: all `MonoBehaviour.Update` calls.
    pub(crate) script_update: *mut c_void,
    /// `PostLateUpdate.PlayerSendFrameStarted`: after `LateUpdate`, before rendering.
    pub(crate) frame_started: *mut c_void,
    /// `PostLateUpdate.PresentAfterDraw`: after rendering, before presenting.
    pub(crate) present_after_draw: *mut c_void,
}

/// Error raised while walking the player loop.
#[derive(Debug)]
pub(crate) enum LoopError {
    Mono(MonoError),
    Call(super::unity::CallError),
    /// A required loop step was not found.
    StepNotFound(&'static CStr),
}

impl std::fmt::Display for LoopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mono(e) => write!(f, "{e}"),
            Self::Call(e) => write!(f, "{e}"),
            Self::StepNotFound(name) => write!(f, "player loop step {name:?} not found"),
        }
    }
}

impl From<MonoError> for LoopError {
    fn from(e: MonoError) -> Self {
        Self::Mono(e)
    }
}

impl From<super::unity::CallError> for LoopError {
    fn from(e: super::unity::CallError) -> Self {
        Self::Call(e)
    }
}

/// Field offsets of the unboxed `PlayerLoopSystem` struct.
struct Layout {
    ty: usize,
    sub_systems: usize,
    update_function: usize,
    stride: usize,
}

/// Finds the native functions of the hooked loop steps. Must run on a thread attached to the runtime.
///
/// # Errors
///
/// Returns [`LoopError`] if a type is missing, the loop cannot be read or a step is absent.
pub(crate) fn find() -> Result<LoopFunctions, LoopError> {
    let core = Image::find(c"UnityEngine.CoreModule")?;
    let system = core.class(c"UnityEngine.LowLevel", c"PlayerLoopSystem")?;
    let layout = Layout {
        ty: system.value_field_offset(c"type")?,
        sub_systems: system.value_field_offset(c"subSystemList")?,
        update_function: system.value_field_offset(c"updateFunction")?,
        stride: system.array_element_size(),
    };
    let step = |name: &'static CStr| -> Result<*mut MonoType, MonoError> {
        Ok(core.class(c"UnityEngine.PlayerLoop", name)?.mono_type())
    };

    let root = PlayerLoop::default_loop()?;
    let find = |phase: &'static CStr, leaf: &'static CStr| -> Result<*mut c_void, LoopError> {
        let (phase_type, leaf_type) = (step(phase)?, step(leaf)?);
        // SAFETY: `root` points to the unboxed default loop, which lives in a boxed object referenced only by this frame; the walk finishes before any other managed call.
        unsafe { find_step(root, &layout, phase_type, leaf_type) }
            .ok_or(LoopError::StepNotFound(leaf))
    };

    Ok(LoopFunctions {
        script_update: find(c"Update", c"Update/ScriptRunBehaviourUpdate")?,
        frame_started: find(c"PostLateUpdate", c"PostLateUpdate/PlayerSendFrameStarted")?,
        present_after_draw: find(c"PostLateUpdate", c"PostLateUpdate/PresentAfterDraw")?,
    })
}

/// Returns the `MonoType` a `System.Type` object describes.
///
/// # Safety
///
/// `object` must be null or a live `System.RuntimeType`.
unsafe fn reflected_type(object: ObjPtr) -> *mut MonoType {
    if object.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: `MonoReflectionType` stores its `MonoType*` right after the object header.
    unsafe {
        object
            .cast::<u8>()
            .add(mono::OBJECT_HEADER)
            .cast::<*mut MonoType>()
            .read()
    }
}

/// Returns the sub-systems of a loop system.
///
/// # Safety
///
/// `system` must point to a live unboxed `PlayerLoopSystem`.
unsafe fn sub_systems<'a>(
    system: *const u8,
    layout: &Layout,
) -> impl Iterator<Item = *const u8> + 'a {
    // SAFETY: the field holds null or a `PlayerLoopSystem[]`.
    let array = unsafe { system.add(layout.sub_systems).cast::<ObjPtr>().read() };
    // SAFETY: elements are `stride` bytes apart; only their addresses are produced here.
    let len = unsafe { mono::array_slice::<u8>(array) }.len();
    let base = if array.is_null() {
        std::ptr::null()
    } else {
        // SAFETY: element data starts where `array_slice` places it.
        unsafe { mono::array_slice::<u8>(array) }.as_ptr()
    };
    let stride = layout.stride;
    (0..len).map(move |index| base.wrapping_add(index * stride))
}

/// Finds the update function of step `leaf` under phase `phase`.
///
/// # Safety
///
/// `root` must point to a live unboxed `PlayerLoopSystem`.
unsafe fn find_step(
    root: *const u8,
    layout: &Layout,
    phase: *mut MonoType,
    leaf: *mut MonoType,
) -> Option<*mut c_void> {
    // SAFETY: every pointer produced by `sub_systems` addresses a live element of a live array.
    unsafe {
        for system in sub_systems(root, layout) {
            if reflected_type(system.add(layout.ty).cast::<ObjPtr>().read()) != phase {
                continue;
            }
            for step in sub_systems(system, layout) {
                if reflected_type(step.add(layout.ty).cast::<ObjPtr>().read()) == leaf {
                    // `updateFunction` points to a native variable that holds the function address.
                    let slot = step
                        .add(layout.update_function)
                        .cast::<*const *mut c_void>()
                        .read();
                    return (!slot.is_null())
                        .then(|| slot.read())
                        .filter(|f| !f.is_null());
                }
            }
        }
    }
    None
}
