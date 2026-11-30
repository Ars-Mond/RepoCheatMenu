//! The radar: a top-down view around the camera with the level plan and the things the player chose to see.
//!
//! The level plan comes from the game's own map. For every floor and wall piece of the level (`DirtFinderMapFloor` / `DirtFinderMapWall`) the game builds a scaled copy under `Map.Layers`, a `MapObject` whose `parent` is the level piece.
//! The mesh bounds of each copy, measured from the copy's position and divided by `Map.Scale`, give the outline of the level piece in world units, placed at the level piece.
//! Collecting them walks thousands of objects, so it happens a few times while the map is being generated and stops once the count stays the same; a new level starts over.
//!
//! Every frame, the pieces of the floor the camera is on and the dots within reach are moved to the camera and turned so that up is the view direction.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::classes::{
    DirtFinderMapFloor, DirtFinderMapWall, EnemyDirector, EnemyParent, EnemyState, GameDirector,
    Map, MapObject, PlayerAvatar, ValuableDirector, ValuableObject, read, read_static,
};
use super::state::{RadarDot, RadarDotKind, RadarFrame};
use super::unity::{CallResult, Camera, Component, Mesh, MeshFilter, Transform, Vector3};
use crate::mono::{self, MonoBool, ObjPtr};
use crate::settings::{CheatSettings, RadarSettings};

/// How often the level plan is collected again while the map may still be growing.
const REFRESH_INTERVAL: Duration = Duration::from_secs(3);
/// The plan is final once this many collections in a row found the same number of pieces.
const STABLE_CHECKS: u8 = 2;
/// Height of the camera above the floor it stands on, in meters, used to find the current floor.
const EYE_HEIGHT: f32 = 1.5;
/// A dot farther than this above or below the camera is drawn as being on another floor.
const OTHER_FLOOR_HEIGHT: f32 = 2.5;
/// Floor kinds (`DirtFinderMapFloor.FloorType`) that the game draws as walls: the truck, used and inactive walls.
const FLOOR_KINDS_AS_WALL: [i32; 3] = [7, 9, 11];
/// Wall kinds (`DirtFinderMapWall.WallType`) that are plain walls; doors and stairs are left out, so they show as gaps.
const WALL_KINDS: [i32; 9] = [0, 5, 6, 7, 8, 9, 17, 18, 21];

/// One floor or wall piece of the level, in world units.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    /// Corners on the ground, as world `[x, z]`.
    corners: [[f32; 2]; 4],
    center: [f32; 2],
    /// Distance from the center to the farthest corner.
    radius: f32,
    /// Map layer (floor) of the piece.
    layer: i32,
    wall: bool,
}

/// The collected level plan of one map.
struct Plan {
    map: usize,
    pieces: Arc<Vec<Piece>>,
    objects: usize,
    stable: u8,
    next_check: Instant,
    layer_height: f32,
}

static PLAN: Mutex<Option<Plan>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Forgets the level plan; called while no level is played.
pub(crate) fn reset() {
    *lock(&PLAN) = None;
}

/// The pieces of the current map and its floor height, collecting them again when due.
fn plan() -> CallResult<Option<(Arc<Vec<Piece>>, f32)>> {
    // SAFETY: the static field address was resolved at startup.
    let Some(map) = (unsafe { read_static(Map::instance()) }).non_null() else {
        return Ok(None);
    };
    let id = map.0 as usize;
    let mut guard = lock(&PLAN);
    let due = guard.as_ref().is_none_or(|plan| {
        plan.map != id || (plan.stable < STABLE_CHECKS && Instant::now() >= plan.next_check)
    });
    if due {
        let previous = guard.take().filter(|plan| plan.map == id);
        // The lock guards only the cached plan; collecting it does not re-enter this module.
        let objects = Component::components_in_children_of(map.0, MapObject::type_object(), true)?;
        // SAFETY: the array holds MapObject components, copied before any managed call.
        let objects = unsafe { mono::array_slice::<MapObject>(objects) }.to_vec();
        // SAFETY: `map` is live.
        let (scale, layer_height) = unsafe { (read(map.scale()), read(map.layer_height())) };
        let plan = match previous {
            Some(mut plan) if plan.objects == objects.len() => {
                plan.stable += 1;
                plan.next_check = Instant::now() + REFRESH_INTERVAL;
                plan
            }
            _ => {
                let pieces = collect_pieces(&objects, scale, layer_height);
                Plan {
                    map: id,
                    pieces: Arc::new(pieces),
                    objects: objects.len(),
                    stable: 0,
                    next_check: Instant::now() + REFRESH_INTERVAL,
                    layer_height,
                }
            }
        };
        *guard = Some(plan);
    }
    Ok(guard
        .as_ref()
        .map(|plan| (Arc::clone(&plan.pieces), plan.layer_height)))
}

/// Outlines of the level pieces behind `objects`; pieces that fail to read are skipped.
fn collect_pieces(objects: &[MapObject], scale: f32, layer_height: f32) -> Vec<Piece> {
    if !(scale > 0.0 && layer_height > 0.0) {
        return Vec::new();
    }
    let mut pieces = Vec::with_capacity(objects.len());
    for &object in objects.iter().filter(|o| !o.0.is_null()) {
        match object_pieces(object, scale, layer_height) {
            Ok(found) => pieces.extend(found),
            Err(error) => super::world::report("radar map", error),
        }
    }
    crate::log_info!(
        "radar: {} map pieces from {} map objects",
        pieces.len(),
        objects.len()
    );
    pieces
}

/// Whether a level piece is drawn as a wall (`Some(true)`), as floor (`Some(false)`) or not at all.
fn piece_role(parent: Transform) -> CallResult<Option<bool>> {
    if let Some(floor) = DirtFinderMapFloor(Component::component_of(
        parent.0,
        DirtFinderMapFloor::type_object(),
    )?)
    .non_null()
    {
        // SAFETY: `floor` is a live component.
        let kind = unsafe { read(floor.kind()) };
        return Ok(Some(FLOOR_KINDS_AS_WALL.contains(&kind)));
    }
    if let Some(wall) = DirtFinderMapWall(Component::component_of(
        parent.0,
        DirtFinderMapWall::type_object(),
    )?)
    .non_null()
    {
        // SAFETY: `wall` is a live component.
        let kind = unsafe { read(wall.kind()) };
        return Ok(WALL_KINDS.contains(&kind).then_some(true));
    }
    Ok(None)
}

/// The pieces of one map object: one per mesh of its copy.
fn object_pieces(object: MapObject, scale: f32, layer_height: f32) -> CallResult<Vec<Piece>> {
    // SAFETY: `object` is live; the field holds null or a live transform.
    let Some(parent) = (unsafe { read(object.parent()) }).non_null() else {
        return Ok(Vec::new());
    };
    let Some(wall) = piece_role(parent)? else {
        return Ok(Vec::new());
    };
    let origin = parent.position()?;
    let copy = Component::transform_of(object.0)?.position()?;
    let layer = layer_of(origin.y, layer_height);
    let filters = Component::components_in_children_of(object.0, MeshFilter::type_object(), true)?;
    // SAFETY: the array holds MeshFilter components, copied before any managed call.
    let filters = unsafe { mono::array_slice::<ObjPtr>(filters) }.to_vec();
    let mut pieces = Vec::new();
    for filter in filters.into_iter().filter(|f| !f.is_null()) {
        let mesh = MeshFilter::mesh(filter)?;
        if mesh.is_null() {
            continue;
        }
        let bounds = Mesh::bounds_of(mesh)?;
        let transform = Component::transform_of(filter)?;
        let (c, e) = (bounds.center, bounds.extents);
        let mut corners = [[0.0f32; 2]; 4];
        for (corner, (sx, sz)) in
            corners
                .iter_mut()
                .zip([(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)])
        {
            let local = Vector3::new(c.x + sx * e.x, c.y - e.y, c.z + sz * e.z);
            let world = transform.point_to_world(local)?;
            // The copy is the level piece shrunk by `scale` around the copy's position.
            *corner = [
                origin.x + (world.x - copy.x) / scale,
                origin.z + (world.z - copy.z) / scale,
            ];
        }
        pieces.push(piece(corners, layer, wall));
    }
    Ok(pieces)
}

fn piece(corners: [[f32; 2]; 4], layer: i32, wall: bool) -> Piece {
    let center = [
        corners.iter().map(|p| p[0]).sum::<f32>() / 4.0,
        corners.iter().map(|p| p[1]).sum::<f32>() / 4.0,
    ];
    let radius = corners
        .iter()
        .map(|p| (p[0] - center[0]).hypot(p[1] - center[1]))
        .fold(0.0, f32::max);
    Piece {
        corners,
        center,
        radius,
        layer,
        wall,
    }
}

/// The map layer of a height, as the game computes it in `Map.GetLayerParent`.
fn layer_of(y: f32, layer_height: f32) -> i32 {
    // Layers are small whole numbers, so the conversion is exact.
    ((y + 0.1) / layer_height).floor() as i32
}

/// Moves world `[x, z]` points to the radar: relative to `center`, turned by `yaw` so that the view direction points up.
#[derive(Clone, Copy)]
struct View {
    center: [f32; 2],
    sin: f32,
    cos: f32,
}

impl View {
    fn new(center: [f32; 2], yaw: f32) -> Self {
        let (sin, cos) = yaw.sin_cos();
        Self { center, sin, cos }
    }

    fn apply(self, point: [f32; 2]) -> [f32; 2] {
        let (dx, dz) = (point[0] - self.center[0], point[1] - self.center[1]);
        [dx * self.cos - dz * self.sin, dx * self.sin + dz * self.cos]
    }
}

/// Builds the radar of this frame, or `None` while it is off or there is no camera.
///
/// # Errors
///
/// Returns an error if a managed call fails.
pub(crate) fn frame(cheat: &CheatSettings) -> CallResult<Option<RadarFrame>> {
    let radar = cheat.radar;
    if !radar.enabled {
        return Ok(None);
    }
    // SAFETY: the static field address was resolved at startup; the camera is read from a non-null director.
    let camera = unsafe { read_static(GameDirector::instance()) }
        .non_null()
        .map(|director| unsafe { read(director.main_camera()) });
    let Some(camera) = camera.and_then(Camera::non_null) else {
        return Ok(None);
    };
    let transform = Component::transform_of(camera.0)?;
    let eye = transform.position()?;
    let forward = transform.forward()?;
    let yaw = forward.x.atan2(forward.z);
    let view = View::new([eye.x, eye.z], if radar.rotate { yaw } else { 0.0 });
    // Things up to the corners of the square stay visible.
    let reach = radar.range as f32 * std::f32::consts::SQRT_2;
    let mut frame = RadarFrame {
        corner: radar.corner,
        // Both settings are clamped to small ranges, so the conversions are exact.
        size: radar.size as f32,
        range: radar.range as f32,
        heading: if radar.rotate { 0.0 } else { yaw },
        ..RadarFrame::default()
    };

    if radar.show_map {
        if let Some((pieces, layer_height)) = plan()? {
            let layer = layer_of(eye.y - EYE_HEIGHT, layer_height);
            for piece in pieces.iter().filter(|p| p.layer == layer) {
                let distance = (piece.center[0] - eye.x).hypot(piece.center[1] - eye.z);
                if distance - piece.radius > reach {
                    continue;
                }
                let quad = piece.corners.map(|p| view.apply(p));
                if piece.wall {
                    frame.walls.push(quad);
                } else {
                    frame.floors.push(quad);
                }
            }
        }
    }

    let mut dot = |point: Vector3, kind: RadarDotKind| {
        if (point.x - eye.x).hypot(point.z - eye.z) > reach {
            return;
        }
        let dy = point.y - (eye.y - EYE_HEIGHT);
        let level = if dy > OTHER_FLOOR_HEIGHT {
            1
        } else if dy < -OTHER_FLOOR_HEIGHT {
            -1
        } else {
            0
        };
        frame.dots.push(RadarDot {
            pos: view.apply([point.x, point.z]),
            kind,
            level,
        });
    };
    collect_dots(radar, &mut dot)?;
    Ok(Some(frame))
}

/// Calls `dot` with the position of everything the radar settings ask for.
///
/// An object whose position cannot be read (a destroyed one still listed by the game) is skipped, so one stale entry does not drop the radar.
fn collect_dots(
    radar: RadarSettings,
    dot: &mut impl FnMut(Vector3, RadarDotKind),
) -> CallResult<()> {
    let mut put = |point: CallResult<Vector3>, kind: RadarDotKind| {
        if let Ok(point) = point {
            dot(point, kind);
        }
    };
    if radar.show_valuables {
        // SAFETY: the static field address was resolved at startup.
        if let Some(director) = (unsafe { read_static(ValuableDirector::instance()) }).non_null() {
            // SAFETY: `director` is live; the list holds ValuableObject components, copied before any managed call.
            for valuable in
                unsafe { mono::list_slice::<ValuableObject>(read(director.valuable_list())) }
                    .to_vec()
            {
                if valuable.0.is_null() {
                    continue;
                }
                put(
                    Component::transform_of(valuable.0).and_then(|t| t.position()),
                    RadarDotKind::Valuable,
                );
            }
        }
    }
    if radar.show_items {
        for item in super::world::level_items()? {
            // SAFETY: `item.grab` is live.
            put(
                Ok(unsafe { read(item.grab.mid_point()) }),
                RadarDotKind::Item,
            );
        }
    }
    if radar.show_enemies {
        // SAFETY: the static field address was resolved at startup.
        if let Some(director) = (unsafe { read_static(EnemyDirector::instance()) }).non_null() {
            // SAFETY: `director` is live; the list holds EnemyParent objects, copied before any managed call.
            for parent in
                unsafe { mono::list_slice::<EnemyParent>(read(director.enemies_spawned())) }
                    .to_vec()
            {
                let Some(parent) = parent.non_null() else {
                    continue;
                };
                // SAFETY: `parent` is live; the enemy field holds null or a live Enemy.
                let (spawned, enemy) = unsafe {
                    (
                        read::<MonoBool>(parent.spawned()) != 0,
                        read(parent.enemy()),
                    )
                };
                let Some(enemy) = enemy.non_null().filter(|_| spawned) else {
                    continue;
                };
                // SAFETY: `enemy` is live; the center field holds null or a live transform.
                let (state, center) =
                    unsafe { (read(enemy.current_state()), read(enemy.center_transform())) };
                if state == EnemyState::despawn() {
                    continue;
                }
                let point = match center.non_null() {
                    Some(center) => center.position(),
                    None => Component::transform_of(enemy.0).and_then(|t| t.position()),
                };
                put(point, RadarDotKind::Enemy);
            }
        }
    }
    if radar.show_players || radar.show_heads {
        // SAFETY: the static field addresses were resolved at startup.
        let (director, local) = unsafe {
            (
                read_static(GameDirector::instance()).non_null(),
                read_static(PlayerAvatar::instance()),
            )
        };
        let players: Vec<PlayerAvatar> = match director {
            // SAFETY: `director` is live; the list holds PlayerAvatar components, copied before any managed call.
            Some(director) => {
                unsafe { mono::list_slice::<PlayerAvatar>(read(director.player_list())) }.to_vec()
            }
            None => Vec::new(),
        };
        for player in players
            .into_iter()
            .filter(|p| !p.0.is_null() && *p != local)
        {
            // SAFETY: `player` is live; the head field holds null or a live component.
            let (dead, disabled, head) = unsafe {
                (
                    read::<MonoBool>(player.dead_set()) != 0,
                    read::<MonoBool>(player.is_disabled()) != 0,
                    read(player.player_death_head()),
                )
            };
            if dead {
                if let Some(head) = head.non_null().filter(|_| radar.show_heads) {
                    put(
                        Component::transform_of(head.0).and_then(|t| t.position()),
                        RadarDotKind::Head,
                    );
                }
            } else if radar.show_players && !disabled {
                put(
                    Component::transform_of(player.0).and_then(|t| t.position()),
                    RadarDotKind::Player,
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_turns_the_view_direction_up() {
        let yaw = 30f32.to_radians();
        let view = View::new([10.0, 20.0], yaw);
        let ahead = view.apply([10.0 + yaw.sin() * 5.0, 20.0 + yaw.cos() * 5.0]);
        assert!(
            ahead[0].abs() < 1e-4 && (ahead[1] - 5.0).abs() < 1e-4,
            "{ahead:?}"
        );
        // To the right of the view direction ends up on the right of the radar.
        let right = view.apply([10.0 + yaw.cos() * 3.0, 20.0 - yaw.sin() * 3.0]);
        assert!(
            (right[0] - 3.0).abs() < 1e-4 && right[1].abs() < 1e-4,
            "{right:?}"
        );
    }

    #[test]
    fn layers_follow_the_game() {
        assert_eq!(layer_of(0.0, 4.0), 0);
        assert_eq!(layer_of(3.85, 4.0), 0);
        assert_eq!(layer_of(3.95, 4.0), 1);
        assert_eq!(layer_of(-0.2, 4.0), -1);
    }

    #[test]
    fn piece_center_and_radius() {
        let p = piece([[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]], 0, false);
        assert_eq!(p.center, [1.0, 1.0]);
        assert!((p.radius - std::f32::consts::SQRT_2).abs() < 1e-5);
    }
}
