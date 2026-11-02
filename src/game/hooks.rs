//! Detours on game methods.
//!
//! All detours run on the Unity main thread, which is attached to the Mono runtime, so they may call managed thunks.
//! Settings are read through [`settings::cheat`] snapshots.
//! Boolean arguments are taken as [`MonoBool`] and forwarded untouched.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use super::classes::{
    FlashlightController, Light, PlayerAvatar, PlayerController, PlayerHealth, PlayerTumble,
};
use crate::hook::{Hook, HookError};
use crate::mono::{self, MonoBool, ObjPtr};
use crate::settings::{self, HEAL_REQUESTED};

type HurtFn = unsafe extern "C" fn(PlayerHealth, i32, MonoBool, i32, MonoBool);
type PlayerDeathFn = unsafe extern "C" fn(PlayerAvatar, i32);
type ControllerFn = unsafe extern "C" fn(PlayerController);
type TumbleRequestFn = unsafe extern "C" fn(PlayerTumble, MonoBool, MonoBool);
type FlashlightUpdateFn = unsafe extern "C" fn(FlashlightController);

type HealOtherThunk = unsafe extern "C" fn(PlayerHealth, i32, MonoBool, *mut ObjPtr);
type LightGetThunk = unsafe extern "C" fn(Light, *mut ObjPtr) -> f32;
type LightSetThunk = unsafe extern "C" fn(Light, f32, *mut ObjPtr);

static PLAYER_HEALTH_HURT: Hook = Hook::new("PlayerHealth.Hurt");
static PLAYER_AVATAR_PLAYER_DEATH: Hook = Hook::new("PlayerAvatar.PlayerDeath");
static PLAYER_CONTROLLER_FIXED_UPDATE: Hook = Hook::new("PlayerController.FixedUpdate");
static PLAYER_CONTROLLER_UPDATE: Hook = Hook::new("PlayerController.Update");
static PLAYER_TUMBLE_TUMBLE_REQUEST: Hook = Hook::new("PlayerTumble.TumbleRequest");
static FLASHLIGHT_CONTROLLER_UPDATE: Hook = Hook::new("FlashlightController.Update");

/// Installs every game hook.
///
/// # Errors
///
/// Returns [`HookError`] for the first hook that cannot be installed.
///
/// # Panics
///
/// Panics if the class bindings are not resolved; startup resolves them first.
pub(crate) fn install() -> Result<(), HookError> {
    // SAFETY: each target is the JIT-compiled code of the named method, and each detour mirrors that method's managed signature in the platform ABI (`this` first, no hidden method argument).
    unsafe {
        PLAYER_HEALTH_HURT.install(
            PlayerHealth::hurt().native(),
            hooked_hurt as HurtFn as *mut c_void,
        )?;
        PLAYER_AVATAR_PLAYER_DEATH.install(
            PlayerAvatar::player_death().native(),
            hooked_player_death as PlayerDeathFn as *mut c_void,
        )?;
        PLAYER_CONTROLLER_FIXED_UPDATE.install(
            PlayerController::fixed_update().native(),
            hooked_controller_fixed_update as ControllerFn as *mut c_void,
        )?;
        PLAYER_CONTROLLER_UPDATE.install(
            PlayerController::update().native(),
            hooked_controller_update as ControllerFn as *mut c_void,
        )?;
        PLAYER_TUMBLE_TUMBLE_REQUEST.install(
            PlayerTumble::tumble_request().native(),
            hooked_tumble_request as TumbleRequestFn as *mut c_void,
        )?;
        FLASHLIGHT_CONTROLLER_UPDATE.install(
            FlashlightController::update().native(),
            hooked_flashlight_update as FlashlightUpdateFn as *mut c_void,
        )?;
    }
    Ok(())
}

/// Returns the local player avatar, if one exists.
fn local_avatar() -> Option<PlayerAvatar> {
    // SAFETY: the static field address was resolved at startup and stays valid for the process lifetime.
    unsafe { PlayerAvatar::instance().read() }.non_null()
}

/// Returns `true` if `avatar` is the local player.
///
/// # Safety
///
/// `avatar` must be null or a live `PlayerAvatar`.
unsafe fn is_local(avatar: PlayerAvatar) -> bool {
    // SAFETY: checked for null; the caller guarantees the object is live.
    avatar
        .non_null()
        .is_some_and(|a| unsafe { a.is_local().read() } != 0)
}

/// Executes requests queued by the UI. Runs once per frame from `PlayerController.Update`.
fn process_requests() {
    if HEAL_REQUESTED.swap(false, Ordering::AcqRel) {
        heal_local_player();
    }
}

fn heal_local_player() {
    let Some(avatar) = local_avatar() else { return };
    // SAFETY: `avatar` is a live object; the field offset was resolved for this class.
    let Some(health) = (unsafe { avatar.player_health().read() }).non_null() else {
        return;
    };

    let mut exception: ObjPtr = std::ptr::null_mut();
    // SAFETY: called on the attached main thread; the thunk type mirrors `HealOther(int, bool)` plus the exception out-pointer.
    unsafe {
        PlayerHealth::heal_other().thunk::<HealOtherThunk>()(health, 99_999, 1, &mut exception)
    };
    mono::report_exception(exception, "PlayerHealth.HealOther");
}

unsafe extern "C" fn hooked_hurt(
    this: PlayerHealth,
    damage: i32,
    saving_grace: MonoBool,
    enemy_index: i32,
    hurt_by_heal: MonoBool,
) {
    if settings::cheat().health.godmode {
        return;
    }
    // SAFETY: installed hook; `HurtFn` is the signature of the target.
    unsafe {
        PLAYER_HEALTH_HURT.original::<HurtFn>()(
            this,
            damage,
            saving_grace,
            enemy_index,
            hurt_by_heal,
        )
    }
}

unsafe extern "C" fn hooked_player_death(this: PlayerAvatar, enemy_index: i32) {
    // SAFETY: the game passes a live avatar as `this`.
    if settings::cheat().health.godmode && unsafe { is_local(this) } {
        return;
    }
    // SAFETY: installed hook; `PlayerDeathFn` is the signature of the target.
    unsafe { PLAYER_AVATAR_PLAYER_DEATH.original::<PlayerDeathFn>()(this, enemy_index) }
}

unsafe extern "C" fn hooked_controller_fixed_update(this: PlayerController) {
    let cheat = settings::cheat();
    if this.non_null().is_none() {
        // SAFETY: installed hook; the original handles its own `this`.
        return unsafe { PLAYER_CONTROLLER_FIXED_UPDATE.original::<ControllerFn>()(this) };
    }

    // The multipliers are applied only for the duration of the original call and then reverted, so the game never stores the boosted values.
    // SAFETY: `this` is a live PlayerController (checked for null above) and the offsets belong to its class.
    unsafe {
        let walk = this.move_speed();
        let sprint = this.sprint_speed();
        let crouch = this.crouch_speed();
        let backup = (walk.read(), sprint.read(), crouch.read());

        if cheat.movement.inf_stamina {
            this.energy_current().write(this.energy_start().read());
        }

        // Multipliers are clamped to 1..=5, so the conversion is exact.
        walk.write(backup.0 * cheat.movement.walk_mult as f32);
        sprint.write(backup.1 * cheat.movement.sprint_mult as f32);
        crouch.write(backup.2 * cheat.movement.crouch_mult as f32);

        PLAYER_CONTROLLER_FIXED_UPDATE.original::<ControllerFn>()(this);

        walk.write(backup.0);
        sprint.write(backup.1);
        crouch.write(backup.2);
    }
}

unsafe extern "C" fn hooked_controller_update(this: PlayerController) {
    process_requests();

    if this.non_null().is_none() || !settings::cheat().movement.inf_jumps {
        // SAFETY: installed hook; `ControllerFn` is the signature of the target.
        return unsafe { PLAYER_CONTROLLER_UPDATE.original::<ControllerFn>()(this) };
    }

    // SAFETY: `this` is a live PlayerController; the jump counter is restored right after the original call.
    unsafe {
        let jumps = this.jump_extra();
        let cached = jumps.read();
        jumps.write(9_999);
        PLAYER_CONTROLLER_UPDATE.original::<ControllerFn>()(this);
        jumps.write(cached);
    }
}

unsafe extern "C" fn hooked_tumble_request(
    this: PlayerTumble,
    is_tumbling: MonoBool,
    player_input: MonoBool,
) {
    if settings::cheat().movement.no_tumble && player_input == 0 {
        // SAFETY: `this` is checked for null before the field read; the game passes a live object.
        let avatar = this.non_null().map(|t| unsafe { t.player_avatar().read() });
        // SAFETY: the avatar field holds null or a live avatar.
        if avatar.is_some_and(|a| unsafe { is_local(a) }) {
            return;
        }
    }
    // SAFETY: installed hook; `TumbleRequestFn` is the signature of the target.
    unsafe {
        PLAYER_TUMBLE_TUMBLE_REQUEST.original::<TumbleRequestFn>()(this, is_tumbling, player_input)
    }
}

unsafe extern "C" fn hooked_flashlight_update(this: FlashlightController) {
    let cheat = settings::cheat();

    // The flashlight turns itself off while crouching; hiding the crouch flag for the original call keeps it on.
    let avatar = if cheat.flashlight.allow_in_crouch {
        local_avatar()
    } else {
        None
    };
    // SAFETY: `avatar` is a live local avatar; the flag is restored after the call.
    let was_crouching = avatar.map(|a| unsafe { a.is_crouching().replace(0) });

    // SAFETY: installed hook; `FlashlightUpdateFn` is the signature of the target.
    unsafe { FLASHLIGHT_CONTROLLER_UPDATE.original::<FlashlightUpdateFn>()(this) };

    if let (Some(avatar), Some(flag)) = (avatar, was_crouching) {
        // SAFETY: same object as above, still alive within this frame.
        unsafe { avatar.is_crouching().write(flag) };
    }

    if let Some(controller) = this.non_null() {
        // SAFETY: `controller` is live; the spotlight field holds null or a live Light.
        let light = unsafe { controller.spotlight().read() };
        if let Some(light) = light.non_null() {
            adjust_light(light, cheat.flashlight.angle, cheat.flashlight.intensity);
        }
    }
}

/// Applies the configured spot angle and scales the intensity the game has just computed.
fn adjust_light(light: Light, angle: i32, intensity_tenths: i32) {
    let mut exception: ObjPtr = std::ptr::null_mut();
    // Both values are clamped to small ranges (60..=120, 10..=20), so the conversions are exact.
    let angle = angle as f32;
    let scale = intensity_tenths as f32 / 10.0;

    // SAFETY: called on the attached main thread with a live Light; the thunk types mirror the property accessors plus the exception out-pointer.
    unsafe {
        let current_angle = Light::get_spot_angle().thunk::<LightGetThunk>()(light, &mut exception);
        if mono::report_exception(exception, "Light.get_spotAngle") {
            return;
        }
        if current_angle != angle {
            Light::set_spot_angle().thunk::<LightSetThunk>()(light, angle, &mut exception);
            if mono::report_exception(exception, "Light.set_spotAngle") {
                return;
            }
        }

        let intensity = Light::get_intensity().thunk::<LightGetThunk>()(light, &mut exception);
        if mono::report_exception(exception, "Light.get_intensity") {
            return;
        }
        Light::set_intensity().thunk::<LightSetThunk>()(light, intensity * scale, &mut exception);
        mono::report_exception(exception, "Light.set_intensity");
    }
}

/// Returns `(health, max_health)` of the local player, read from the render thread for display purposes.
///
/// The read is racy by nature (the game thread may be writing), but both fields are plain 32-bit integers, so the worst case is a stale value.
pub(crate) fn local_health() -> Option<(i32, i32)> {
    let avatar = local_avatar()?;
    // SAFETY: `avatar` is non-null; the object stays alive while the level is loaded, which is when the instance field is set.
    let health = unsafe { avatar.player_health().read() }.non_null()?;
    // SAFETY: `health` is a live PlayerHealth; offsets belong to its class.
    Some(unsafe { (health.health().read(), health.max_health().read()) })
}
