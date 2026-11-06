//! Aimbot for ranged weapons and the "no recoil" option.
//!
//! The aimbot works only while the local player holds an `ItemGun`; melee weapons are other classes and are never affected.
//! Every frame, [`tick`] picks an enemy inside the field of view around the crosshair and within the weapon range, optionally only one that a shot from the muzzle would reach, and turns toward its center:
//!
//! - in [`AimMode::Camera`] the camera is turned through `CameraAim.SetPlayerAim`; the game then points the held weapon where the player looks, so this also works on clients;
//! - in [`AimMode::Weapon`] the camera stays and only the weapon turns: right after `ItemGun.FixedUpdate` computes how the weapon should be held, [`after_gun_fixed_update`] replaces that orientation with one that points the muzzle at the target, and the game physics turns the weapon there. The game computes the hold orientation only on the host, so this mode is host only.
//!
//! - in [`AimMode::Rotate`] the weapon is turned with the game's "rotate object" control (held right mouse button by default), which every player has: the local grabber reports itself as rotating and sets `mouseTurningVelocity` toward the target. Both values are sent to the host with the grabber state, and the host turns the object from them for any player, so this mode works on clients. The game freezes the camera while an object is rotated.
//!
//! Weapons are physical: a shot pushes the weapon back with `gunRecoilForce` on the host and shakes the camera of everyone nearby. [`apply_no_recoil`] zeroes both for the weapon held by the local player and restores them once it is released.

use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::binding::call_thunk;
use super::classes::{
    CameraAim, EnemyDirector, EnemyParent, EnemyState, ItemGun, PhysGrabber, PlayerAvatar,
    PlayerLocalCamera, SemiFunc, read, read_static, write,
};
use super::state::ObjectId;
use super::unity::{
    self, CallResult, Component, LayerMask, Physics, Quaternion, RaycastHitClass, Rigidbody,
    Transform, Vector3, require,
};
use crate::mono::{self, Boxed, MonoBool, ObjPtr};
use crate::settings::{self, AimMode, AimTarget, CheatSettings, MENU_VISIBLE};

/// A target older than this is not applied to the weapon any more.
const LOCK_LIFETIME: Duration = Duration::from_millis(250);
/// The camera may not pitch further than the game allows: up to 70° up and 80° down.
const PITCH_RANGE: std::ops::RangeInclusive<f32> = -70.0..=80.0;
/// Turn rate of the camera at smoothing 1, per second; higher smoothing divides it.
const SMOOTH_RATE: f32 = 40.0;
/// Frame time assumed after a pause, so the first frame of aiming does not jump.
const DEFAULT_FRAME: f32 = 1.0 / 60.0;

/// Where the weapon should point, computed in the frame update and applied in the next fixed updates of that weapon.
#[derive(Clone, Copy)]
struct Lock {
    gun: ObjectId,
    point: Vector3,
    at: Instant,
}

static LOCK: Mutex<Option<Lock>> = Mutex::new(None);
/// Time of the previous camera turn, for frame-rate independent smoothing.
static LAST_TURN: Mutex<Option<Instant>> = Mutex::new(None);
/// Original `(gunRecoilForce, cameraShakeMultiplier, cameraImpactMultiplier)` of weapons whose recoil is removed.
static RECOIL: Mutex<Vec<(ObjectId, [f32; 3])>> = Mutex::new(Vec::new());
/// `gunRange` of the weapon the local player held last, as `f32` bits; `0` until one is held.
static LAST_GUN_RANGE: AtomicU32 = AtomicU32::new(0);
/// Gain from the angle between the muzzle and the target, in degrees, to the rotation speed of the "rotate object" control.
const ROTATE_GAIN: f32 = 1.5;
/// The game clamps the rotation speed of the "rotate object" control to this.
const ROTATE_MAX_SPEED: f32 = 70.0;
/// Bit of the "Enemy" layer, or `-1` until it is read.
static ENEMY_LAYER_BIT: AtomicI32 = AtomicI32::new(-1);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Forgets the target and the saved recoil values; called while no level is played, when every weapon is gone.
pub(crate) fn reset() {
    *lock(&LOCK) = None;
    *lock(&LAST_TURN) = None;
    lock(&RECOIL).clear();
}

/// `gunRange` of the weapon the local player held last, for the menu.
pub(crate) fn last_gun_range() -> Option<f32> {
    let bits = LAST_GUN_RANGE.load(Ordering::Relaxed);
    (bits != 0).then(|| f32::from_bits(bits))
}

/// An enemy the aimbot may turn to.
struct Candidate {
    point: Vector3,
    distance: f32,
    health: i32,
    name: String,
    root: Transform,
}

/// Picks a target and turns toward it; runs once per frame on the main thread while a level is played.
///
/// # Errors
///
/// Returns an error if a managed call fails.
pub(crate) fn tick(cheat: &CheatSettings) -> CallResult<()> {
    *lock(&LOCK) = None;
    let aim = cheat.aimbot;
    let key = settings::app().aimbot_key;
    let key_released = key != 0 && !crate::input::is_hotkey_down(key);
    if !aim.enabled || key_released || MENU_VISIBLE.load(Ordering::Acquire) {
        *lock(&LAST_TURN) = None;
        return Ok(());
    }
    let Some(gun) = held_gun()? else {
        *lock(&LAST_TURN) = None;
        return Ok(());
    };
    // SAFETY: the static field address was resolved at startup.
    let Some(camera) = (unsafe { read_static(CameraAim::instance()) }).non_null() else {
        return Ok(());
    };
    // The game locks the camera on something itself, e.g. while an enemy holds the player.
    // SAFETY: `camera` is live.
    if unsafe { read(camera.aim_target_timer()) } > 0.0 {
        return Ok(());
    }
    let camera_transform = Component::transform_of(camera.0)?;
    let eye = camera_transform.position()?;
    let forward = camera_transform.forward()?;
    // SAFETY: `gun` is live.
    let range = unsafe { read(gun.gun_range()) };
    // The ray from the eye passes the held weapon and may graze the player, as in the game's own aiming; both are skipped.
    let mut own = vec![Component::transform_of(gun.0)?];
    if let Some(avatar) = (unsafe { read_static(PlayerAvatar::instance()) }).non_null() {
        own.push(Component::transform_of(avatar.0)?);
    }

    // Both settings are clamped to small positive ranges, so the conversions are exact.
    let max_distance = if aim.limit_distance {
        aim.max_distance as f32
    } else {
        range.max(1.0)
    };
    let mut candidates = candidates(eye, forward, aim.fov as f32 / 2.0, max_distance)?;
    order(&mut candidates, aim.target);
    let mut target = None;
    for candidate in candidates {
        if aim.visible_only && !visible(eye, &candidate, &own)? {
            continue;
        }
        target = Some(candidate.point);
        break;
    }
    let Some(point) = target else {
        *lock(&LAST_TURN) = None;
        return Ok(());
    };
    match aim.mode {
        AimMode::Camera => turn_camera(camera, eye, point, aim.smooth),
        AimMode::Rotate => rotate_weapon(gun, point),
        AimMode::Weapon => {
            *lock(&LOCK) = Some(Lock {
                gun: gun.0 as ObjectId,
                point,
                at: Instant::now(),
            });
            Ok(())
        }
    }
}

/// The ranged weapon held by the local player, if any.
fn held_gun() -> CallResult<Option<ItemGun>> {
    // SAFETY: the static field address was resolved at startup.
    let Some(grabber) = (unsafe { read_static(PhysGrabber::instance()) }).non_null() else {
        return Ok(None);
    };
    // SAFETY: `grabber` is live; the object field holds null or a live object.
    let (grabbed, object) = unsafe {
        (
            read::<MonoBool>(grabber.grabbed()) != 0,
            read(grabber.grabbed_phys_grab_object()),
        )
    };
    let Some(object) = object.non_null().filter(|_| grabbed) else {
        return Ok(None);
    };
    Ok(ItemGun(Component::component_of(object.0, ItemGun::type_object())?).non_null())
}

/// Enemies whose center is within `half_fov` degrees of `forward` and within `range` of `eye`.
fn candidates(
    eye: Vector3,
    forward: Vector3,
    half_fov: f32,
    range: f32,
) -> CallResult<Vec<Candidate>> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(EnemyDirector::instance()) }).non_null() else {
        return Ok(Vec::new());
    };
    // SAFETY: `director` is live; the list holds EnemyParent objects, copied before any managed call.
    let parents: Vec<EnemyParent> =
        unsafe { mono::list_slice::<EnemyParent>(read(director.enemies_spawned())) }.to_vec();
    let mut found = Vec::new();
    for parent in parents.into_iter().filter(|p| !p.0.is_null()) {
        // SAFETY: `parent` is live.
        let (spawned, enemy) = unsafe {
            (
                read::<MonoBool>(parent.spawned()) != 0,
                read(parent.enemy()),
            )
        };
        let Some(enemy) = enemy.non_null().filter(|_| spawned) else {
            continue;
        };
        // SAFETY: `enemy` is live; the nested fields hold null or live objects.
        let (state, health, center) = unsafe {
            (
                read(enemy.current_state()),
                read(enemy.health()),
                read(enemy.center_transform()),
            )
        };
        if state == EnemyState::despawn() {
            continue;
        }
        // SAFETY: checked for null before reading.
        let health = health
            .non_null()
            .map(|h| unsafe { read(h.health_current()) });
        if health.is_some_and(|h| h <= 0) {
            continue;
        }
        let point = match center.non_null() {
            Some(center) => center.position()?,
            None => Component::transform_of(enemy.0)?.position()?,
        };
        let distance = eye.distance(point);
        if distance > range || angle_between(forward, point - eye) > half_fov {
            continue;
        }
        found.push(Candidate {
            point,
            distance,
            health: health.unwrap_or(0),
            // SAFETY: `parent` is live; the field holds null or a string.
            name: unsafe { mono::read_string(read(parent.enemy_name())) }.unwrap_or_default(),
            root: Component::transform_of(parent.0)?,
        });
    }
    Ok(found)
}

/// Sorts candidates by preference; in the custom mode, types that are not enabled in the list are removed.
fn order(candidates: &mut Vec<Candidate>, mode: AimTarget) {
    match mode {
        AimTarget::Nearest => candidates.sort_by(|a, b| a.distance.total_cmp(&b.distance)),
        AimTarget::MostHealth => candidates.sort_by(|a, b| {
            b.health
                .cmp(&a.health)
                .then(a.distance.total_cmp(&b.distance))
        }),
        AimTarget::Custom => {
            let priority: Vec<String> = settings::aim_priority()
                .into_iter()
                .filter(|entry| entry.enabled)
                .map(|entry| entry.name)
                .collect();
            let rank = |c: &Candidate| priority.iter().position(|name| *name == c.name);
            candidates.retain(|c| rank(c).is_some());
            candidates.sort_by(|a, b| {
                rank(a)
                    .cmp(&rank(b))
                    .then(a.distance.total_cmp(&b.distance))
            });
        }
    }
}

/// Whether nothing stands between `eye` and the candidate: the first hit on the way, ignoring the objects of the player in `own`, belongs to that enemy or there is none.
///
/// The ray uses the layers bullets hit (whatever blocks vision, plus enemies) and, like `ItemGun.AimPositionGet`, collects every hit so the player's weapon and body can be skipped; the weapon then aims at the point the eye sees.
fn visible(eye: Vector3, candidate: &Candidate, own: &[Transform]) -> CallResult<bool> {
    let distance = eye.distance(candidate.point);
    if distance < 1e-3 {
        return Ok(true);
    }
    let direction = (candidate.point - eye) * (1.0 / distance);
    let mask = SemiFunc::vision_obstruct_mask()? | enemy_layer_bit()?;
    for hit in Physics::raycast_all(eye, direction, distance, mask)? {
        let hit_transform = RaycastHitClass::transform_of(hit)?;
        if hit_transform.0.is_null() {
            continue;
        }
        let mut skip = false;
        for &mine in own {
            if hit_transform.is_child_of(mine)? {
                skip = true;
                break;
            }
        }
        if skip {
            continue;
        }
        let reached = hit_transform.is_child_of(candidate.root)?;
        if !reached {
            trace_blocker(&candidate.name, hit_transform);
        }
        return Ok(reached);
    }
    Ok(true)
}

/// Logs what hides an enemy, once per change, so a wrong visibility check can be diagnosed from the log.
fn trace_blocker(enemy: &str, blocker: Transform) {
    static LAST: Mutex<Option<String>> = Mutex::new(None);
    let name = unity::Object::name_of(blocker.0)
        .ok()
        .flatten()
        .unwrap_or_default();
    let message = format!("{enemy} hidden by {name}");
    let mut last = lock(&LAST);
    if last.as_deref() != Some(message.as_str()) {
        crate::log_info!("aimbot: {message}");
        *last = Some(message);
    }
}

fn enemy_layer_bit() -> CallResult<i32> {
    let cached = ENEMY_LAYER_BIT.load(Ordering::Relaxed);
    if cached >= 0 {
        return Ok(cached);
    }
    let bit = LayerMask::bit_of("Enemy")?;
    ENEMY_LAYER_BIT.store(bit, Ordering::Relaxed);
    Ok(bit)
}

/// Turns the camera from its current aim toward `point`, smoothed by `smooth` (0 turns at once).
fn turn_camera(camera: CameraAim, eye: Vector3, point: Vector3, smooth: i32) -> CallResult<()> {
    let (pitch, yaw) = look_angles(point - eye);
    // SAFETY: `camera` is live.
    let (current_pitch, current_yaw) =
        unsafe { (read(camera.aim_vertical()), read(camera.aim_horizontal())) };
    let now = Instant::now();
    let dt = lock(&LAST_TURN).replace(now).map_or(DEFAULT_FRAME, |last| {
        now.duration_since(last).as_secs_f32().min(0.1)
    });
    let factor = smooth_factor(smooth, dt);
    let yaw = current_yaw + wrap_degrees(yaw - current_yaw) * factor;
    let pitch = current_pitch + (pitch - current_pitch) * factor;
    let rotation = unity::boxed_quaternion(euler_quaternion(pitch, yaw));
    // SAFETY: main thread; `SetPlayerAim` is `void (CameraAim, Quaternion, bool)` and takes the quaternion boxed in the thunk.
    unsafe {
        call_thunk!(
            CameraAim::set_player_aim(),
            "CameraAim.SetPlayerAim",
            fn(CameraAim, *const Boxed<Quaternion>, MonoBool) -> (),
            (camera, rotation.as_ptr(), 1)
        )
    }
}

/// Steers the held weapon toward `point` with the game's "rotate object" control: the grabber is marked as rotating for this frame and its rotation speed is set from the angle the muzzle still has to turn, measured in the view frame.
fn rotate_weapon(gun: ItemGun, point: Vector3) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let grabber = PhysGrabber(require(
        unsafe { read_static(PhysGrabber::instance()) }.0,
        "PhysGrabber",
    )?);
    // SAFETY: `gun` and `grabber` are live; their fields hold null or live objects.
    let (muzzle, avatar) = unsafe { (read(gun.gun_muzzle()), read(grabber.player_avatar())) };
    let muzzle = Transform(require(muzzle.0, "ItemGun.gunMuzzle")?);
    let view = view_transform(PlayerAvatar(require(avatar.0, "PlayerAvatar")?))?;
    let view_rotation = conjugate(view.rotation()?);
    let (now_pitch, now_yaw) = look_angles(rotate(view_rotation, muzzle.forward()?));
    let (goal_pitch, goal_yaw) = look_angles(rotate(view_rotation, point - muzzle.position()?));
    let velocity = rotate_velocity(wrap_degrees(goal_yaw - now_yaw), goal_pitch - now_pitch);
    // SAFETY: `grabber` is live; the game reads both fields in its next frame, and `isRotatingTimer` is what holding the rotate key sets.
    unsafe {
        write(grabber.is_rotating_timer(), 0.1);
        write(grabber.mouse_turning_velocity(), velocity);
    }
    Ok(())
}

/// The rotation speed of the "rotate object" control that turns the object by `yaw` degrees right and `pitch` degrees down in the view frame.
///
/// The game turns by `-x` degrees around the view up axis and by `y` around the view right axis, so `x` is the negated yaw.
fn rotate_velocity(yaw: f32, pitch: f32) -> Vector3 {
    let x = (-yaw * ROTATE_GAIN).clamp(-ROTATE_MAX_SPEED, ROTATE_MAX_SPEED);
    let y = (pitch * ROTATE_GAIN).clamp(-ROTATE_MAX_SPEED, ROTATE_MAX_SPEED);
    let length = (x * x + y * y).sqrt();
    let scale = if length > ROTATE_MAX_SPEED {
        ROTATE_MAX_SPEED / length
    } else {
        1.0
    };
    Vector3::new(x * scale, y * scale, 0.0)
}

/// The transform the game aims and rotates grabbed objects from: the camera, or what overrides it.
fn view_transform(avatar: PlayerAvatar) -> CallResult<Transform> {
    // SAFETY: `avatar` is live; the camera field holds null or a live component.
    let camera = unsafe { read(avatar.local_camera()) };
    let camera = PlayerLocalCamera(require(camera.0, "PlayerLocalCamera")?);
    // SAFETY: main thread; `GetOverrideTransform` is `Transform (PlayerLocalCamera)`.
    let view = unsafe {
        call_thunk!(
            PlayerLocalCamera::get_override_transform(),
            "PlayerLocalCamera.GetOverrideTransform",
            fn(PlayerLocalCamera) -> Transform,
            (camera)
        )
    }?;
    Ok(Transform(require(view.0, "camera override transform")?))
}

/// Points the weapon at the current target right after the game computed how the weapon should be held; called after `ItemGun.FixedUpdate`.
///
/// Mirrors `ItemGun.AimTargetUpdate` for the local grabber, with the target instead of the point under the crosshair.
pub(crate) fn after_gun_fixed_update(gun: ItemGun) {
    let Some(target) = *lock(&LOCK) else {
        return;
    };
    if target.gun != gun.0 as ObjectId || target.at.elapsed() > LOCK_LIFETIME {
        return;
    }
    if let Err(error) = aim_weapon(gun, target.point) {
        super::world::report("aimbot weapon", error);
    }
}

fn aim_weapon(gun: ItemGun, point: Vector3) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let grabber = PhysGrabber(require(
        unsafe { read_static(PhysGrabber::instance()) }.0,
        "PhysGrabber",
    )?);
    // SAFETY: `gun` and `grabber` are live; their fields hold null or live objects.
    let (grab, held, rotating, avatar, phys_rotation) = unsafe {
        (
            read(gun.phys_grab_object()),
            read(grabber.grabbed_phys_grab_object()),
            read::<MonoBool>(grabber.is_rotating()) != 0,
            read(grabber.player_avatar()),
            read(grabber.phys_rotation()),
        )
    };
    // The player turns the weapon by hand while rotating; the game does not aim it then either.
    if grab.0.is_null() || held != grab || rotating {
        return Ok(());
    }
    // SAFETY: `grab` is live.
    let (body, grabbers) = unsafe {
        (
            read(grab.rb()),
            mono::list_slice::<ObjPtr>(read(grab.player_grabbing())).len(),
        )
    };
    let body_position = Rigidbody::position(require(body, "Rigidbody")?)?;
    let gun_transform = Component::transform_of(gun.0)?;
    let gun_rotation = gun_transform.rotation()?;
    // SAFETY: `gun` is live.
    let muzzle = unsafe { read(gun.gun_muzzle()) };
    let muzzle = Transform(require(muzzle.0, "ItemGun.gunMuzzle")?);
    let to_gun = conjugate(gun_rotation);
    let muzzle_rotation = multiply(to_gun, muzzle.rotation()?);
    let muzzle_offset = rotate(to_gun, muzzle.position()? - gun_transform.position()?);

    let view = view_transform(PlayerAvatar(require(avatar.0, "PlayerAvatar")?))?;

    let mut hold = quaternion_call(|| {
        let (body_position, point, up, offset, muzzle_rotation) = (
            unity::boxed_vector3(body_position),
            unity::boxed_vector3(point),
            unity::boxed_vector3(view.up()?),
            unity::boxed_vector3(muzzle_offset),
            unity::boxed_quaternion(muzzle_rotation),
        );
        // SAFETY: main thread; `AimRotationGet` is `Quaternion (ItemGun, Vector3, Vector3, Vector3, Vector3, Quaternion)`; value arguments are boxed and the result is returned boxed.
        unsafe {
            call_thunk!(
                ItemGun::aim_rotation_get(),
                "ItemGun.AimRotationGet",
                fn(
                    ItemGun,
                    *const Boxed<Vector3>,
                    *const Boxed<Vector3>,
                    *const Boxed<Vector3>,
                    *const Boxed<Vector3>,
                    *const Boxed<Quaternion>,
                ) -> *const Boxed<Quaternion>,
                (
                    gun,
                    body_position.as_ptr(),
                    point.as_ptr(),
                    up.as_ptr(),
                    offset.as_ptr(),
                    muzzle_rotation.as_ptr()
                )
            )
        }
    })?;
    if grabbers == 1 {
        let current = unity::boxed_quaternion(hold);
        // SAFETY: main thread; `AimGravityRotationGet` is `Quaternion (ItemGun, PhysGrabber, Quaternion)`, which compensates the sag of a weapon held by one player.
        hold = quaternion_call(|| unsafe {
            call_thunk!(
                ItemGun::aim_gravity_rotation_get(),
                "ItemGun.AimGravityRotationGet",
                fn(ItemGun, PhysGrabber, *const Boxed<Quaternion>) -> *const Boxed<Quaternion>,
                (gun, grabber, current.as_ptr())
            )
        })?;
    }
    // SAFETY: main thread; `GamepadMeleeRotationGet` is `Quaternion (PhysGrabber)`, returned boxed.
    let melee = quaternion_call(|| unsafe {
        call_thunk!(
            PhysGrabber::gamepad_melee_rotation_get(),
            "PhysGrabber.GamepadMeleeRotationGet",
            fn(PhysGrabber) -> *const Boxed<Quaternion>,
            (grabber)
        )
    })?;
    // The game stores the hold orientation relative to the camera and the grab rotation; this is its formula.
    let relative = multiply(
        multiply(
            conjugate(multiply(melee, phys_rotation)),
            conjugate(view.rotation()?),
        ),
        hold,
    );
    // SAFETY: `grabber` is live.
    unsafe {
        write(
            grabber.camera_relative_grabbed_forward(),
            rotate(relative, Vector3::new(0.0, 0.0, 1.0)),
        );
        write(
            grabber.camera_relative_grabbed_up(),
            rotate(relative, Vector3::new(0.0, 1.0, 0.0)),
        );
    }
    Ok(())
}

/// Unboxes the quaternion returned by a thunk call.
fn quaternion_call(
    call: impl FnOnce() -> CallResult<*const Boxed<Quaternion>>,
) -> CallResult<Quaternion> {
    let boxed = call()?;
    // SAFETY: the thunks passed here return null or a boxed Quaternion.
    unsafe { Boxed::unbox(boxed) }.ok_or(unity::CallError::Null("Quaternion result"))
}

/// Removes the recoil of the weapon held by the local player and restores it once the weapon is released or the option is off; called before each `ItemGun.Update`.
pub(crate) fn apply_no_recoil(gun: ItemGun) {
    if gun.0.is_null() {
        return;
    }
    // SAFETY: `gun` is the live object whose Update is running; the grab object field holds null or a live object.
    let held = unsafe { read(gun.phys_grab_object()) }
        .non_null()
        .is_some_and(|grab| unsafe { read::<MonoBool>(grab.grabbed_local()) } != 0);
    if held {
        // SAFETY: `gun` is live.
        LAST_GUN_RANGE.store(
            unsafe { read(gun.gun_range()) }.to_bits(),
            Ordering::Relaxed,
        );
    }
    let remove = settings::cheat().aimbot.no_recoil && held;
    let id = gun.0 as ObjectId;
    let mut saved = lock(&RECOIL);
    let index = saved.iter().position(|(gun, _)| *gun == id);
    // SAFETY: `gun` is live.
    unsafe {
        match (remove, index) {
            (true, found) => {
                if found.is_none() {
                    saved.push((
                        id,
                        [
                            read(gun.gun_recoil_force()),
                            read(gun.camera_shake_multiplier()),
                            read(gun.camera_impact_multiplier()),
                        ],
                    ));
                }
                write(gun.gun_recoil_force(), 0.0);
                write(gun.camera_shake_multiplier(), 0.0);
                write(gun.camera_impact_multiplier(), 0.0);
            }
            (false, Some(index)) => {
                let (_, [force, shake, impact]) = saved.swap_remove(index);
                write(gun.gun_recoil_force(), force);
                write(gun.camera_shake_multiplier(), shake);
                write(gun.camera_impact_multiplier(), impact);
            }
            (false, None) => {}
        }
    }
}

/// Screen radius in pixels of a cone of `fov` degrees around the view direction, for a camera with a vertical field of view of `camera_fov` degrees and a screen `screen_height` pixels high; `None` if the cone covers the whole screen.
pub(crate) fn fov_radius(fov: f32, camera_fov: f32, screen_height: f32) -> Option<f32> {
    if fov >= 179.0 || !(1.0..179.0).contains(&camera_fov) {
        return None;
    }
    let ratio = (fov.to_radians() / 2.0).tan() / (camera_fov.to_radians() / 2.0).tan();
    Some(ratio * screen_height / 2.0)
}

/// Angle in degrees between two directions.
fn angle_between(a: Vector3, b: Vector3) -> f32 {
    let length =
        (a.x * a.x + a.y * a.y + a.z * a.z).sqrt() * (b.x * b.x + b.y * b.y + b.z * b.z).sqrt();
    if length < 1e-6 {
        return 0.0;
    }
    let cos = (a.x * b.x + a.y * b.y + a.z * b.z) / length;
    cos.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Camera `(pitch, yaw)` in degrees that look along `direction`, as `CameraAim` stores them: pitch positive downward, clamped to [`PITCH_RANGE`].
fn look_angles(direction: Vector3) -> (f32, f32) {
    let horizontal = (direction.x * direction.x + direction.z * direction.z).sqrt();
    let yaw = direction.x.atan2(direction.z).to_degrees();
    let pitch = (-direction.y).atan2(horizontal).to_degrees();
    (pitch.clamp(*PITCH_RANGE.start(), *PITCH_RANGE.end()), yaw)
}

/// Wraps an angle difference into `-180..=180` degrees, so the camera turns the short way.
fn wrap_degrees(angle: f32) -> f32 {
    (angle + 180.0).rem_euclid(360.0) - 180.0
}

/// Share of the remaining turn done this frame.
fn smooth_factor(smooth: i32, dt: f32) -> f32 {
    if smooth <= 0 {
        return 1.0;
    }
    // Smoothing is at most 20, so the conversion is exact.
    1.0 - (-SMOOTH_RATE / smooth as f32 * dt).exp()
}

/// `Quaternion.Euler(pitch, yaw, 0)`: yaw around Y applied after pitch around X.
fn euler_quaternion(pitch: f32, yaw: f32) -> Quaternion {
    let (sx, cx) = (pitch.to_radians() / 2.0).sin_cos();
    let (sy, cy) = (yaw.to_radians() / 2.0).sin_cos();
    Quaternion {
        x: cy * sx,
        y: sy * cx,
        z: -sy * sx,
        w: cy * cx,
    }
}

fn multiply(a: Quaternion, b: Quaternion) -> Quaternion {
    Quaternion {
        x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    }
}

/// Inverse of a unit quaternion.
fn conjugate(q: Quaternion) -> Quaternion {
    Quaternion {
        x: -q.x,
        y: -q.y,
        z: -q.z,
        w: q.w,
    }
}

/// Rotates `v` by the unit quaternion `q`.
fn rotate(q: Quaternion, v: Vector3) -> Vector3 {
    let p = multiply(
        multiply(
            q,
            Quaternion {
                x: v.x,
                y: v.y,
                z: v.z,
                w: 0.0,
            },
        ),
        conjugate(q),
    );
    Vector3::new(p.x, p.y, p.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vector3, b: Vector3) -> bool {
        a.distance(b) < 1e-4
    }

    #[test]
    fn euler_quaternion_looks_along_its_angles() {
        let forward = Vector3::new(0.0, 0.0, 1.0);
        assert!(close(
            rotate(euler_quaternion(0.0, 90.0), forward),
            Vector3::new(1.0, 0.0, 0.0)
        ));
        // Positive pitch looks down, as in Unity.
        let down = rotate(euler_quaternion(30.0, 0.0), forward);
        assert!(down.y < 0.0 && (down.y + 0.5).abs() < 1e-4);
        for direction in [Vector3::new(3.0, -1.0, 2.0), Vector3::new(-1.0, 0.5, -4.0)] {
            let (pitch, yaw) = look_angles(direction);
            let looked = rotate(euler_quaternion(pitch, yaw), forward);
            let length = direction.distance(Vector3::ZERO);
            assert!(close(looked, direction * (1.0 / length)), "{looked:?}");
        }
    }

    #[test]
    fn pitch_is_clamped_like_the_game() {
        assert_eq!(look_angles(Vector3::new(0.0, -10.0, 0.1)).0, 80.0);
        assert_eq!(look_angles(Vector3::new(0.0, 10.0, 0.1)).0, -70.0);
    }

    #[test]
    fn quaternion_helpers_invert() {
        let q = multiply(euler_quaternion(20.0, 130.0), euler_quaternion(-5.0, 10.0));
        let v = Vector3::new(0.3, -2.0, 1.5);
        assert!(close(rotate(conjugate(q), rotate(q, v)), v));
    }

    #[test]
    fn rotate_velocity_turns_toward_the_target() {
        let right = rotate_velocity(10.0, 0.0);
        assert!(right.x < 0.0 && right.y == 0.0, "yaw right is a negative x");
        let down = rotate_velocity(0.0, 5.0);
        assert!(down.y > 0.0 && down.x == 0.0);
        let far = rotate_velocity(170.0, -170.0);
        assert!((far.distance(Vector3::ZERO) - ROTATE_MAX_SPEED).abs() < 1e-3);
    }

    #[test]
    fn angles_wrap_the_short_way() {
        assert_eq!(wrap_degrees(350.0), -10.0);
        assert_eq!(wrap_degrees(-190.0), 170.0);
        assert_eq!(wrap_degrees(45.0), 45.0);
    }

    #[test]
    fn angle_between_directions() {
        let a = Vector3::new(0.0, 0.0, 1.0);
        assert!((angle_between(a, Vector3::new(1.0, 0.0, 1.0)) - 45.0).abs() < 1e-3);
        assert!((angle_between(a, Vector3::new(0.0, 0.0, -2.0)) - 180.0).abs() < 1e-3);
    }

    #[test]
    fn smoothing_turns_part_of_the_way() {
        assert_eq!(smooth_factor(0, 0.016), 1.0);
        let fast = smooth_factor(1, 0.016);
        let slow = smooth_factor(20, 0.016);
        assert!(0.0 < slow && slow < fast && fast < 1.0);
    }

    #[test]
    fn fov_circle_matches_the_camera() {
        let radius = fov_radius(70.0, 70.0, 1080.0).unwrap();
        assert!((radius - 540.0).abs() < 0.01);
        assert!(fov_radius(180.0, 70.0, 1080.0).is_none());
        assert!(fov_radius(10.0, 70.0, 1080.0).unwrap() < 100.0);
    }
}
