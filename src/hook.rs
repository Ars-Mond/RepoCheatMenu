//! Inline function hooks on top of the MinHook copy bundled with `hudhook`.
//!
//! Each hooked function gets a `static` [`Hook`] that remembers the trampoline, so a detour can call the original code through [`Hook::original`].

use std::ffi::c_void;
use std::fmt;
use std::mem;
use std::sync::atomic::{AtomicUsize, Ordering};

use hudhook::mh::{MH_CreateHook, MH_DisableHook, MH_EnableHook, MH_Initialize, MH_STATUS};

/// Error returned when MinHook rejects an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HookError {
    /// Name of the hook that failed.
    pub(crate) name: &'static str,
    /// Status reported by MinHook.
    pub(crate) status: MH_STATUS,
}

impl fmt::Display for HookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "failed to hook {}: {:?}", self.name, self.status)
    }
}

impl std::error::Error for HookError {}

/// Initializes MinHook.
///
/// Safe to call more than once: `hudhook` initializes MinHook as well, and an "already initialized" status is treated as success.
///
/// # Errors
///
/// Returns [`HookError`] if MinHook cannot allocate its internal state.
pub(crate) fn initialize() -> Result<(), HookError> {
    // SAFETY: MH_Initialize has no preconditions; repeated calls only report MH_ERROR_ALREADY_INITIALIZED.
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => Ok(()),
        status => Err(HookError {
            name: "MH_Initialize",
            status,
        }),
    }
}

/// A single inline hook: the patched target and the trampoline to its original code.
pub(crate) struct Hook {
    name: &'static str,
    target: AtomicUsize,
    trampoline: AtomicUsize,
}

impl Hook {
    /// Creates an inactive hook with a name used in diagnostics.
    pub(crate) const fn new(name: &'static str) -> Self {
        Self {
            name,
            target: AtomicUsize::new(0),
            trampoline: AtomicUsize::new(0),
        }
    }

    /// Returns the diagnostic name of the hook.
    pub(crate) fn name(&self) -> &'static str {
        self.name
    }

    /// Returns `true` once [`Hook::install`] has succeeded.
    pub(crate) fn is_installed(&self) -> bool {
        self.trampoline.load(Ordering::Acquire) != 0
    }

    /// Patches `target` so that it jumps to `detour`, and enables the patch immediately.
    ///
    /// The trampoline is published before the patch is enabled, so the detour can always call [`Hook::original`].
    ///
    /// # Errors
    ///
    /// Returns [`HookError`] if MinHook cannot create or enable the hook (for example, the target is already hooked or is not executable code).
    ///
    /// # Safety
    ///
    /// `target` must point to the entry of a function, and `detour` must be a function with exactly the same signature and calling convention.
    pub(crate) unsafe fn install(
        &self,
        target: *mut c_void,
        detour: *mut c_void,
    ) -> Result<(), HookError> {
        let error = |status| HookError {
            name: self.name,
            status,
        };

        let mut trampoline = std::ptr::null_mut();
        // SAFETY: the caller guarantees that `target` is a function entry and `detour` matches its signature.
        let status = unsafe { MH_CreateHook(target, detour, &mut trampoline) };
        if status != MH_STATUS::MH_OK {
            return Err(error(status));
        }

        self.target.store(target as usize, Ordering::Release);
        self.trampoline
            .store(trampoline as usize, Ordering::Release);

        // SAFETY: the hook for `target` was created above.
        let status = unsafe { MH_EnableHook(target) };
        if status != MH_STATUS::MH_OK {
            return Err(error(status));
        }
        Ok(())
    }

    /// Restores the original code of the target. Does nothing if the hook was never installed.
    pub(crate) fn disable(&self) {
        let target = self.target.load(Ordering::Acquire);
        if target == 0 {
            return;
        }
        // SAFETY: `target` was registered with MH_CreateHook in `install`.
        let status = unsafe { MH_DisableHook(target as *mut c_void) };
        if status != MH_STATUS::MH_OK {
            crate::log_warn!("failed to disable hook {}: {status:?}", self.name);
        }
    }

    /// Returns the trampoline typed as the original function pointer `F`.
    ///
    /// # Safety
    ///
    /// The hook must be installed, and `F` must be the `extern` function pointer type matching the hooked function.
    pub(crate) unsafe fn original<F: Copy>(&self) -> F {
        const { assert!(mem::size_of::<F>() == mem::size_of::<usize>()) };
        let trampoline = self.trampoline.load(Ordering::Acquire);
        debug_assert!(
            trampoline != 0,
            "hook {} used before installation",
            self.name
        );
        // SAFETY: the caller guarantees that `F` is a function pointer type of the hooked function, and the size check above makes the copy well-formed.
        unsafe { mem::transmute_copy::<usize, F>(&trampoline) }
    }
}
