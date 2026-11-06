//! Packing valuables onto the platform of the active extraction point; host only.
//!
//! A packing job runs over several frames on the main thread:
//!
//! 1. every valuable that nobody holds is measured: the surfaces of its colliders are sampled into a point cloud in the frame of its `PhysGrabObject` (see [`crate::packing`]);
//! 2. the arrangement is computed on a worker thread, so the game does not stall;
//! 3. valuables are teleported bottom layer first, a few per frame, with impact damage disabled and their velocity cleared on arrival and again a frame later;
//! 4. once everything has come to rest (or after a timeout), valuables that rolled off the platform are packed again on top of the ones that stayed, at most [`MAX_RETRIES`] times.
//!
//! `PhysGrabObject.Teleport` moves objects only on the host, so the job does nothing on clients.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::binding::call_thunk;
use super::classes::{
    ExtractionPoint, PhysGrabObject, PhysGrabObjectImpactDetector, RoundDirector, ValuableDirector,
    ValuableObject, read, read_static,
};
use super::state::{ObjectId, PackView};
use super::unity::{
    self, Behaviour, BoxCollider, CallResult, CapsuleCollider, Collider, Component, Mesh,
    MeshCollider, MeshFilter, Quaternion, Rigidbody, SphereCollider, Transform, Vector3,
};
use crate::mono::{self, MonoBool, ObjPtr};
use crate::packing::{self, Item, Mat3, PackResult, Placement, Primitive, Shape, Vec3, Zone};

/// How many valuables are teleported per frame.
const PER_FRAME: usize = 3;
/// How long impact damage stays disabled after a teleport, in seconds; covers the whole job.
const IMPACT_DISABLE_SECONDS: f32 = 12.0;
/// Time after the last teleport before checking whether everything has come to rest.
const SETTLE_DELAY: Duration = Duration::from_millis(600);
/// Valuables slower than this, in meters per second, count as resting.
const REST_SPEED: f32 = 0.08;
/// After this long the valuables are checked even if some are still moving.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(6);
/// How many times valuables that rolled off are packed again.
const MAX_RETRIES: u8 = 2;
/// A valuable whose center is this far outside the zone horizontally has rolled off.
const OUTSIDE_MARGIN: f32 = 0.1;
/// Packing never stacks higher than this above the platform floor, in meters; the extraction tube leaves room for tall stacks and for long valuables stood on end.
const HEIGHT_LIMIT: f32 = 5.0;
/// Clearance kept from the edges of the platform, in meters.
const EDGE_MARGIN: f32 = 0.05;
/// Platform size used when the extraction area mesh is unavailable or implausible: `(width, depth)` in meters.
///
/// The values and the floor offset below were calibrated in game by the r.e.p.o-cheat project (MIT).
const FALLBACK_SIZE: (f32, f32) = (3.3, 2.9);
/// Height of the platform floor above the extraction point origin in the fallback zone.
const FALLBACK_FLOOR: f32 = 0.15;
/// Plausible platform sizes, in meters; an extraction area mesh outside this range is ignored.
const PLAUSIBLE_SIZE: std::ops::RangeInclusive<f32> = 0.8..=8.0;

/// The packing zone placed in the world: the floor center, the zone axes and the zone size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ZoneFrame {
    /// World position of the center of the floor.
    origin: Vec3,
    /// Columns: the zone X (across the width), Y (up) and Z (across the depth) axes in world space.
    axes: Mat3,
    zone: Zone,
}

impl ZoneFrame {
    fn to_world(self, local: Vec3) -> Vec3 {
        packing::add(self.origin, self.axes.mul_vec(local))
    }

    fn to_local(self, world: Vec3) -> Vec3 {
        self.axes
            .transpose()
            .mul_vec(packing::sub(world, self.origin))
    }

    /// World positions of the floor corners, slightly raised so the outline is not hidden by the floor.
    pub(crate) fn corners(self) -> [Vector3; 4] {
        let (x, z) = (self.zone.width / 2.0, self.zone.depth / 2.0);
        [[-x, z], [x, z], [x, -z], [-x, -z]].map(|[cx, cz]| vector(self.to_world([cx, 0.02, cz])))
    }
}

/// A measured valuable.
struct Measured {
    valuable: ObjectId,
    item: Item,
}

enum Phase {
    /// The worker computes where the valuables in `batch` go.
    Computing(JoinHandle<PackResult>),
    /// Placements not yet applied, from `next` on; `holding` are the valuables teleported last frame, whose velocity is cleared once more.
    Placing {
        placements: Vec<Placement>,
        next: usize,
        holding: Vec<usize>,
    },
    /// Waiting for the valuables to come to rest.
    Settling { since: Instant },
}

struct Job {
    frame: ZoneFrame,
    measured: Vec<Measured>,
    /// Indices into `measured` of the valuables being packed in the current pass.
    batch: Vec<usize>,
    /// Indices into `measured` of the valuables that were given a place on the platform.
    packed: HashSet<usize>,
    phase: Phase,
    retries: u8,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static VIEW: Mutex<PackView> = Mutex::new(PackView::Idle);

fn set_view(view: PackView) {
    *VIEW.lock().unwrap_or_else(PoisonError::into_inner) = view;
}

/// Progress of the current or last packing job, for the menu.
pub(crate) fn view() -> PackView {
    *VIEW.lock().unwrap_or_else(PoisonError::into_inner)
}

fn vector(v: Vec3) -> Vector3 {
    Vector3::new(v[0], v[1], v[2])
}

fn array(v: Vector3) -> Vec3 {
    [v.x, v.y, v.z]
}

fn rotation_matrix(q: Quaternion) -> Mat3 {
    Mat3::from_quaternion([q.x, q.y, q.z, q.w])
}

/// Starts packing every free valuable onto the active extraction point, unless a job is already running.
///
/// # Errors
///
/// Returns an error if a managed call fails while finding the zone or measuring the valuables.
pub(crate) fn start() -> CallResult<()> {
    if JOB.lock().unwrap_or_else(PoisonError::into_inner).is_some() {
        return Ok(());
    }
    let Some(frame) = extraction_zone()? else {
        set_view(PackView::NoPoint);
        return Ok(());
    };
    let mut measured = Vec::new();
    for valuable in live_valuables() {
        match measure(valuable) {
            Ok(Some(item)) => measured.push(Measured {
                valuable: valuable.0 as ObjectId,
                item,
            }),
            Ok(None) => {}
            Err(error) => crate::log_warn!("packing: skipped a valuable: {error}"),
        }
    }
    let batch: Vec<usize> = (0..measured.len()).collect();
    let worker = spawn_worker(&measured, &batch, frame.zone, Vec::new());
    *JOB.lock().unwrap_or_else(PoisonError::into_inner) = Some(Job {
        frame,
        measured,
        batch,
        packed: HashSet::new(),
        phase: Phase::Computing(worker),
        retries: 0,
    });
    set_view(PackView::Working);
    Ok(())
}

/// Stops the running job, if any, and resets the menu status; called when no level is being played.
pub(crate) fn cancel() {
    let job = JOB.lock().unwrap_or_else(PoisonError::into_inner).take();
    if job.is_some() || view() != PackView::Idle {
        set_view(PackView::Idle);
    }
}

fn spawn_worker(
    measured: &[Measured],
    batch: &[usize],
    zone: Zone,
    obstacles: Vec<Vec3>,
) -> JoinHandle<PackResult> {
    let items: Vec<Item> = batch.iter().map(|&i| measured[i].item.clone()).collect();
    std::thread::spawn(move || packing::pack(&items, &zone, &obstacles))
}

/// Advances the running job by one frame.
///
/// # Errors
///
/// Returns an error if a managed call fails; the job keeps running and retries next frame.
pub(crate) fn tick() -> CallResult<()> {
    let mut guard = JOB.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(job) = guard.as_mut() else {
        return Ok(());
    };
    // The lock only guards the job state; the managed calls below never re-enter this module.
    let live: HashSet<ObjectId> = live_valuables().iter().map(|v| v.0 as ObjectId).collect();
    match &mut job.phase {
        Phase::Computing(worker) => {
            if !worker.is_finished() {
                return Ok(());
            }
            let Phase::Computing(worker) = std::mem::replace(
                &mut job.phase,
                Phase::Settling {
                    since: Instant::now(),
                },
            ) else {
                unreachable!("the phase was matched as computing above");
            };
            let mut result = worker.join().unwrap_or_default();
            // Placement indices refer to the batch; map them back to `measured`.
            for placement in &mut result.placements {
                placement.item = job.batch[placement.item];
            }
            packing::bottom_first(&mut result.placements);
            crate::log_info!(
                "packing: {} of {} valuables placed, stack height {:.2} m",
                result.placements.len(),
                job.batch.len(),
                result.max_height
            );
            job.phase = Phase::Placing {
                placements: result.placements,
                next: 0,
                holding: Vec::new(),
            };
        }
        Phase::Placing {
            placements,
            next,
            holding,
        } => {
            for index in holding.drain(..) {
                if let Some(grab) = grab_of(&job.measured[index], &live) {
                    // SAFETY: `grab` belongs to a valuable in the live list.
                    unity::Rigidbody::stop(unsafe { read(grab.rb()) })?;
                }
            }
            let end = (*next + PER_FRAME).min(placements.len());
            for placement in &placements[*next..end] {
                let measured = &job.measured[placement.item];
                if let Some(grab) = grab_of(measured, &live) {
                    teleport(grab, &job.frame, placement)?;
                    holding.push(placement.item);
                    job.packed.insert(placement.item);
                }
            }
            *next = end;
            if *next >= placements.len() && holding.is_empty() {
                job.phase = Phase::Settling {
                    since: Instant::now(),
                };
            }
        }
        Phase::Settling { since } => {
            let elapsed = since.elapsed();
            if elapsed < SETTLE_DELAY {
                return Ok(());
            }
            if elapsed < SETTLE_TIMEOUT && !resting(job, &live)? {
                return Ok(());
            }
            let outside = rolled_off(job, &live)?;
            if outside.is_empty() || job.retries >= MAX_RETRIES {
                let placed = job.packed.len() - outside.len();
                crate::log_info!(
                    "packing: done, {placed} of {} valuables on the platform",
                    job.measured.len()
                );
                set_view(PackView::Done {
                    placed,
                    total: job.measured.len(),
                });
                *guard = None;
                return Ok(());
            }
            crate::log_info!(
                "packing: {} valuables rolled off, packing them again",
                outside.len()
            );
            for index in &outside {
                job.packed.remove(index);
            }
            let obstacles = resting_points(job, &live, &outside)?;
            job.retries += 1;
            job.batch = outside;
            job.phase = Phase::Computing(spawn_worker(
                &job.measured,
                &job.batch,
                job.frame.zone,
                obstacles,
            ));
        }
    }
    Ok(())
}

/// The valuables of the level.
fn live_valuables() -> Vec<ValuableObject> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(ValuableDirector::instance()) }).non_null() else {
        return Vec::new();
    };
    // SAFETY: `director` is live; the list holds ValuableObject components, copied before any managed code runs.
    unsafe { mono::list_slice::<ValuableObject>(read(director.valuable_list())) }
        .iter()
        .copied()
        .filter(|v| !v.0.is_null())
        .collect()
}

/// The grab object of a measured valuable, if the valuable still exists.
fn grab_of(measured: &Measured, live: &HashSet<ObjectId>) -> Option<PhysGrabObject> {
    if !live.contains(&measured.valuable) {
        return None;
    }
    let valuable = ValuableObject(measured.valuable as ObjPtr);
    // SAFETY: the valuable is in the live list.
    unsafe { read(valuable.phys_grab_object()) }.non_null()
}

/// Moves a valuable to its placement with impact damage disabled and its velocity cleared.
fn teleport(grab: PhysGrabObject, frame: &ZoneFrame, placement: &Placement) -> CallResult<()> {
    // SAFETY: `grab` is live; the detector field holds null or a live component.
    if let Some(detector) = unsafe { read(grab.impact_detector()) }.non_null() {
        // SAFETY: main thread; `ImpactDisable` is `void (PhysGrabObjectImpactDetector, float)`.
        unsafe {
            call_thunk!(
                PhysGrabObjectImpactDetector::impact_disable(),
                "PhysGrabObjectImpactDetector.ImpactDisable",
                fn(PhysGrabObjectImpactDetector, f32) -> (),
                (detector, IMPACT_DISABLE_SECONDS)
            )
        }?;
    }
    let rotation = frame.axes.mul(&placement.rotation).to_quaternion();
    let position = unity::boxed_vector3(vector(frame.to_world(placement.position)));
    let rotation = unity::boxed_quaternion(Quaternion {
        x: rotation[0],
        y: rotation[1],
        z: rotation[2],
        w: rotation[3],
    });
    // SAFETY: main thread; `Teleport` is `void (PhysGrabObject, Vector3, Quaternion)` and takes its value arguments boxed in the thunk.
    unsafe {
        call_thunk!(
            PhysGrabObject::teleport(),
            "PhysGrabObject.Teleport",
            fn(PhysGrabObject, *const mono::Boxed<Vector3>, *const mono::Boxed<Quaternion>) -> (),
            (grab, position.as_ptr(), rotation.as_ptr())
        )
    }?;
    // SAFETY: `grab` is live.
    Rigidbody::stop(unsafe { read(grab.rb()) })
}

/// Whether every packed valuable moves slower than [`REST_SPEED`].
fn resting(job: &Job, live: &HashSet<ObjectId>) -> CallResult<bool> {
    for &index in &job.packed {
        let Some(grab) = grab_of(&job.measured[index], live) else {
            continue;
        };
        // SAFETY: `grab` is live.
        let velocity = Rigidbody::velocity(unsafe { read(grab.rb()) })?;
        if Vector3::ZERO.distance(velocity) > REST_SPEED {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Indices of packed valuables whose center left the zone.
fn rolled_off(job: &Job, live: &HashSet<ObjectId>) -> CallResult<Vec<usize>> {
    let (half_width, half_depth) = (job.frame.zone.width / 2.0, job.frame.zone.depth / 2.0);
    let mut outside = Vec::new();
    for &index in &job.packed {
        let Some(grab) = grab_of(&job.measured[index], live) else {
            continue;
        };
        // SAFETY: `grab` is live.
        let center = job.frame.to_local(array(unsafe { read(grab.mid_point()) }));
        if center[0].abs() > half_width + OUTSIDE_MARGIN
            || center[2].abs() > half_depth + OUTSIDE_MARGIN
            || center[1] < -0.3
        {
            outside.push(index);
        }
    }
    outside.sort_unstable();
    Ok(outside)
}

/// Zone-frame surface points of the packed valuables that stayed on the platform, in their current poses.
fn resting_points(job: &Job, live: &HashSet<ObjectId>, outside: &[usize]) -> CallResult<Vec<Vec3>> {
    let mut points = Vec::new();
    for &index in &job.packed {
        if outside.contains(&index) {
            continue;
        }
        let measured = &job.measured[index];
        let Some(grab) = grab_of(measured, live) else {
            continue;
        };
        let transform = Component::transform_of(grab.0)?;
        let (position, rotation) = (
            array(transform.position()?),
            rotation_matrix(transform.rotation()?),
        );
        points.extend(measured.item.points.iter().map(|&p| {
            job.frame
                .to_local(packing::add(rotation.mul_vec(p), position))
        }));
    }
    Ok(points)
}

/// Samples the colliders of a valuable that nobody holds; `None` for held or disabled valuables.
fn measure(valuable: ValuableObject) -> CallResult<Option<Item>> {
    if !Behaviour::is_enabled(valuable.0)? {
        return Ok(None);
    }
    // SAFETY: `valuable` is live; the grab object field holds null or a live object.
    let Some(grab) = (unsafe { read(valuable.phys_grab_object()) }).non_null() else {
        return Ok(None);
    };
    // SAFETY: `grab` is live.
    let (grabbed, body, mass, value) = unsafe {
        (
            read::<MonoBool>(grab.grabbed()) != 0,
            read(grab.rb()),
            read(grab.mass_original()),
            read(valuable.dollar_value_current()),
        )
    };
    if grabbed {
        return Ok(None);
    }
    let root = Component::transform_of(grab.0)?;
    let root_position = array(root.position()?);
    let to_item = rotation_matrix(root.rotation()?).transpose();

    let colliders = Component::components_in_children_of(grab.0, Collider::type_object(), false)?;
    // SAFETY: `GetComponentsInChildren` returned null or a live `Collider[]`, copied before any managed code runs.
    let colliders: Vec<ObjPtr> = unsafe { mono::array_slice::<ObjPtr>(colliders) }.to_vec();
    let mut shapes = Vec::new();
    for collider in colliders {
        if collider.is_null()
            || Collider::is_trigger(collider)?
            || !Collider::is_enabled(collider)?
            || Collider::attached_rigidbody(collider)? != body
        {
            continue;
        }
        if let Some(shape) = collider_shape(collider, root_position, &to_item)? {
            shapes.push(shape);
        }
    }
    if shapes.is_empty() {
        // The game's own measurement: the collider bounds with the object unrotated, around its mid point.
        // SAFETY: `grab` is live.
        let (size, mid) = unsafe { (read(grab.bounding_box()), read(grab.mid_point())) };
        shapes.push(Shape {
            primitive: Primitive::Box {
                half: [size.x / 2.0, size.y / 2.0, size.z / 2.0],
            },
            linear: Mat3::IDENTITY,
            translation: to_item.mul_vec(packing::sub(array(mid), root_position)),
        });
    }
    let mut points = packing::sample_shapes(&shapes);
    // A degenerate transform yields NaN or infinite points, which must never reach a teleport.
    points.retain(|p| p.iter().all(|c| c.is_finite()));
    Ok((!points.is_empty()).then_some(Item {
        points,
        mass,
        value,
    }))
}

/// The shape of one collider in the frame of its object: rotated into the object axes, with metric units and the object position as origin.
fn collider_shape(
    collider: ObjPtr,
    root_position: Vec3,
    to_item: &Mat3,
) -> CallResult<Option<Shape>> {
    // SAFETY: `collider` is a live component.
    let Some(class) = (unsafe { mono::object_class(collider, c"Collider") }) else {
        return Ok(None);
    };
    let class = class.raw();
    let (primitive, center, axes) = if class == BoxCollider::class() {
        let (center, size) = BoxCollider::shape(collider)?;
        let half = [size.x / 2.0, size.y / 2.0, size.z / 2.0];
        (Primitive::Box { half }, center, Mat3::IDENTITY)
    } else if class == SphereCollider::class() {
        let (center, radius) = SphereCollider::shape(collider)?;
        (Primitive::Sphere { radius }, center, Mat3::IDENTITY)
    } else if class == CapsuleCollider::class() {
        let (center, radius, height, direction) = CapsuleCollider::shape(collider)?;
        let half_height = (height / 2.0 - radius).max(0.0);
        // Maps the capsule axis (primitive Y) onto the collider axis it runs along.
        let axes = match direction {
            0 => Mat3::from_columns([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            2 => Mat3::from_columns([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            _ => Mat3::IDENTITY,
        };
        (
            Primitive::Capsule {
                radius,
                half_height,
            },
            center,
            axes,
        )
    } else if class == MeshCollider::class() {
        let mesh = MeshCollider::mesh(collider)?;
        if mesh.is_null() {
            return Ok(None);
        }
        let bounds = Mesh::bounds_of(mesh)?;
        let e = bounds.extents;
        (
            Primitive::Box {
                half: [e.x, e.y, e.z],
            },
            bounds.center,
            Mat3::IDENTITY,
        )
    } else {
        return Ok(None);
    };

    let transform = Component::transform_of(collider)?;
    let world_center = array(transform.point_to_world(center)?);
    let axis = |offset: Vector3| -> CallResult<Vec3> {
        Ok(packing::sub(
            array(transform.point_to_world(center + offset)?),
            world_center,
        ))
    };
    // World images of the collider's local unit axes, which carry its rotation and scale.
    let world_linear = Mat3::from_columns(
        axis(Vector3::new(1.0, 0.0, 0.0))?,
        axis(Vector3::new(0.0, 1.0, 0.0))?,
        axis(Vector3::new(0.0, 0.0, 1.0))?,
    );
    Ok(Some(Shape {
        primitive,
        linear: to_item.mul(&world_linear).mul(&axes),
        translation: to_item.mul_vec(packing::sub(world_center, root_position)),
    }))
}

/// The packing zone of the active extraction point, or `None` without one.
///
/// The zone is the extraction area: the hazard marking under the extraction tube, read from its mesh bounds whether or not it is currently shown.
/// When the mesh is missing or has an implausible size, a fixed zone around the extraction point is used instead.
///
/// # Errors
///
/// Returns an error if a managed call fails.
pub(crate) fn extraction_zone() -> CallResult<Option<ZoneFrame>> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(RoundDirector::instance()) }).non_null() else {
        return Ok(None);
    };
    // SAFETY: `director` is live.
    let Some(point) = (unsafe { read(director.extraction_point_current()) }).non_null() else {
        return Ok(None);
    };
    let frame = match area_zone(point)? {
        Some(frame) => frame,
        None => fallback_zone(point)?,
    };
    Ok(Some(shrink(frame)))
}

/// The zone from the extraction area mesh, if it exists and has a plausible size.
fn area_zone(point: ExtractionPoint) -> CallResult<Option<ZoneFrame>> {
    // SAFETY: `point` is live; the field holds null or a live GameObject.
    let Some(area) = (unsafe { read(point.extraction_area()) }).non_null() else {
        return Ok(None);
    };
    let filter = area.component(MeshFilter::type_object())?;
    if filter.is_null() {
        return Ok(None);
    }
    let mesh = MeshFilter::mesh(filter)?;
    if mesh.is_null() {
        return Ok(None);
    }
    let bounds = Mesh::bounds_of(mesh)?;
    let transform = area.transform()?;
    let center = array(transform.point_to_world(bounds.center)?);
    let e = bounds.extents;
    let mut half_axes = Vec::with_capacity(3);
    for offset in [
        Vector3::new(e.x, 0.0, 0.0),
        Vector3::new(0.0, e.y, 0.0),
        Vector3::new(0.0, 0.0, e.z),
    ] {
        half_axes.push(packing::sub(
            array(transform.point_to_world(bounds.center + offset)?),
            center,
        ));
    }
    Ok(zone_from_half_axes(center, &half_axes))
}

/// Builds a horizontal zone from the world half axes of a box: the two most horizontal axes span the floor, which lies at the bottom of the box.
fn zone_from_half_axes(center: Vec3, half_axes: &[Vec3]) -> Option<ZoneFrame> {
    let horizontal = |v: &Vec3| (v[0] * v[0] + v[2] * v[2]).sqrt();
    let mut sorted: Vec<&Vec3> = half_axes.iter().collect();
    sorted.sort_by(|a, b| horizontal(b).total_cmp(&horizontal(a)));
    let (first, second) = (sorted.first()?, sorted.get(1)?);
    let (width, depth) = (2.0 * horizontal(first), 2.0 * horizontal(second));
    if !PLAUSIBLE_SIZE.contains(&width) || !PLAUSIBLE_SIZE.contains(&depth) {
        return None;
    }
    let right = [
        first[0] / horizontal(first),
        0.0,
        first[2] / horizontal(first),
    ];
    let thickness: f32 = half_axes.iter().map(|v| v[1].abs()).sum();
    Some(ZoneFrame {
        origin: [center[0], center[1] - thickness, center[2]],
        axes: axes_from_right(right),
        zone: Zone {
            width,
            depth,
            height_limit: HEIGHT_LIMIT,
        },
    })
}

/// Zone axes with a horizontal unit `right` as X, world up as Y and their cross product as Z.
fn axes_from_right(right: Vec3) -> Mat3 {
    // right × up for up = (0, 1, 0).
    let forward = [-right[2], 0.0, right[0]];
    Mat3::from_columns(right, [0.0, 1.0, 0.0], forward)
}

/// A fixed zone in front of the extraction point origin, aligned with its forward direction.
fn fallback_zone(point: ExtractionPoint) -> CallResult<ZoneFrame> {
    let transform: Transform = Component::transform_of(point.0)?;
    let origin = array(transform.position()?);
    let forward = transform.forward()?;
    let length = (forward.x * forward.x + forward.z * forward.z).sqrt();
    let forward = if length > 1e-3 {
        [forward.x / length, 0.0, forward.z / length]
    } else {
        [0.0, 0.0, 1.0]
    };
    // Chosen so that `axes_from_right` turns it back into `forward` as the zone Z axis.
    let right = [forward[2], 0.0, -forward[0]];
    Ok(ZoneFrame {
        origin: [origin[0], origin[1] + FALLBACK_FLOOR, origin[2]],
        axes: axes_from_right(right),
        zone: Zone {
            width: FALLBACK_SIZE.0,
            depth: FALLBACK_SIZE.1,
            height_limit: HEIGHT_LIMIT,
        },
    })
}

/// Keeps [`EDGE_MARGIN`] clear along every edge.
fn shrink(mut frame: ZoneFrame) -> ZoneFrame {
    frame.zone.width = (frame.zone.width - 2.0 * EDGE_MARGIN).max(0.0);
    frame.zone.depth = (frame.zone.depth - 2.0 * EDGE_MARGIN).max(0.0);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_axes_are_a_rotation() {
        for right in [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.6, 0.0, 0.8]] {
            let axes = axes_from_right(right);
            let q = axes.to_quaternion();
            let back = Mat3::from_quaternion(q);
            for r in 0..3 {
                for c in 0..3 {
                    assert!((back.0[r][c] - axes.0[r][c]).abs() < 1e-5);
                }
            }
        }
        assert_eq!(axes_from_right([1.0, 0.0, 0.0]), Mat3::IDENTITY);
    }

    #[test]
    fn flat_quad_gives_a_floor_zone() {
        // A quad of 3 × 2 m lying flat, its local axes rotated: local X is world Z, local Z (thin) is world Y.
        let frame = zone_from_half_axes(
            [10.0, 1.0, 5.0],
            &[[0.0, 0.0, 1.5], [1.0, 0.0, 0.0], [0.0, 0.001, 0.0]],
        )
        .unwrap();
        assert!((frame.zone.width - 3.0).abs() < 1e-5 && (frame.zone.depth - 2.0).abs() < 1e-5);
        assert!((frame.origin[1] - 0.999).abs() < 1e-5);
        let corner = frame.to_world([1.5, 0.0, 1.0]);
        let back = frame.to_local(corner);
        assert!((back[0] - 1.5).abs() < 1e-5 && (back[2] - 1.0).abs() < 1e-5);
        assert!((corner[2] - 6.5).abs() < 1e-5, "{corner:?}");
    }

    #[test]
    fn implausible_area_is_rejected() {
        assert!(
            zone_from_half_axes(
                [0.0; 3],
                &[[20.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.1, 0.0]]
            )
            .is_none()
        );
    }
}
