//! Detours on game, engine and player loop functions.
//!
//! All detours run on the Unity main thread, which is attached to the Mono runtime, so they may call managed thunks.
//! Settings are read through [`settings::cheat`] snapshots.
//! Boolean arguments are taken as [`MonoBool`] and forwarded untouched.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use super::classes::{
    EnemyHealth, EnemyRigidbody, ExtractionPoint, ExtractionState, FlashlightController,
    ItemBattery, ItemGun, ItemHealthPack, ItemUpgrade, MenuPageSaves, PhysGrabObject,
    PhysGrabObjectImpactDetector, PhysGrabber, PlayerAvatar, PlayerAvatarVisuals, PlayerController,
    PlayerHealth, PlayerTumble, RunManager, SpectateCamera, ValuableDirector, read, read_static,
    write,
};
use super::player_loop::LoopFunctions;
use super::unity::{Camera, CommandBuffer, Light, Physics, PostProcessLayer};
use super::world;
use crate::hook::{Hook, HookError};
use crate::mono::MonoBool;
use crate::settings;

type HurtFn = unsafe extern "C" fn(PlayerHealth, i32, MonoBool, i32, MonoBool);
type PlayerDeathFn = unsafe extern "C" fn(PlayerAvatar, i32);
type ControllerFn = unsafe extern "C" fn(PlayerController);
type TumbleRequestFn = unsafe extern "C" fn(PlayerTumble, MonoBool, MonoBool);
type FlashlightUpdateFn = unsafe extern "C" fn(FlashlightController);
type UpgradeUpdateFn = unsafe extern "C" fn(ItemUpgrade);
type HealthPackUpdateFn = unsafe extern "C" fn(ItemHealthPack);
type GrabManipulationFn = unsafe extern "C" fn(PhysGrabObject);
type BuildCommandBuffersFn = unsafe extern "C" fn(PostProcessLayer);
type VisualsUpdateFn = unsafe extern "C" fn(PlayerAvatarVisuals);
type GrabLogicFn = unsafe extern "C" fn(PhysGrabber);
type RayCheckFn = unsafe extern "C" fn(PhysGrabber, MonoBool);
/// `Physics.Raycast(Vector3, Vector3, out RaycastHit, float, int, QueryTriggerInteraction)`; structs larger than 8 bytes are passed by pointer on x64.
type RaycastFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, f32, i32, i32) -> MonoBool;
type BreakFn = unsafe extern "C" fn(PhysGrabObjectImpactDetector, f32, *mut c_void, i32, MonoBool);
type DestroyObjectFn = unsafe extern "C" fn(PhysGrabObjectImpactDetector, MonoBool, MonoBool);
type BatteryUpdateFn = unsafe extern "C" fn(ItemBattery);
type PreRenderFn = unsafe extern "C" fn(Camera);
type GunUpdateFn = unsafe extern "C" fn(ItemGun);
type SetRunLevelFn = unsafe extern "C" fn(RunManager);
type OverChargeFn = unsafe extern "C" fn(PhysGrabber, f32, f32);
type HeadEnergyFn = unsafe extern "C" fn(SpectateCamera);
type EnemyFixedUpdateFn = unsafe extern "C" fn(EnemyRigidbody);
/// `EnemyHealth.HurtRPC(int, Vector3, PhotonMessageInfo)`; both structs are larger than 8 bytes, so they are passed by pointer on x64.
type EnemyHurtRpcFn = unsafe extern "C" fn(EnemyHealth, i32, *mut c_void, *mut c_void);
type EnemyOnSpawnFn = unsafe extern "C" fn(EnemyHealth);
type CosmeticLoopsFn = unsafe extern "C" fn(ValuableDirector) -> i32;
type StateSetFn = unsafe extern "C" fn(ExtractionPoint, i32);
type NewGameFn = unsafe extern "C" fn(MenuPageSaves);
type LoopFn = unsafe extern "C" fn();

static PLAYER_HEALTH_HURT: Hook = Hook::new("PlayerHealth.Hurt");
static PLAYER_AVATAR_PLAYER_DEATH: Hook = Hook::new("PlayerAvatar.PlayerDeath");
static PLAYER_CONTROLLER_FIXED_UPDATE: Hook = Hook::new("PlayerController.FixedUpdate");
static PLAYER_CONTROLLER_UPDATE: Hook = Hook::new("PlayerController.Update");
static PLAYER_TUMBLE_TUMBLE_REQUEST: Hook = Hook::new("PlayerTumble.TumbleRequest");
static FLASHLIGHT_CONTROLLER_UPDATE: Hook = Hook::new("FlashlightController.Update");
static ITEM_UPGRADE_UPDATE: Hook = Hook::new("ItemUpgrade.Update");
static ITEM_HEALTH_PACK_UPDATE: Hook = Hook::new("ItemHealthPack.Update");
static GRAB_MANIPULATION: Hook = Hook::new("PhysGrabObject.PhysicsGrabbingManipulation");
static BUILD_COMMAND_BUFFERS: Hook = Hook::new("PostProcessLayer.BuildCommandBuffers");
static VISUALS_UPDATE: Hook = Hook::new("PlayerAvatarVisuals.Update");
static GRAB_LOGIC: Hook = Hook::new("PhysGrabber.PhysGrabLogic");
static RAY_CHECK: Hook = Hook::new("PhysGrabber.RayCheck");
static PHYSICS_RAYCAST: Hook = Hook::new("Physics.Raycast");
static IMPACT_BREAK: Hook = Hook::new("PhysGrabObjectImpactDetector.Break");
static IMPACT_DESTROY: Hook = Hook::new("PhysGrabObjectImpactDetector.DestroyObject");
static BATTERY_UPDATE: Hook = Hook::new("ItemBattery.Update");
static CAMERA_PRE_RENDER: Hook = Hook::new("Camera.FireOnPreRender");
static GUN_UPDATE: Hook = Hook::new("ItemGun.Update");
static GUN_FIXED_UPDATE: Hook = Hook::new("ItemGun.FixedUpdate");
static SET_RUN_LEVEL: Hook = Hook::new("RunManager.SetRunLevel");
static OVER_CHARGE: Hook = Hook::new("PhysGrabber.PhysGrabOverCharge");
static HEAD_ENERGY: Hook = Hook::new("SpectateCamera.HeadEnergyLogic");
static ENEMY_FIXED_UPDATE: Hook = Hook::new("EnemyRigidbody.FixedUpdate");
static ENEMY_HURT_RPC: Hook = Hook::new("EnemyHealth.HurtRPC");
static ENEMY_ON_SPAWN: Hook = Hook::new("EnemyHealth.OnSpawn");
static COSMETIC_LOOPS: Hook = Hook::new("ValuableDirector.CosmeticWorldObjectLevelLoopsClampedGet");
static EXTRACTION_STATE_SET: Hook = Hook::new("ExtractionPoint.StateSet");
static NEW_GAME: Hook = Hook::new("MenuPageSaves.OnNewGame");
static LOOP_SCRIPT_UPDATE: Hook = Hook::new("PlayerLoop.ScriptRunBehaviourUpdate");
static LOOP_FRAME_STARTED: Hook = Hook::new("PlayerLoop.PlayerSendFrameStarted");
static LOOP_PRESENT_AFTER_DRAW: Hook = Hook::new("PlayerLoop.PresentAfterDraw");

/// Set while the local grabber checks its ray, so `Physics.Raycast` uses an unlimited distance.
static UNLIMITED_RAYCAST: AtomicBool = AtomicBool::new(false);

/// Effectively unlimited grab range in meters.
const UNLIMITED_RANGE: f32 = 999_999.0;

/// Installs the player loop hooks, which drive every feature, and then each feature hook on its own.
///
/// A feature hook that cannot be installed, for example because another mod patched the same method in a way MinHook cannot follow, is skipped: only the features that rely on it stop working.
/// Returns the errors of the skipped hooks.
///
/// # Errors
///
/// Returns [`HookError`] if a player loop hook cannot be installed, since no feature runs without them.
///
/// # Panics
///
/// Panics if the class bindings are not resolved; startup resolves them first.
pub(crate) fn install(loops: &LoopFunctions) -> Result<Vec<HookError>, HookError> {
    // SAFETY: the targets are the native update functions of the player loop steps, which take no arguments and return nothing, like the detours.
    unsafe {
        LOOP_SCRIPT_UPDATE.install(
            loops.script_update,
            hooked_script_update as LoopFn as *mut c_void,
        )?;
        LOOP_FRAME_STARTED.install(
            loops.frame_started,
            hooked_frame_started as LoopFn as *mut c_void,
        )?;
        LOOP_PRESENT_AFTER_DRAW.install(
            loops.present_after_draw,
            hooked_present_after_draw as LoopFn as *mut c_void,
        )?;
    }

    let mut skipped = Vec::new();
    macro_rules! hook {
        ($hook:ident, $target:expr, $detour:ident as $ty:ty) => {
            // SAFETY: each target is the JIT-compiled code of the named method, and each detour mirrors its signature in the platform ABI: `this` first for instance methods, no hidden method argument.
            if let Err(error) = unsafe { $hook.install($target, $detour as $ty as *mut c_void) } {
                skipped.push(error);
            }
        };
    }

    hook!(
        PLAYER_HEALTH_HURT,
        PlayerHealth::hurt().native(),
        hooked_hurt as HurtFn
    );
    hook!(
        PLAYER_AVATAR_PLAYER_DEATH,
        PlayerAvatar::player_death().native(),
        hooked_player_death as PlayerDeathFn
    );
    hook!(
        PLAYER_CONTROLLER_FIXED_UPDATE,
        PlayerController::fixed_update().native(),
        hooked_controller_fixed_update as ControllerFn
    );
    hook!(
        PLAYER_CONTROLLER_UPDATE,
        PlayerController::update().native(),
        hooked_controller_update as ControllerFn
    );
    hook!(
        PLAYER_TUMBLE_TUMBLE_REQUEST,
        PlayerTumble::tumble_request().native(),
        hooked_tumble_request as TumbleRequestFn
    );
    hook!(
        FLASHLIGHT_CONTROLLER_UPDATE,
        FlashlightController::update().native(),
        hooked_flashlight_update as FlashlightUpdateFn
    );
    hook!(
        ITEM_UPGRADE_UPDATE,
        ItemUpgrade::update().native(),
        hooked_upgrade_update as UpgradeUpdateFn
    );
    hook!(
        ITEM_HEALTH_PACK_UPDATE,
        ItemHealthPack::update().native(),
        hooked_health_pack_update as HealthPackUpdateFn
    );
    hook!(
        GRAB_MANIPULATION,
        PhysGrabObject::physics_grabbing_manipulation().native(),
        hooked_grab_manipulation as GrabManipulationFn
    );
    hook!(
        BUILD_COMMAND_BUFFERS,
        PostProcessLayer::build_command_buffers().native(),
        hooked_build_command_buffers as BuildCommandBuffersFn
    );
    hook!(
        VISUALS_UPDATE,
        PlayerAvatarVisuals::update().native(),
        hooked_visuals_update as VisualsUpdateFn
    );
    hook!(
        GRAB_LOGIC,
        PhysGrabber::phys_grab_logic().native(),
        hooked_grab_logic as GrabLogicFn
    );
    hook!(
        RAY_CHECK,
        PhysGrabber::ray_check().native(),
        hooked_ray_check as RayCheckFn
    );
    hook!(
        PHYSICS_RAYCAST,
        Physics::raycast().native(),
        hooked_raycast as RaycastFn
    );
    hook!(
        IMPACT_BREAK,
        PhysGrabObjectImpactDetector::break_object().native(),
        hooked_break as BreakFn
    );
    hook!(
        IMPACT_DESTROY,
        PhysGrabObjectImpactDetector::destroy_object().native(),
        hooked_destroy_object as DestroyObjectFn
    );
    hook!(
        BATTERY_UPDATE,
        ItemBattery::update().native(),
        hooked_battery_update as BatteryUpdateFn
    );
    hook!(
        CAMERA_PRE_RENDER,
        Camera::fire_on_pre_render().native(),
        hooked_pre_render as PreRenderFn
    );
    hook!(
        GUN_UPDATE,
        ItemGun::update().native(),
        hooked_gun_update as GunUpdateFn
    );
    hook!(
        GUN_FIXED_UPDATE,
        ItemGun::fixed_update().native(),
        hooked_gun_fixed_update as GunUpdateFn
    );
    hook!(
        SET_RUN_LEVEL,
        RunManager::set_run_level().native(),
        hooked_set_run_level as SetRunLevelFn
    );
    hook!(
        OVER_CHARGE,
        PhysGrabber::phys_grab_over_charge().native(),
        hooked_over_charge as OverChargeFn
    );
    hook!(
        HEAD_ENERGY,
        SpectateCamera::head_energy_logic().native(),
        hooked_head_energy as HeadEnergyFn
    );
    hook!(
        ENEMY_FIXED_UPDATE,
        EnemyRigidbody::fixed_update().native(),
        hooked_enemy_fixed_update as EnemyFixedUpdateFn
    );
    hook!(
        ENEMY_HURT_RPC,
        EnemyHealth::hurt_rpc().native(),
        hooked_enemy_hurt_rpc as EnemyHurtRpcFn
    );
    hook!(
        ENEMY_ON_SPAWN,
        EnemyHealth::on_spawn().native(),
        hooked_enemy_on_spawn as EnemyOnSpawnFn
    );
    hook!(
        COSMETIC_LOOPS,
        ValuableDirector::cosmetic_loops_clamped_get().native(),
        hooked_cosmetic_loops as CosmeticLoopsFn
    );
    hook!(
        EXTRACTION_STATE_SET,
        ExtractionPoint::state_set().native(),
        hooked_state_set as StateSetFn
    );
    hook!(
        NEW_GAME,
        MenuPageSaves::on_new_game().native(),
        hooked_new_game as NewGameFn
    );
    Ok(skipped)
}

fn flag(value: MonoBool) -> bool {
    value != 0
}

/// Returns the local player avatar, if one exists.
fn local_avatar() -> Option<PlayerAvatar> {
    // SAFETY: the static field address was resolved at startup and stays valid for the process lifetime.
    unsafe { read_static(PlayerAvatar::instance()) }.non_null()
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
        .is_some_and(|a| flag(unsafe { read(a.is_local()) }))
}

/// Returns `true` if `grabber` belongs to the local player.
fn is_local_grabber(grabber: PhysGrabber) -> bool {
    // SAFETY: the avatar is live; the grabber field holds null or a live object.
    !grabber.0.is_null()
        && local_avatar().is_some_and(|a| unsafe { read(a.phys_grabber()) } == grabber)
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
    let movement = settings::cheat().movement;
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

        if movement.inf_stamina {
            this.energy_current().write(this.energy_start().read());
        }

        // Multipliers are clamped to 1..=5, so the conversion is exact.
        walk.write(backup.0 * movement.walk_mult as f32);
        sprint.write(backup.1 * movement.sprint_mult as f32);
        crouch.write(backup.2 * movement.crouch_mult as f32);

        PLAYER_CONTROLLER_FIXED_UPDATE.original::<ControllerFn>()(this);

        walk.write(backup.0);
        sprint.write(backup.1);
        crouch.write(backup.2);
    }
}

unsafe extern "C" fn hooked_controller_update(this: PlayerController) {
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
        let avatar = this.non_null().map(|t| unsafe { read(t.player_avatar()) });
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
    let flashlight = settings::cheat().flashlight;

    // The flashlight turns itself off while crouching; hiding the crouch flag for the original call keeps it on.
    let avatar = if flashlight.allow_in_crouch {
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
        let light = unsafe { read(controller.spotlight()) };
        if let Some(light) = light.non_null() {
            if let Err(error) = adjust_light(light, flashlight.angle, flashlight.intensity) {
                crate::log_warn!("flashlight: {error}");
            }
        }
    }
}

/// Applies the configured spot angle and scales the intensity the game has just computed.
fn adjust_light(light: Light, angle: i32, intensity_tenths: i32) -> super::unity::CallResult<()> {
    // Both values are clamped to small ranges (60..=120, 10..=20), so the conversions are exact.
    let angle = angle as f32;
    let scale = intensity_tenths as f32 / 10.0;
    if light.spot_angle()? != angle {
        light.set_spot_angle_value(angle)?;
    }
    light.set_intensity_value(light.intensity()? * scale)
}

unsafe extern "C" fn hooked_upgrade_update(this: ItemUpgrade) {
    world::on_upgrade_update(this);
    // SAFETY: installed hook; `UpgradeUpdateFn` is the signature of the target.
    unsafe { ITEM_UPGRADE_UPDATE.original::<UpgradeUpdateFn>()(this) }
}

unsafe extern "C" fn hooked_health_pack_update(this: ItemHealthPack) {
    world::on_health_pack_update(this);
    // SAFETY: installed hook; `HealthPackUpdateFn` is the signature of the target.
    unsafe { ITEM_HEALTH_PACK_UPDATE.original::<HealthPackUpdateFn>()(this) }
}

unsafe extern "C" fn hooked_grab_manipulation(this: PhysGrabObject) {
    // SAFETY: the avatar is live; the grabber field holds null or a live object.
    let grabber = local_avatar().and_then(|a| unsafe { read(a.phys_grabber()) }.non_null());
    let grab = settings::cheat().grab;
    let Some(grabber) = grabber.filter(|_| grab.high_strength) else {
        // SAFETY: installed hook; `GrabManipulationFn` is the signature of the target.
        return unsafe { GRAB_MANIPULATION.original::<GrabManipulationFn>()(this) };
    };
    // The setting is clamped to a small range, so the conversion is exact.
    let target = grab.strength as f32;
    // SAFETY: `grabber` is live; the strength is restored right after the original call.
    unsafe {
        let strength = grabber.grab_strength();
        let backup = strength.read();
        // Upgrades already above the chosen strength are kept.
        if backup < target {
            strength.write(target);
        }
        GRAB_MANIPULATION.original::<GrabManipulationFn>()(this);
        strength.write(backup);
    }
}

unsafe extern "C" fn hooked_build_command_buffers(this: PostProcessLayer) {
    if settings::cheat().vision.improve && world::in_game() && !this.0.is_null() {
        // Clearing the legacy buffers removes fog, vignette and other post effects that limit visibility.
        // SAFETY: `this` is a live PostProcessLayer; the fields hold null or live command buffers.
        let buffers = unsafe {
            [
                read(this.legacy_before_reflections()),
                read(this.legacy_before_lighting()),
                read(this.legacy_opaque()),
                read(this.legacy()),
            ]
        };
        for buffer in buffers.into_iter().filter_map(CommandBuffer::non_null) {
            if let Err(error) = buffer.clear_all() {
                crate::log_warn!("better vision: {error}");
            }
        }
        return;
    }
    // SAFETY: installed hook; `BuildCommandBuffersFn` is the signature of the target.
    unsafe { BUILD_COMMAND_BUFFERS.original::<BuildCommandBuffersFn>()(this) }
}

unsafe extern "C" fn hooked_visuals_update(this: PlayerAvatarVisuals) {
    if settings::cheat().vision.third_person && !this.0.is_null() {
        // SAFETY: `this` is live; the avatar field holds null or a live avatar.
        unsafe {
            let avatar = read(this.player_avatar());
            if !flag(read(this.is_menu_avatar())) && is_local(avatar) {
                // A positive timer makes the game render the local player model, which third person needs.
                let timer = this.show_self_override_timer();
                timer.write(timer.read().max(0.1));
            }
        }
    }
    // SAFETY: installed hook; `VisualsUpdateFn` is the signature of the target.
    unsafe { VISUALS_UPDATE.original::<VisualsUpdateFn>()(this) }
}

unsafe extern "C" fn hooked_grab_logic(this: PhysGrabber) {
    if !(settings::cheat().grab.unlimited_range && is_local_grabber(this)) {
        // SAFETY: installed hook; `GrabLogicFn` is the signature of the target.
        return unsafe { GRAB_LOGIC.original::<GrabLogicFn>()(this) };
    }
    // SAFETY: `this` is the live local grabber; the range is restored right after the original call.
    unsafe {
        let range = this.grab_range();
        let cached = range.read();
        range.write(UNLIMITED_RANGE);
        GRAB_LOGIC.original::<GrabLogicFn>()(this);
        range.write(cached);
    }
}

unsafe extern "C" fn hooked_ray_check(this: PhysGrabber, grab: MonoBool) {
    if !(settings::cheat().grab.unlimited_range && is_local_grabber(this)) {
        // SAFETY: installed hook; `RayCheckFn` is the signature of the target.
        return unsafe { RAY_CHECK.original::<RayCheckFn>()(this, grab) };
    }
    // SAFETY: `this` is the live local grabber; the range and the raycast flag are restored right after the original call.
    unsafe {
        let range = this.grab_range();
        let cached = range.read();
        range.write(UNLIMITED_RANGE);
        UNLIMITED_RAYCAST.store(true, Ordering::Relaxed);
        RAY_CHECK.original::<RayCheckFn>()(this, grab);
        UNLIMITED_RAYCAST.store(false, Ordering::Relaxed);
        range.write(cached);
    }
}

unsafe extern "C" fn hooked_raycast(
    origin: *mut c_void,
    direction: *mut c_void,
    hit: *mut c_void,
    max_distance: f32,
    layer_mask: i32,
    query: i32,
) -> MonoBool {
    let max_distance = if UNLIMITED_RAYCAST.load(Ordering::Relaxed) {
        UNLIMITED_RANGE
    } else {
        max_distance
    };
    // SAFETY: installed hook; `RaycastFn` is the signature of the target.
    unsafe {
        PHYSICS_RAYCAST.original::<RaycastFn>()(
            origin,
            direction,
            hit,
            max_distance,
            layer_mask,
            query,
        )
    }
}

/// Returns `true` if `detector` belongs to a valuable that must not be damaged.
fn is_protected_valuable(detector: PhysGrabObjectImpactDetector) -> bool {
    // SAFETY: the game passes a live detector; checked for null before reading.
    settings::cheat().valuables.unbreakable
        && detector
            .non_null()
            .is_some_and(|d| flag(unsafe { read(d.is_valuable()) }))
}

unsafe extern "C" fn hooked_break(
    this: PhysGrabObjectImpactDetector,
    force: f32,
    point: *mut c_void,
    kind: i32,
    loud: MonoBool,
) {
    if is_protected_valuable(this) {
        return;
    }
    // SAFETY: installed hook; `BreakFn` is the signature of the target.
    unsafe { IMPACT_BREAK.original::<BreakFn>()(this, force, point, kind, loud) }
}

unsafe extern "C" fn hooked_destroy_object(
    this: PhysGrabObjectImpactDetector,
    effects: MonoBool,
    forced: MonoBool,
) {
    if is_protected_valuable(this) {
        return;
    }
    // SAFETY: installed hook; `DestroyObjectFn` is the signature of the target.
    unsafe { IMPACT_DESTROY.original::<DestroyObjectFn>()(this, effects, forced) }
}

unsafe extern "C" fn hooked_battery_update(this: ItemBattery) {
    if settings::cheat().items.inf_battery && !this.0.is_null() {
        // The master derives the battery bars from `batteryLife`, so topping it up before Update lets the game resync bars and clients itself.
        // SAFETY: `this` is live; the grab object field holds null or a live object.
        unsafe {
            let held = read(this.phys_grab_object())
                .non_null()
                .is_some_and(|grab| flag(read(grab.grabbed_local())));
            if held && read(this.battery_life()) < 100.0 {
                write(this.battery_life(), 100.0);
            }
        }
    }
    // SAFETY: installed hook; `BatteryUpdateFn` is the signature of the target.
    unsafe { BATTERY_UPDATE.original::<BatteryUpdateFn>()(this) }
}

unsafe extern "C" fn hooked_pre_render(camera: Camera) {
    world::on_pre_render(camera);
    // SAFETY: installed hook; `PreRenderFn` is the signature of the target.
    unsafe { CAMERA_PRE_RENDER.original::<PreRenderFn>()(camera) }
}

unsafe extern "C" fn hooked_gun_update(this: ItemGun) {
    world::update_gun_laser(this);
    super::aimbot::apply_no_recoil(this);
    // SAFETY: installed hook; `GunUpdateFn` is the signature of the target.
    unsafe { GUN_UPDATE.original::<GunUpdateFn>()(this) }
}

/// The game computes how a held weapon should be turned in `FixedUpdate`; the aimbot overrides that right after it.
unsafe extern "C" fn hooked_gun_fixed_update(this: ItemGun) {
    // SAFETY: installed hook; `GunUpdateFn` is the signature of the target.
    unsafe { GUN_FIXED_UPDATE.original::<GunUpdateFn>()(this) };
    if !this.0.is_null() {
        super::aimbot::after_gun_fixed_update(this);
    }
}

unsafe extern "C" fn hooked_set_run_level(this: RunManager) {
    if let Some(level) = this.non_null().and_then(world::pick_run_level) {
        // SAFETY: `this` is live; the field takes a Level from the manager's own list.
        unsafe { write(this.level_current(), level) };
        return;
    }
    // SAFETY: installed hook; `SetRunLevelFn` is the signature of the target.
    unsafe { SET_RUN_LEVEL.original::<SetRunLevelFn>()(this) }
}

unsafe extern "C" fn hooked_over_charge(this: PhysGrabber, amount: f32, multiplier: f32) {
    if settings::cheat().grab.no_overcharge {
        return;
    }
    // SAFETY: installed hook; `OverChargeFn` is the signature of the target.
    unsafe { OVER_CHARGE.original::<OverChargeFn>()(this, amount, multiplier) }
}

unsafe extern "C" fn hooked_head_energy(this: SpectateCamera) {
    if settings::cheat().vision.head_max_battery && !this.0.is_null() {
        // SAFETY: `this` is live.
        unsafe {
            write(this.head_energy(), 9_999.0);
            write(this.head_energy_enough(), 1);
        }
    }
    // SAFETY: installed hook; `HeadEnergyFn` is the signature of the target.
    unsafe { HEAD_ENERGY.original::<HeadEnergyFn>()(this) }
}

unsafe extern "C" fn hooked_enemy_fixed_update(this: EnemyRigidbody) {
    if settings::cheat().enemies.no_grab_max_time && !world::is_client() && !this.0.is_null() {
        // SAFETY: `this` is live.
        unsafe {
            write(this.grab_shake_release_timer(), 0.0);
            write(this.grab_time_current(), 0.0);
        }
    }
    // SAFETY: installed hook; `EnemyFixedUpdateFn` is the signature of the target.
    unsafe { ENEMY_FIXED_UPDATE.original::<EnemyFixedUpdateFn>()(this) }
}

/// Lets clients follow enemy health, which the game changes only on the host: see [`super::enemy_health`].
unsafe extern "C" fn hooked_enemy_hurt_rpc(
    this: EnemyHealth,
    damage: i32,
    direction: *mut c_void,
    info: *mut c_void,
) {
    // SAFETY: installed hook; `EnemyHurtRpcFn` is the signature of the target, and the struct pointers are forwarded untouched.
    unsafe { ENEMY_HURT_RPC.original::<EnemyHurtRpcFn>()(this, damage, direction, info) };
    super::enemy_health::on_hurt(this, damage);
}

unsafe extern "C" fn hooked_enemy_on_spawn(this: EnemyHealth) {
    // SAFETY: installed hook; `EnemyOnSpawnFn` is the signature of the target.
    unsafe { ENEMY_ON_SPAWN.original::<EnemyOnSpawnFn>()(this) };
    super::enemy_health::on_spawn(this);
}

unsafe extern "C" fn hooked_cosmetic_loops(this: ValuableDirector) -> i32 {
    if settings::cheat().cosmetics.remove_limit && !this.0.is_null() {
        // SAFETY: `this` is live.
        return unsafe { read(this.cosmetic_world_objects_level_loops_max()) };
    }
    // SAFETY: installed hook; `CosmeticLoopsFn` is the signature of the target.
    unsafe { COSMETIC_LOOPS.original::<CosmeticLoopsFn>()(this) }
}

unsafe extern "C" fn hooked_state_set(this: ExtractionPoint, state: i32) {
    if settings::cheat().extraction.freeze && state == ExtractionState::success() {
        return;
    }
    // SAFETY: installed hook; `StateSetFn` is the signature of the target.
    unsafe { EXTRACTION_STATE_SET.original::<StateSetFn>()(this, state) }
}

/// The only save limit of the game is the check at the start of `OnNewGame`, which is skipped when `maxSaveFiles` is not positive.
unsafe extern "C" fn hooked_new_game(this: MenuPageSaves) {
    if settings::cheat().saves.unlimited && !this.0.is_null() {
        // SAFETY: `this` is live.
        unsafe { write(this.max_save_files(), 0) };
    }
    // SAFETY: installed hook; `NewGameFn` is the signature of the target.
    unsafe { NEW_GAME.original::<NewGameFn>()(this) }
}

unsafe extern "C" fn hooked_script_update() {
    world::on_update_begin();
    // SAFETY: installed hook; `LoopFn` is the signature of the target.
    unsafe { LOOP_SCRIPT_UPDATE.original::<LoopFn>()() };
    world::on_update_end();
}

unsafe extern "C" fn hooked_frame_started() {
    world::on_post_late_update();
    // SAFETY: installed hook; `LoopFn` is the signature of the target.
    unsafe { LOOP_FRAME_STARTED.original::<LoopFn>()() }
}

unsafe extern "C" fn hooked_present_after_draw() {
    world::on_present_after_draw();
    // SAFETY: installed hook; `LoopFn` is the signature of the target.
    unsafe { LOOP_PRESENT_AFTER_DRAW.original::<LoopFn>()() }
}
