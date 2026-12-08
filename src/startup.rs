//! Startup sequence executed on a dedicated thread after the DLL is loaded.

use std::ffi::c_void;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use hudhook::hooks::dx11::ImguiDx11Hooks;
use hudhook::mh::MH_STATUS;
use hudhook::windows::Win32::Foundation::HINSTANCE;
use hudhook::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use hudhook::windows::core::w;

use crate::hook::{self, Hook, HookError};
use crate::mono::{self, MonoError, MonoMethod, ObjPtr};
use crate::{config, game, input, log, ui};

/// Log file in the game directory.
const LOG_FILE: &str = "repo_cheat_menu.log";
/// Polling interval while waiting for the game to load.
const POLL_INTERVAL: Duration = Duration::from_millis(200);

type RuntimeInvokeFn =
    unsafe extern "C" fn(*mut MonoMethod, *mut c_void, *mut *mut c_void, *mut ObjPtr) -> ObjPtr;

static RUNTIME_INVOKE: Hook = Hook::new("mono_runtime_invoke");
/// Raised by the first managed `Update` call: from then on, game scripts and their classes are fully initialized.
static SCRIPTS_RUNNING: AtomicBool = AtomicBool::new(false);

/// Reason the startup sequence stopped.
#[derive(Debug)]
enum StartupError {
    Mono(MonoError),
    Hook(HookError),
    PlayerLoop(game::player_loop::LoopError),
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mono(e) => write!(f, "mono: {e}"),
            Self::Hook(e) => write!(f, "hook: {e}"),
            Self::PlayerLoop(e) => write!(f, "player loop: {e}"),
        }
    }
}

impl From<game::player_loop::LoopError> for StartupError {
    fn from(e: game::player_loop::LoopError) -> Self {
        Self::PlayerLoop(e)
    }
}

impl From<MonoError> for StartupError {
    fn from(e: MonoError) -> Self {
        Self::Mono(e)
    }
}

impl From<HookError> for StartupError {
    fn from(e: HookError) -> Self {
        Self::Hook(e)
    }
}

/// Runs the startup sequence. `module` is the handle of this DLL.
///
/// Does nothing in processes that are not Unity games: the proxy DLL may also be picked up by tools in the game directory, such as the crash handler.
pub(crate) fn run(module: usize) {
    // SAFETY: querying a module handle has no preconditions.
    if unsafe { GetModuleHandleW(w!("UnityPlayer.dll")) }.is_err() {
        return;
    }

    log::init(LOG_FILE);
    crate::log_info!(
        "{} {} loaded, built for REPO {}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        crate::repo_version()
    );

    match config::create_missing_defaults() {
        Ok(created) => {
            if created.app {
                crate::log_info!("created default app settings file");
            }
            if created.profile {
                crate::log_info!("created default profile");
            }
        }
        Err(e) => crate::log_warn!("failed to create default config files: {e}"),
    }
    if let Err(e) = config::load_app() {
        crate::log_warn!("failed to read app settings: {e}");
    }

    match initialize(module) {
        Ok(()) => crate::log_info!("initialization complete"),
        Err(e) => crate::log_error!("initialization failed, the menu is disabled: {e}"),
    }
}

fn initialize(module: usize) -> Result<(), StartupError> {
    crate::log_info!("waiting for the mono runtime...");
    let runtime = loop {
        if let Some(runtime) = mono::find_runtime_module() {
            break runtime;
        }
        thread::sleep(POLL_INTERVAL);
    };
    mono::load(runtime)?;
    hook::initialize()?;

    crate::log_info!("waiting for game scripts...");
    wait_for_scripts()?;

    let loops = {
        let _attached = mono::attach_current_thread()?;
        // Engine and game bindings are independent, so both are resolved and every failure is reported together.
        MonoError::collect([game::unity::resolve_all(), game::classes::resolve_all()])?;
        check_game_version();
        game::player_loop::find()?
    };
    crate::log_info!("game classes and player loop resolved");

    input::install()?;

    // Game hooks go in before the menu, so a failure that stops every feature also keeps the menu away instead of leaving a menu that does nothing.
    let skipped = game::hooks::install(&loops)?;
    for error in &skipped {
        crate::log_warn!("{error}; the features that rely on it are off");
    }
    match skipped.len() {
        0 => crate::log_info!("game hooks installed"),
        count => crate::log_info!("game hooks installed, {count} skipped"),
    }

    crate::log_info!("waiting for Direct3D 11...");
    // SAFETY: querying a module handle has no preconditions.
    while unsafe { GetModuleHandleW(w!("d3d11.dll")) }.is_err() {
        thread::sleep(POLL_INTERVAL);
    }
    hudhook::Hudhook::builder()
        .with::<ImguiDx11Hooks>(ui::Menu::new())
        .with_hmodule(HINSTANCE(module as *mut c_void))
        .build()
        .apply()
        .map_err(|status| HookError {
            name: "DXGI Present",
            status,
        })?;
    crate::log_info!(
        "graphics hooked (if the menu does not appear, launch the game with -force-d3d11)"
    );

    if config::profile_exists(config::DEFAULT_PROFILE) {
        match config::load_profile(config::DEFAULT_PROFILE) {
            Ok(()) => crate::log_info!("default profile loaded"),
            Err(e) => crate::log_warn!("failed to load default profile: {e}"),
        }
    }
    Ok(())
}

/// Blocks until the game calls a managed `Update` method for the first time.
fn wait_for_scripts() -> Result<(), HookError> {
    let target = mono::api().runtime_invoke_ptr;
    if target.is_null() {
        return Err(HookError {
            name: RUNTIME_INVOKE.name(),
            status: MH_STATUS::MH_ERROR_FUNCTION_NOT_FOUND,
        });
    }
    // SAFETY: `target` is mono_runtime_invoke, whose C signature `hooked_runtime_invoke` replicates.
    unsafe {
        RUNTIME_INVOKE.install(
            target,
            hooked_runtime_invoke as RuntimeInvokeFn as *mut c_void,
        )?
    };

    while !SCRIPTS_RUNNING.load(Ordering::Acquire) {
        thread::sleep(POLL_INTERVAL);
    }
    RUNTIME_INVOKE.disable();
    Ok(())
}

unsafe extern "C" fn hooked_runtime_invoke(
    method: *mut MonoMethod,
    obj: *mut c_void,
    params: *mut *mut c_void,
    exception: *mut ObjPtr,
) -> ObjPtr {
    // SAFETY: installed hook; `RuntimeInvokeFn` is the signature of mono_runtime_invoke.
    let result =
        unsafe { RUNTIME_INVOKE.original::<RuntimeInvokeFn>()(method, obj, params, exception) };
    // SAFETY: the runtime passes a valid method to mono_runtime_invoke.
    if !method.is_null() && unsafe { mono::method_name(method) } == c"Update" {
        SCRIPTS_RUNNING.store(true, Ordering::Release);
    }
    result
}

/// Logs the running game version and warns when it differs from the version in `REPO_VERSION`, since bindings may not match other versions.
fn check_game_version() {
    match game::unity::Application::game_version() {
        Ok(Some(running)) if running.trim_start_matches('v') == crate::repo_version() => {
            crate::log_info!("game version {running} matches REPO_VERSION");
        }
        Ok(Some(running)) => crate::log_warn!(
            "game version {running} differs from REPO_VERSION {}; some features may not work",
            crate::repo_version()
        ),
        Ok(None) => crate::log_warn!("the game did not report its version"),
        Err(e) => crate::log_warn!("failed to read the game version: {e}"),
    }
}
