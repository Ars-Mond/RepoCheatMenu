//! Internal Dear ImGui menu for R.E.P.O., a Unity game running on the Mono scripting backend.
//!
//! The DLL is built as `version.dll` and placed next to the game executable (see [`proxy`]).
//! On load, [`DllMain`] starts a worker thread that runs [`startup::run`]:
//!
//! 1. waits for the Mono runtime and for the first managed `Update` call;
//! 2. resolves game classes by name ([`game::classes`]);
//! 3. installs WinAPI input hooks ([`input`]), player loop and game method hooks ([`game::hooks`]) and the DX11 `Present` hook with the ImGui menu ([`ui`]);
//! 4. loads the `default` profile ([`config`]).
//!
//! Diagnostics are written to `repo_cheat_menu.log` in the game directory.

mod backup;
mod config;
mod game;
mod hook;
mod input;
mod log;
mod mono;
mod packing;
mod proxy;
mod settings;
mod startup;
mod ui;

/// Contents of the `REPO_VERSION` file: the game version the mod is built and tested for.
const REPO_VERSION_FILE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/REPO_VERSION"));

/// Game version the mod is built for, e.g. `0.5.0`.
pub(crate) fn repo_version() -> &'static str {
    let version = REPO_VERSION_FILE.trim();
    version.strip_prefix('v').unwrap_or(version)
}

use std::ffi::c_void;

use hudhook::windows::Win32::Foundation::{HINSTANCE, HMODULE};
use hudhook::windows::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use hudhook::windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use hudhook::windows::core::BOOL;

/// DLL entry point.
///
/// Only spawns the startup thread: waiting or touching other modules under the loader lock would deadlock the game.
///
/// # Safety
///
/// Called by the Windows loader with a valid module handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    module: HINSTANCE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: `module` is this DLL's handle, passed by the loader.
        let _ = unsafe { DisableThreadLibraryCalls(HMODULE(module.0)) };
        let module = module.0 as usize;
        std::thread::spawn(move || startup::run(module));
    }
    BOOL(1)
}

#[cfg(test)]
mod tests {
    #[test]
    fn repo_version_file_holds_a_version() {
        let version = super::repo_version();
        assert!(!version.is_empty());
        assert!(
            version
                .split('.')
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
            "REPO_VERSION must look like 0.5.0, got {version:?}"
        );
    }
}
