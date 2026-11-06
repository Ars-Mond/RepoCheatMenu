//! Packing of valuables onto a rectangular floor zone, such as an extraction platform.
//!
//! The packer is a 2.5D heightmap packer and has no dependency on the game:
//!
//! - an item is a cloud of surface points in its own frame, sampled from its collider shapes by [`sample_shapes`];
//! - for each of the 24 axis-aligned rotations the cloud is rasterized into a [`Profile`]: per grid cell, the lowest and highest point of the item, so curved and hollow items keep their real shape instead of a bounding box;
//! - the zone is a grid of stack heights; an item rests where the gap between the stack and its underside closes first, so a bump of one item can sit in a dip of another;
//! - each candidate is scored by the height of its top (so items lie flat and low), the empty space left under it and a slight preference for the back-left corner, and must be statically stable: the projection of its centroid lies inside the convex hull of the cells it rests on;
//! - items are placed greedily in several orders (by size, footprint, mass and value) on parallel threads, and the result that keeps the most value inside the height limit wins.
//!
//! Items that do not fit are reported in [`PackResult::unplaced`] and are expected to stay where they are.

use std::cmp::Ordering;

/// A point or vector in meters.
pub(crate) type Vec3 = [f32; 3];

/// Grid cell size in meters.
pub(crate) const CELL: f32 = 0.04;
/// Distance between sampled surface points in meters; a quarter of a cell, so a sampled surface covers every cell it crosses with little padding.
pub(crate) const SAMPLE_SPACING: f32 = CELL / 4.0;
/// Horizontal clearance kept around every item, in meters.
const HORIZONTAL_GAP: f32 = 0.01;
/// Vertical clearance kept above every item, in meters.
const VERTICAL_GAP: f32 = 0.01;
/// Height above the resting position at which an item is released, so it never starts inside its support.
pub(crate) const DROP_HEIGHT: f32 = 0.01;
/// A cell whose underside is at most this far above the stack touches it and counts as support.
const CONTACT_TOLERANCE: f32 = 0.015;
/// How far inside the support hull the centroid must be, in cells.
const STABILITY_MARGIN: f32 = 0.25;
/// Weight of the mean empty space under an item in the placement score.
const GAP_WEIGHT: f32 = 0.5;
/// Weight of the distance from the back-left corner in the placement score, per meter.
const CORNER_WEIGHT: f32 = 0.005;
/// Upper bound of surface points sampled from one shape; larger shapes are sampled more sparsely.
const MAX_POINTS_PER_SHAPE: usize = 20_000;

/// A rotation or linear map as a row-major 3×3 matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mat3(pub(crate) [[f32; 3]; 3]);

impl Mat3 {
    pub(crate) const IDENTITY: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    /// Builds a matrix from its three columns.
    pub(crate) fn from_columns(x: Vec3, y: Vec3, z: Vec3) -> Self {
        Self([[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]])
    }

    /// Column `index`.
    pub(crate) fn column(&self, index: usize) -> Vec3 {
        [self.0[0][index], self.0[1][index], self.0[2][index]]
    }

    pub(crate) fn transpose(&self) -> Self {
        Self::from_columns(self.0[0], self.0[1], self.0[2])
    }

    pub(crate) fn mul_vec(&self, v: Vec3) -> Vec3 {
        let m = &self.0;
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    }

    pub(crate) fn mul(&self, other: &Self) -> Self {
        let c = |i| self.mul_vec(other.column(i));
        Self::from_columns(c(0), c(1), c(2))
    }

    fn determinant(&self) -> f32 {
        let m = &self.0;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    /// Rotation matrix of a unit quaternion given as `[x, y, z, w]`, the layout of `UnityEngine.Quaternion`.
    pub(crate) fn from_quaternion([x, y, z, w]: [f32; 4]) -> Self {
        Self([
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - z * w),
                2.0 * (x * z + y * w),
            ],
            [
                2.0 * (x * y + z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - x * w),
            ],
            [
                2.0 * (x * z - y * w),
                2.0 * (y * z + x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ])
    }

    /// Unit quaternion `[x, y, z, w]` of a rotation matrix.
    pub(crate) fn to_quaternion(self) -> [f32; 4] {
        let m = &self.0;
        let trace = m[0][0] + m[1][1] + m[2][2];
        let q = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            [
                (m[2][1] - m[1][2]) / s,
                (m[0][2] - m[2][0]) / s,
                (m[1][0] - m[0][1]) / s,
                0.25 * s,
            ]
        } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
            let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
            [
                0.25 * s,
                (m[0][1] + m[1][0]) / s,
                (m[0][2] + m[2][0]) / s,
                (m[2][1] - m[1][2]) / s,
            ]
        } else if m[1][1] > m[2][2] {
            let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
            [
                (m[0][1] + m[1][0]) / s,
                0.25 * s,
                (m[1][2] + m[2][1]) / s,
                (m[0][2] - m[2][0]) / s,
            ]
        } else {
            let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
            [
                (m[0][2] + m[2][0]) / s,
                (m[1][2] + m[2][1]) / s,
                0.25 * s,
                (m[1][0] - m[0][1]) / s,
            ]
        };
        let norm = q.iter().map(|c| c * c).sum::<f32>().sqrt();
        q.map(|c| c / norm)
    }
}

pub(crate) fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, k: f32) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

pub(crate) fn length(a: Vec3) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// A collider primitive, centered at the origin of its own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Primitive {
    /// A box with these half extents.
    Box {
        half: Vec3,
    },
    Sphere {
        radius: f32,
    },
    /// A capsule along the Y axis; `half_height` is half the length of its straight part, without the caps.
    Capsule {
        radius: f32,
        half_height: f32,
    },
}

/// A primitive placed in an item frame by an affine map, which may rotate and scale it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    pub(crate) primitive: Primitive,
    /// Linear part of the map from primitive space to the item frame.
    pub(crate) linear: Mat3,
    /// Position of the primitive center in the item frame.
    pub(crate) translation: Vec3,
}

/// Samples the surfaces of `shapes` into a point cloud in the item frame, about [`SAMPLE_SPACING`] apart.
///
/// Only the surface is sampled, because the lowest and highest point of every grid column always lie on it.
pub(crate) fn sample_shapes(shapes: &[Shape]) -> Vec<Vec3> {
    let mut points = Vec::new();
    for shape in shapes {
        let start = points.len();
        sample_primitive(shape, &mut points);
        for point in &mut points[start..] {
            *point = add(shape.linear.mul_vec(*point), shape.translation);
        }
    }
    points
}

/// Appends surface points of `shape.primitive` in primitive space, spaced so that they are about [`SAMPLE_SPACING`] apart after `shape.linear`.
fn sample_primitive(shape: &Shape, out: &mut Vec<Vec3>) {
    let stretch = |axis: usize| length(shape.linear.column(axis)).max(1e-6);
    match shape.primitive {
        Primitive::Box { half } => {
            let lengths: [f32; 3] = std::array::from_fn(|a| 2.0 * half[a].abs() * stretch(a));
            let mut spacing = SAMPLE_SPACING;
            let count = |spacing: f32| -> [usize; 3] {
                lengths.map(|l| ((l / spacing).ceil() as usize).max(1) + 1)
            };
            let mut n = count(spacing);
            while n[0] * n[1] * 2 + n[1] * n[2] * 2 + n[0] * n[2] * 2 > MAX_POINTS_PER_SHAPE {
                spacing *= 1.5;
                n = count(spacing);
            }
            let coord = |axis: usize, i: usize| {
                let t = i as f32 / (n[axis] - 1).max(1) as f32;
                half[axis].abs() * (2.0 * t - 1.0)
            };
            for face_axis in 0..3 {
                let (u, v) = ((face_axis + 1) % 3, (face_axis + 2) % 3);
                for side in [-1.0, 1.0] {
                    for i in 0..n[u] {
                        for j in 0..n[v] {
                            let mut p = [0.0; 3];
                            p[face_axis] = side * half[face_axis].abs();
                            p[u] = coord(u, i);
                            p[v] = coord(v, j);
                            out.push(p);
                        }
                    }
                }
            }
        }
        Primitive::Sphere { radius } => {
            let world_radius = radius * (0..3).map(stretch).fold(0.0, f32::max);
            sample_sphere_cap(radius, world_radius, [0.0; 3], None, out);
        }
        Primitive::Capsule {
            radius,
            half_height,
        } => {
            let ring_radius = radius * stretch(0).max(stretch(2));
            let world_half = half_height * stretch(1);
            let mut spacing = SAMPLE_SPACING;
            let ring = |spacing: f32| {
                ((std::f32::consts::TAU * ring_radius / spacing).ceil() as usize).max(8)
            };
            let rings = |spacing: f32| ((2.0 * world_half / spacing).ceil() as usize).max(1) + 1;
            while ring(spacing) * rings(spacing) > MAX_POINTS_PER_SHAPE / 2 {
                spacing *= 1.5;
            }
            let (around, along) = (ring(spacing), rings(spacing));
            for k in 0..along {
                let y = if along > 1 {
                    -half_height + 2.0 * half_height * k as f32 / (along - 1) as f32
                } else {
                    0.0
                };
                for i in 0..around {
                    let angle = std::f32::consts::TAU * i as f32 / around as f32;
                    out.push([radius * angle.cos(), y, radius * angle.sin()]);
                }
            }
            let world_radius = radius * (0..3).map(stretch).fold(0.0, f32::max);
            sample_sphere_cap(
                radius,
                world_radius,
                [0.0, half_height, 0.0],
                Some(1.0),
                out,
            );
            sample_sphere_cap(
                radius,
                world_radius,
                [0.0, -half_height, 0.0],
                Some(-1.0),
                out,
            );
        }
    }
}

/// Appends points of a sphere of `radius` around `center` on a Fibonacci lattice; with `hemisphere`, only the half whose Y has that sign.
///
/// `world_radius` is the radius after scaling, which sets the point count.
fn sample_sphere_cap(
    radius: f32,
    world_radius: f32,
    center: Vec3,
    hemisphere: Option<f32>,
    out: &mut Vec<Vec3>,
) {
    let area = 4.0 * std::f32::consts::PI * world_radius * world_radius;
    let count = ((area / (SAMPLE_SPACING * SAMPLE_SPACING)).ceil() as usize)
        .clamp(32, MAX_POINTS_PER_SHAPE);
    let golden = std::f32::consts::PI * (3.0 - 5.0f32.sqrt());
    for i in 0..count {
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / count as f32;
        if hemisphere.is_some_and(|sign| y * sign < 0.0) {
            continue;
        }
        let r = (1.0 - y * y).max(0.0).sqrt();
        let angle = golden * i as f32;
        out.push(add(
            center,
            scale([r * angle.cos(), y, r * angle.sin()], radius),
        ));
    }
    // The poles anchor the lowest and highest point exactly.
    for pole in [1.0f32, -1.0] {
        if hemisphere.is_none_or(|sign| sign == pole) {
            out.push(add(center, [0.0, pole * radius, 0.0]));
        }
    }
}

/// An item to pack.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Item {
    /// Surface points in the item frame, from [`sample_shapes`].
    pub(crate) points: Vec<Vec3>,
    /// Mass in kilograms; heavier items are tried first in one of the orders, so they end up low.
    pub(crate) mass: f32,
    /// Value; when not everything fits, the result that keeps the most value wins.
    pub(crate) value: f32,
}

/// The floor zone, in its own frame: X across `width`, Z across `depth`, Y up, the origin at the center of the floor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Zone {
    pub(crate) width: f32,
    pub(crate) depth: f32,
    /// Items may not reach above this height.
    pub(crate) height_limit: f32,
}

/// Where one item goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
    /// Index of the item in the packed slice.
    pub(crate) item: usize,
    /// Rotation from the item frame into the zone frame.
    pub(crate) rotation: Mat3,
    /// Zone-frame position of the item frame origin, already raised by [`DROP_HEIGHT`].
    pub(crate) position: Vec3,
    /// Height of the underside of the item above the floor; items are released bottom first.
    pub(crate) rest: f32,
}

/// Result of [`pack`].
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PackResult {
    pub(crate) placements: Vec<Placement>,
    /// Indices of the items that did not fit.
    pub(crate) unplaced: Vec<usize>,
    /// Height of the highest placed item top.
    pub(crate) max_height: f32,
}

/// Packs `items` into `zone`, on top of `obstacles`: zone-frame surface points of items already resting there.
pub(crate) fn pack(items: &[Item], zone: &Zone, obstacles: &[Vec3]) -> PackResult {
    let Some(base) = Grid::new(zone) else {
        return PackResult {
            unplaced: (0..items.len()).collect(),
            ..PackResult::default()
        };
    };
    let mut base = base;
    for &point in obstacles {
        base.stamp_point(point);
    }
    let profiles: Vec<Vec<Profile>> = items.iter().map(|item| profiles(&item.points)).collect();
    let orders = orders(items, &profiles);

    let results: Vec<(PackResult, f32)> = std::thread::scope(|scope| {
        let handles: Vec<_> = orders
            .iter()
            .map(|order| {
                let (base, profiles) = (&base, &profiles);
                scope.spawn(move || pack_in_order(items, profiles, order, base.clone(), zone))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("packing threads do not panic"))
            .collect()
    });

    results
        .into_iter()
        .max_by(|(a, value_a), (b, value_b)| {
            value_a
                .total_cmp(value_b)
                .then(a.placements.len().cmp(&b.placements.len()))
                .then(b.max_height.total_cmp(&a.max_height))
        })
        .map(|(result, _)| result)
        .unwrap_or_default()
}

/// Item orders to try: largest box volume, largest footprint, heaviest and most valuable first.
fn orders(items: &[Item], profiles: &[Vec<Profile>]) -> Vec<Vec<usize>> {
    let volume = |i: usize| {
        profiles[i]
            .iter()
            .map(|p| p.nx as f32 * p.nz as f32 * CELL * CELL * p.height)
            .fold(f32::INFINITY, f32::min)
    };
    let footprint = |i: usize| profiles[i].iter().map(|p| p.cells.len()).max().unwrap_or(0) as f32;
    let keys: [&dyn Fn(usize) -> f32; 4] =
        [&volume, &footprint, &|i| items[i].mass, &|i| items[i].value];
    keys.iter()
        .map(|key| {
            let mut order: Vec<usize> = (0..items.len()).collect();
            order.sort_by(|&a, &b| key(b).total_cmp(&key(a)));
            order
        })
        .collect()
}

/// Places the items greedily in `order`; returns the result and the value of the placed items.
fn pack_in_order(
    items: &[Item],
    profiles: &[Vec<Profile>],
    order: &[usize],
    mut grid: Grid,
    zone: &Zone,
) -> (PackResult, f32) {
    let mut result = PackResult::default();
    let mut value = 0.0;
    for &index in order {
        let candidates = &profiles[index];
        let found = grid
            .best(candidates, zone.height_limit, true)
            .or_else(|| grid.best(candidates, zone.height_limit, false));
        let Some(candidate) = found else {
            result.unplaced.push(index);
            continue;
        };
        let profile = &candidates[candidate.profile];
        grid.place(profile, candidate.ix, candidate.iz, candidate.rest);
        result.max_height = result.max_height.max(candidate.rest + profile.height);
        value += items[index].value;
        result.placements.push(Placement {
            item: index,
            rotation: profile.rotation,
            position: [
                grid.x0 + candidate.ix as f32 * CELL - profile.origin[0],
                candidate.rest - profile.origin[1] + DROP_HEIGHT,
                grid.z0 + candidate.iz as f32 * CELL - profile.origin[2],
            ],
            rest: candidate.rest,
        });
    }
    (result, value)
}

/// One occupied cell of a [`Profile`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct ProfileCell {
    dx: usize,
    dz: usize,
    /// Height of the lowest point of the item in this cell above the lowest point of the whole item.
    bottom: f32,
    /// Height of the highest point of the item in this cell, on the same scale.
    top: f32,
}

/// The shape of an item in one rotation, rasterized onto the grid.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Profile {
    rotation: Mat3,
    nx: usize,
    nz: usize,
    /// Occupied cells, lowest underside first, so the cell that decides the resting height is usually checked early.
    cells: Vec<ProfileCell>,
    /// Height of the item in this rotation.
    height: f32,
    /// Rotated-frame coordinates of the corner of cell `(0, 0)` at the lowest point of the item.
    origin: Vec3,
    /// Horizontal centroid in cell units, weighted by the height of each column.
    centroid: [f32; 2],
}

/// Profiles of a point cloud in every distinct axis-aligned rotation.
fn profiles(points: &[Vec3]) -> Vec<Profile> {
    let mut result: Vec<Profile> = Vec::new();
    for rotation in rotations() {
        let profile = profile(points, rotation);
        if !result.iter().any(|p| p.same_shape(&profile)) {
            result.push(profile);
        }
    }
    result
}

/// The 24 rotations that map the coordinate axes onto coordinate axes.
pub(crate) fn rotations() -> Vec<Mat3> {
    const PERMUTATIONS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut result = Vec::with_capacity(24);
    for perm in PERMUTATIONS {
        for signs in 0..8u8 {
            let mut m = [[0.0f32; 3]; 3];
            for (row, &col) in perm.iter().enumerate() {
                m[row][col] = if signs & (1 << row) == 0 { 1.0 } else { -1.0 };
            }
            let m = Mat3(m);
            if m.determinant() > 0.0 {
                result.push(m);
            }
        }
    }
    result
}

/// Rasterizes `points` rotated by `rotation`. Each point covers a square of [`SAMPLE_SPACING`] plus the horizontal gap, so the sampled surface leaves no holes.
fn profile(points: &[Vec3], rotation: Mat3) -> Profile {
    let rotated: Vec<Vec3> = points.iter().map(|&p| rotation.mul_vec(p)).collect();
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &rotated {
        for axis in 0..3 {
            min[axis] = min[axis].min(p[axis]);
            max[axis] = max[axis].max(p[axis]);
        }
    }
    if rotated.is_empty() {
        min = [0.0; 3];
        max = [0.0; 3];
    }
    let half = SAMPLE_SPACING / 2.0 + HORIZONTAL_GAP / 2.0;
    let origin = [min[0] - half, min[1], min[2] - half];
    let cells_along =
        |axis: usize| (((max[axis] - min[axis] + 2.0 * half) / CELL).ceil() as usize).max(1);
    let (nx, nz) = (cells_along(0), cells_along(2));

    let mut bottom = vec![f32::INFINITY; nx * nz];
    let mut top = vec![f32::NEG_INFINITY; nx * nz];
    let cell_range = |value: f32, n: usize| {
        let lo = ((value - half) / CELL).floor().max(0.0) as usize;
        let hi = ((value + half) / CELL).floor().max(0.0) as usize;
        lo.min(n - 1)..=hi.min(n - 1)
    };
    for p in &rotated {
        let y = p[1] - origin[1];
        for x in cell_range(p[0] - origin[0], nx) {
            for z in cell_range(p[2] - origin[2], nz) {
                let i = x * nz + z;
                bottom[i] = bottom[i].min(y);
                top[i] = top[i].max(y);
            }
        }
    }

    let mut cells = Vec::new();
    let (mut weight, mut cx, mut cz) = (0.0f32, 0.0f32, 0.0f32);
    for dx in 0..nx {
        for dz in 0..nz {
            let i = dx * nz + dz;
            if bottom[i].is_finite() {
                cells.push(ProfileCell {
                    dx,
                    dz,
                    bottom: bottom[i],
                    top: top[i],
                });
                let w = (top[i] - bottom[i]).max(CELL * 0.1);
                weight += w;
                cx += w * (dx as f32 + 0.5);
                cz += w * (dz as f32 + 0.5);
            }
        }
    }
    cells.sort_by(|a, b| a.bottom.total_cmp(&b.bottom));
    let centroid = if weight > 0.0 {
        [cx / weight, cz / weight]
    } else {
        [nx as f32 / 2.0, nz as f32 / 2.0]
    };
    Profile {
        rotation,
        nx,
        nz,
        cells,
        height: (max[1] - min[1]).max(0.0),
        origin,
        centroid,
    }
}

impl Profile {
    /// Whether two profiles occupy the same cells at the same heights, to the millimeter, so trying both is pointless.
    fn same_shape(&self, other: &Self) -> bool {
        let key = |p: &Self| {
            let mut cells: Vec<(usize, usize, i32, i32)> = p
                .cells
                .iter()
                .map(|c| {
                    (
                        c.dx,
                        c.dz,
                        (c.bottom * 1000.0) as i32,
                        (c.top * 1000.0) as i32,
                    )
                })
                .collect();
            cells.sort_unstable();
            cells
        };
        self.nx == other.nx && self.nz == other.nz && key(self) == key(other)
    }
}

/// A placement candidate found by [`Grid::best`].
#[derive(Clone, Copy, Debug)]
struct Candidate {
    profile: usize,
    ix: usize,
    iz: usize,
    rest: f32,
    score: f32,
}

/// Stack heights over the zone floor.
#[derive(Clone, Debug)]
struct Grid {
    nx: usize,
    nz: usize,
    /// Zone-frame X and Z of the corner of cell `(0, 0)`.
    x0: f32,
    z0: f32,
    heights: Vec<f32>,
}

impl Grid {
    /// An empty grid centered in `zone`; `None` if the zone is smaller than one cell.
    fn new(zone: &Zone) -> Option<Self> {
        let nx = (zone.width / CELL).floor();
        let nz = (zone.depth / CELL).floor();
        if !(nx >= 1.0 && nz >= 1.0) {
            return None;
        }
        let (nx, nz) = (nx as usize, nz as usize);
        Some(Self {
            nx,
            nz,
            x0: -(nx as f32) * CELL / 2.0,
            z0: -(nz as f32) * CELL / 2.0,
            heights: vec![0.0; nx * nz],
        })
    }

    fn height(&self, x: usize, z: usize) -> f32 {
        self.heights[x * self.nz + z]
    }

    /// Raises the cells under a zone-frame obstacle point to its height.
    fn stamp_point(&mut self, p: Vec3) {
        let half = SAMPLE_SPACING / 2.0 + HORIZONTAL_GAP / 2.0;
        let range = |value: f32, origin: f32, n: usize| {
            let lo = ((value - half - origin) / CELL).floor();
            let hi = ((value + half - origin) / CELL).floor();
            if hi < 0.0 || lo >= n as f32 {
                return 0..0;
            }
            (lo.max(0.0) as usize)..(hi as usize + 1).min(n)
        };
        let top = p[1] + VERTICAL_GAP;
        for x in range(p[0], self.x0, self.nx) {
            for z in range(p[2], self.z0, self.nz) {
                let i = x * self.nz + z;
                self.heights[i] = self.heights[i].max(top);
            }
        }
    }

    /// Raises the cells under a placed item to its top.
    fn place(&mut self, profile: &Profile, ix: usize, iz: usize, rest: f32) {
        for cell in &profile.cells {
            let i = (ix + cell.dx) * self.nz + iz + cell.dz;
            self.heights[i] = self.heights[i].max(rest + cell.top + VERTICAL_GAP);
        }
    }

    /// The lowest-scoring placement of any of `profiles` that stays under `height_limit`, optionally only stable ones.
    fn best(
        &self,
        profiles: &[Profile],
        height_limit: f32,
        require_stable: bool,
    ) -> Option<Candidate> {
        let mut best: Option<Candidate> = None;
        for (index, profile) in profiles.iter().enumerate() {
            if profile.nx > self.nx || profile.nz > self.nz || profile.height > height_limit {
                continue;
            }
            for ix in 0..=self.nx - profile.nx {
                for iz in 0..=self.nz - profile.nz {
                    let corner = CORNER_WEIGHT * (ix + iz) as f32 * CELL;
                    let bound = best.map_or(f32::INFINITY, |b| b.score) - profile.height - corner;
                    let Some(rest) = self.rest_height(profile, ix, iz, bound) else {
                        continue;
                    };
                    if rest + profile.height > height_limit {
                        continue;
                    }
                    let score = rest
                        + profile.height
                        + corner
                        + GAP_WEIGHT * self.mean_gap(profile, ix, iz, rest);
                    if best.is_some_and(|b| score >= b.score) {
                        continue;
                    }
                    if require_stable && !self.is_stable(profile, ix, iz, rest) {
                        continue;
                    }
                    best = Some(Candidate {
                        profile: index,
                        ix,
                        iz,
                        rest,
                        score,
                    });
                }
            }
        }
        best
    }

    /// Height at which the underside of `profile` first touches the stack at `(ix, iz)`, or `None` once it reaches `bound`.
    fn rest_height(&self, profile: &Profile, ix: usize, iz: usize, bound: f32) -> Option<f32> {
        let mut rest = 0.0f32;
        for cell in &profile.cells {
            rest = rest.max(self.height(ix + cell.dx, iz + cell.dz) - cell.bottom);
            if rest >= bound {
                return None;
            }
        }
        Some(rest)
    }

    /// Mean height of the empty space between the stack and the underside of the item.
    fn mean_gap(&self, profile: &Profile, ix: usize, iz: usize, rest: f32) -> f32 {
        let total: f32 = profile
            .cells
            .iter()
            .map(|c| rest + c.bottom - self.height(ix + c.dx, iz + c.dz))
            .sum();
        total / profile.cells.len().max(1) as f32
    }

    /// Whether the centroid of the item lies inside the convex hull of the cells it rests on.
    fn is_stable(&self, profile: &Profile, ix: usize, iz: usize, rest: f32) -> bool {
        let support: Vec<[f32; 2]> = profile
            .cells
            .iter()
            .filter(|c| rest + c.bottom - self.height(ix + c.dx, iz + c.dz) <= CONTACT_TOLERANCE)
            .flat_map(|c| {
                let (x, z) = (c.dx as f32, c.dz as f32);
                [[x, z], [x + 1.0, z], [x, z + 1.0], [x + 1.0, z + 1.0]]
            })
            .collect();
        inside_hull(&convex_hull(support), profile.centroid, STABILITY_MARGIN)
    }
}

fn cross(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Convex hull in counter-clockwise order (Andrew's monotone chain).
fn convex_hull(mut points: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let mut hull: Vec<[f32; 2]> = Vec::with_capacity(points.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &[f32; 2]>> = if pass == 0 {
            Box::new(points.iter())
        } else {
            Box::new(points.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

/// Whether `p` lies inside the counter-clockwise convex polygon `hull`, at least `margin` from every edge.
fn inside_hull(hull: &[[f32; 2]], p: [f32; 2], margin: f32) -> bool {
    if hull.len() < 3 {
        return false;
    }
    hull.iter()
        .zip(hull.iter().cycle().skip(1))
        .all(|(&a, &b)| {
            let edge = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            cross(a, b, p) >= margin * edge
        })
}

/// Sorts placements so that items lower in the stack come first.
pub(crate) fn bottom_first(placements: &mut [Placement]) {
    placements.sort_by(|a, b| a.rest.partial_cmp(&b.rest).unwrap_or(Ordering::Equal));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cuboid(size: Vec3) -> Item {
        Item {
            points: sample_shapes(&[Shape {
                primitive: Primitive::Box {
                    half: scale(size, 0.5),
                },
                linear: Mat3::IDENTITY,
                translation: [0.0; 3],
            }]),
            mass: size[0] * size[1] * size[2],
            value: 1.0,
        }
    }

    fn zone(width: f32, depth: f32) -> Zone {
        Zone {
            width,
            depth,
            height_limit: 2.0,
        }
    }

    /// World-space axis-aligned bounds of a placed item.
    fn placed_bounds(item: &Item, placement: &Placement) -> (Vec3, Vec3) {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for &p in &item.points {
            let w = add(placement.rotation.mul_vec(p), placement.position);
            for a in 0..3 {
                min[a] = min[a].min(w[a]);
                max[a] = max[a].max(w[a]);
            }
        }
        (min, max)
    }

    fn assert_no_overlap(items: &[Item], result: &PackResult) {
        let bounds: Vec<_> = result
            .placements
            .iter()
            .map(|p| placed_bounds(&items[p.item], p))
            .collect();
        for (i, a) in bounds.iter().enumerate() {
            for b in &bounds[i + 1..] {
                let overlap =
                    (0..3).all(|axis| a.0[axis] < b.1[axis] - 1e-4 && b.0[axis] < a.1[axis] - 1e-4);
                assert!(!overlap, "boxes {a:?} and {b:?} overlap");
            }
        }
    }

    /// Checks that no two placed items share a grid cell at overlapping heights, the packer's own notion of a collision, which unlike bounding boxes lets curved items nest.
    fn assert_no_column_overlap(items: &[Item], zone: &Zone, result: &PackResult) {
        let grid = Grid::new(zone).unwrap();
        let mut columns: std::collections::HashMap<(usize, usize), Vec<(f32, f32)>> =
            std::collections::HashMap::new();
        for placement in &result.placements {
            let profile = profile(&items[placement.item].points, placement.rotation);
            let ix =
                ((placement.position[0] + profile.origin[0] - grid.x0) / CELL).round() as usize;
            let iz =
                ((placement.position[2] + profile.origin[2] - grid.z0) / CELL).round() as usize;
            for cell in &profile.cells {
                let span = (placement.rest + cell.bottom, placement.rest + cell.top);
                let column = columns.entry((ix + cell.dx, iz + cell.dz)).or_default();
                for &(lo, hi) in column.iter() {
                    assert!(
                        span.1 <= lo + 1e-4 || hi <= span.0 + 1e-4,
                        "items overlap in a cell: {span:?} and {:?}",
                        (lo, hi)
                    );
                }
                column.push(span);
            }
        }
    }

    #[test]
    fn rotations_are_the_24_proper_axis_rotations() {
        let all = rotations();
        assert_eq!(all.len(), 24);
        for (i, m) in all.iter().enumerate() {
            assert!((m.determinant() - 1.0).abs() < 1e-6);
            assert!(all[i + 1..].iter().all(|other| other != m));
        }
    }

    #[test]
    fn quaternion_round_trip() {
        for m in rotations() {
            let back = Mat3::from_quaternion(m.to_quaternion());
            for r in 0..3 {
                for c in 0..3 {
                    assert!((back.0[r][c] - m.0[r][c]).abs() < 1e-5, "{m:?} -> {back:?}");
                }
            }
        }
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let yaw = Mat3::from_quaternion([0.0, half, 0.0, half]);
        let x = yaw.mul_vec([1.0, 0.0, 0.0]);
        assert!((x[0]).abs() < 1e-6 && (x[2] + 1.0).abs() < 1e-6, "{x:?}");
    }

    #[test]
    fn box_profile_matches_its_size() {
        let item = cuboid([0.4, 0.1, 0.2]);
        let p = profile(&item.points, Mat3::IDENTITY);
        assert!((p.height - 0.1).abs() < 1e-4);
        assert_eq!(p.nx, 11);
        assert_eq!(p.nz, 6);
        assert_eq!(p.cells.len(), p.nx * p.nz);
        assert!((p.centroid[0] - p.nx as f32 / 2.0).abs() < 0.01);
    }

    #[test]
    fn sphere_profile_is_round() {
        let points = sample_shapes(&[Shape {
            primitive: Primitive::Sphere { radius: 0.2 },
            linear: Mat3::IDENTITY,
            translation: [0.0; 3],
        }]);
        let p = profile(&points, Mat3::IDENTITY);
        let corner = p.cells.iter().find(|c| c.dx == 0 && c.dz == 0);
        let center = p
            .cells
            .iter()
            .find(|c| c.dx == p.nx / 2 && c.dz == p.nz / 2)
            .unwrap();
        assert!(
            corner.is_none_or(|c| c.bottom > 0.1),
            "the corner of a sphere is empty or high"
        );
        assert!(center.bottom < 0.01 && (center.top - 0.4).abs() < 0.01);
    }

    #[test]
    fn capsule_profile_spans_its_length() {
        let points = sample_shapes(&[Shape {
            primitive: Primitive::Capsule {
                radius: 0.05,
                half_height: 0.2,
            },
            linear: Mat3::IDENTITY,
            translation: [0.0; 3],
        }]);
        let p = profile(&points, Mat3::IDENTITY);
        assert!((p.height - 0.5).abs() < 0.005, "{}", p.height);
    }

    #[test]
    fn cubes_fill_the_floor_then_stack() {
        let items: Vec<Item> = (0..17).map(|_| cuboid([0.26, 0.26, 0.26])).collect();
        let result = pack(&items, &zone(1.2, 1.2), &[]);
        assert!(result.unplaced.is_empty());
        let on_floor = result.placements.iter().filter(|p| p.rest < 0.01).count();
        assert_eq!(on_floor, 16);
        let stacked = result.placements.iter().find(|p| p.rest >= 0.01).unwrap();
        assert!((stacked.rest - 0.27).abs() < 0.02, "{}", stacked.rest);
        assert_no_overlap(&items, &result);
    }

    #[test]
    fn standing_plank_is_laid_flat() {
        let items = vec![cuboid([0.1, 0.8, 0.4])];
        let result = pack(&items, &zone(2.0, 2.0), &[]);
        let (min, max) = placed_bounds(&items[0], &result.placements[0]);
        assert!(
            (max[1] - min[1] - 0.1).abs() < 1e-3,
            "height {}",
            max[1] - min[1]
        );
        assert!((min[1] - DROP_HEIGHT).abs() < 1e-3);
    }

    #[test]
    fn items_stay_inside_the_zone() {
        let items: Vec<Item> = (0..30)
            .map(|i| {
                cuboid([
                    0.1 + 0.02 * (i % 7) as f32,
                    0.05 + 0.03 * (i % 4) as f32,
                    0.15 + 0.04 * (i % 5) as f32,
                ])
            })
            .collect();
        let zone = zone(1.0, 0.8);
        let result = pack(&items, &zone, &[]);
        for placement in &result.placements {
            let (min, max) = placed_bounds(&items[placement.item], placement);
            assert!(min[0] >= -0.5 - 1e-4 && max[0] <= 0.5 + 1e-4);
            assert!(min[2] >= -0.4 - 1e-4 && max[2] <= 0.4 + 1e-4);
            assert!(max[1] <= zone.height_limit + DROP_HEIGHT + 1e-4);
        }
        assert_no_overlap(&items, &result);
    }

    #[test]
    fn too_many_items_are_reported_and_value_wins() {
        let mut items: Vec<Item> = (0..6).map(|_| cuboid([0.5, 0.5, 0.5])).collect();
        items[5].value = 100.0;
        let zone = Zone {
            width: 1.05,
            depth: 0.55,
            height_limit: 0.55,
        };
        let result = pack(&items, &zone, &[]);
        assert_eq!(result.placements.len(), 2);
        assert_eq!(result.unplaced.len(), 4);
        assert!(result.placements.iter().any(|p| p.item == 5));
    }

    #[test]
    fn obstacles_are_avoided() {
        let obstacle: Vec<Vec3> = cuboid([0.5, 0.3, 1.0])
            .points
            .iter()
            .map(|p| add(*p, [-0.25, 0.15, 0.0]))
            .collect();
        let items = vec![cuboid([0.4, 0.2, 0.4])];
        let result = pack(&items, &zone(1.0, 1.0), &obstacle);
        let (min, _) = placed_bounds(&items[0], &result.placements[0]);
        assert!(
            min[0] >= 0.0 || min[1] >= 0.3,
            "item at {min:?} intersects the obstacle"
        );
    }

    #[test]
    fn mixed_load_on_a_platform() {
        let shape = |i: usize| -> Shape {
            let f = (i % 9) as f32;
            let primitive = match i % 3 {
                0 => Primitive::Box {
                    half: [0.05 + 0.02 * f, 0.03 + 0.015 * f, 0.08 + 0.01 * f],
                },
                1 => Primitive::Sphere {
                    radius: 0.06 + 0.015 * f,
                },
                _ => Primitive::Capsule {
                    radius: 0.04 + 0.005 * f,
                    half_height: 0.1 + 0.02 * f,
                },
            };
            Shape {
                primitive,
                linear: Mat3::IDENTITY,
                translation: [0.0; 3],
            }
        };
        let items: Vec<Item> = (0..50)
            .map(|i| Item {
                points: sample_shapes(&[shape(i)]),
                mass: 1.0,
                value: 1.0,
            })
            .collect();
        let start = std::time::Instant::now();
        let zone = zone(3.3, 2.9);
        let result = pack(&items, &zone, &[]);
        eprintln!(
            "packed {} of 50 in {:?}, height {:.2}",
            result.placements.len(),
            start.elapsed(),
            result.max_height
        );
        assert!(result.unplaced.is_empty());
        assert_no_column_overlap(&items, &zone, &result);
    }

    #[test]
    fn hull_contains_centroid_only_when_supported() {
        let square = convex_hull(vec![
            [0.0, 0.0],
            [4.0, 0.0],
            [0.0, 4.0],
            [4.0, 4.0],
            [2.0, 2.0],
        ]);
        assert_eq!(square.len(), 4);
        assert!(inside_hull(&square, [2.0, 2.0], STABILITY_MARGIN));
        assert!(!inside_hull(&square, [5.0, 2.0], STABILITY_MARGIN));
        assert!(!inside_hull(&square, [3.9, 2.0], STABILITY_MARGIN));
    }

    #[test]
    fn unsupported_overhang_is_rejected() {
        // A 0.12 m pillar in the corner of a zone that a 0.56 m plate only fits on top of while the height limit keeps it from standing on edge.
        let pillar: Vec<Vec3> = cuboid([0.12, 0.3, 0.12])
            .points
            .iter()
            .map(|p| add(*p, [-0.24, 0.15, -0.24]))
            .collect();
        let mut grid = Grid::new(&zone(0.6, 0.6)).unwrap();
        for &p in &pillar {
            grid.stamp_point(p);
        }
        let plate = profiles(&cuboid([0.56, 0.02, 0.56]).points);
        assert!(grid.best(&plate, 0.4, true).is_none());
        assert!(grid.best(&plate, 0.4, false).is_some());
    }
}
