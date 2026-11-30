//! Draws ESP markers on the ImGui background draw list.
//!
//! Labels use a dedicated large font (the second font in the atlas, [`FONT_SIZE`] pixels) drawn at the size configured per group, so they stay sharp when scaled down.

use std::ffi::c_char;
use std::sync::atomic::{AtomicBool, Ordering};

use hudhook::imgui::{DrawListMut, ImColor32, TextureId, Ui, sys};

use crate::game::state::{
    COSMETIC_RARITIES, COSMETIC_RARITY_COLORS, EspFrame, EspMarker, MarkerParts, RadarDotKind,
    RadarFrame, ScreenRect,
};
use crate::settings::{EspColors, EspTextSizes, RadarCorner};

/// Rasterized size of the ESP font; labels are drawn at this size or smaller.
pub(super) const FONT_SIZE: f32 = 32.0;
/// Index of the ESP font in the font atlas.
const FONT_INDEX: usize = 1;

const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
/// Color of dead players and completed extraction points.
const GREY: [f32; 4] = [0.33, 0.33, 0.33, 1.0];
/// Horizontal distance from the right edge of a marker box to its health or durability bar.
const BAR_GAP: f32 = 6.0;
/// Cosmetic box labels by rarity; their colors are [`COSMETIC_RARITY_COLORS`].
const RARITY_NAMES: [&str; COSMETIC_RARITIES] = ["Common", "Uncommon", "Rare", "Ultra rare"];

/// Color of an active extraction point that "freeze extraction" keeps from completing.
const FROZEN_EXTRACTION: [f32; 4] = [1.0, 0.85, 0.0, 1.0];
/// On-screen size of the extraction point icon in pixels.
const EXTRACTION_ICON_SIZE: f32 = 20.0;

/// Side of the square icon masks in pixels.
pub(super) const ICON_MASK_SIZE: u32 = 64;
/// Extraction point icon: the alpha channel of `resources/icons/extraction.svg` rasterized to [`ICON_MASK_SIZE`]² bytes, row by row from the top.
///
/// The icon is white, so it is tinted with the marker color when drawn. After editing the SVG, re-rasterize it at the same size and keep only the alpha channel.
pub(super) const EXTRACTION_ICON_MASK: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/resources/icons/extraction.alpha"
));

/// Side of the truck icon on screen in pixels.
const TRUCK_ICON_SIZE: f32 = 22.0;
/// Truck icon: the mask of `resources/icons/truck.svg` rasterized like [`EXTRACTION_ICON_MASK`].
pub(super) const TRUCK_ICON_MASK: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/resources/icons/truck.alpha"
));

/// Textures of the ESP icons, `None` where loading failed so the marker falls back to plain shapes.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Icons {
    pub(super) extraction: Option<TextureId>,
    pub(super) truck: Option<TextureId>,
}

/// Expands an alpha mask into white RGBA pixels, the format textures are loaded in.
pub(super) fn white_rgba(mask: &[u8]) -> Vec<u8> {
    mask.iter()
        .flat_map(|&alpha| [u8::MAX, u8::MAX, u8::MAX, alpha])
        .collect()
}

/// Horizontal placement of a label relative to its anchor.
#[derive(Clone, Copy)]
enum Align {
    Center,
    /// The label ends at the anchor.
    Right,
}

/// Vertical placement of a label relative to its anchor.
#[derive(Clone, Copy)]
enum VAlign {
    /// The label ends at the anchor (drawn above it).
    Above,
    /// The label starts at the anchor (drawn below it).
    Below,
}

/// Draws all markers of `frame`, scaled from game screen pixels to the ImGui display.
pub(super) fn draw(
    ui: &Ui,
    frame: &EspFrame,
    colors: &EspColors,
    sizes: &EspTextSizes,
    icons: &Icons,
) {
    let empty = frame.markers.is_empty() && frame.fov_circle.is_none() && frame.radar.is_none();
    if empty || frame.screen[0] <= 0.0 || frame.screen[1] <= 0.0 {
        return;
    }
    let display = ui.io().display_size;
    let scale = [display[0] / frame.screen[0], display[1] / frame.screen[1]];
    log_first_frame(frame, display);

    let painter = Painter {
        list: ui.get_background_draw_list(),
        text: TextPainter::new(ui),
        scale,
        icons,
    };
    for marker in &frame.markers {
        painter.marker(marker, colors, sizes);
    }
    if let Some(radius) = frame.fov_circle {
        let center = painter.point([frame.screen[0] / 2.0, frame.screen[1] / 2.0]);
        // The circle is scaled vertically, which matches the camera field of view.
        let radius = radius * scale[1];
        painter
            .list
            .add_circle(center, radius, BLACK)
            .num_segments(64)
            .thickness(3.0)
            .build();
        painter
            .list
            .add_circle(center, radius, WHITE)
            .num_segments(64)
            .thickness(1.0)
            .build();
    }
    if let Some(radar) = &frame.radar {
        draw_radar(&painter.list, radar, colors, display);
    }
}

/// Distance of the radar from the screen edges, in pixels.
const RADAR_MARGIN: f32 = 16.0;
const RADAR_BACKGROUND: [f32; 4] = [0.0, 0.0, 0.0, 0.6];
const RADAR_FLOOR: [f32; 4] = [0.45, 0.47, 0.55, 0.55];
const RADAR_WALL: [f32; 4] = [0.85, 0.87, 0.95, 0.9];
/// Radius of a radar dot in pixels.
const RADAR_DOT: f32 = 4.0;

/// Top-left corner of a radar of side `size` in `corner` of a `display`.
fn radar_origin(corner: RadarCorner, size: f32, display: [f32; 2]) -> [f32; 2] {
    let right = display[0] - size - RADAR_MARGIN;
    let bottom = display[1] - size - RADAR_MARGIN;
    match corner {
        RadarCorner::TopLeft => [RADAR_MARGIN, RADAR_MARGIN],
        RadarCorner::TopRight => [right, RADAR_MARGIN],
        RadarCorner::BottomLeft => [RADAR_MARGIN, bottom],
        RadarCorner::BottomRight => [right, bottom],
    }
}

/// Draws the radar in its corner: the floor plan, the dots, and an arrow for the view at the center.
///
/// Radar coordinates are meters from the center with y up the radar; dots on another floor are drawn hollow.
fn draw_radar(list: &DrawListMut<'_>, radar: &RadarFrame, colors: &EspColors, display: [f32; 2]) {
    let size = radar.size.min(display[0]).min(display[1]);
    let min = radar_origin(radar.corner, size, display);
    let max = [min[0] + size, min[1] + size];
    let center = [min[0] + size / 2.0, min[1] + size / 2.0];
    let scale = size / 2.0 / radar.range.max(1.0);
    let to_screen = |p: [f32; 2]| [center[0] + p[0] * scale, center[1] - p[1] * scale];

    list.add_rect(min, max, RADAR_BACKGROUND)
        .filled(true)
        .build();
    list.with_clip_rect_intersect(min, max, || {
        for (quads, color) in [(&radar.floors, RADAR_FLOOR), (&radar.walls, RADAR_WALL)] {
            for quad in quads {
                let points: Vec<[f32; 2]> = quad.iter().map(|&p| to_screen(p)).collect();
                list.add_polyline(points, color).filled(true).build();
            }
        }
        for dot in &radar.dots {
            let color = match dot.kind {
                RadarDotKind::Enemy => colors.enemies,
                RadarDotKind::Player => colors.players,
                RadarDotKind::Valuable => colors.valuables,
                RadarDotKind::Item => colors.items,
                RadarDotKind::Head => colors.heads,
            };
            let at = to_screen(dot.pos);
            list.add_circle(at, RADAR_DOT + 1.0, BLACK)
                .filled(true)
                .build();
            if dot.level == 0 {
                list.add_circle(at, RADAR_DOT, color).filled(true).build();
            } else {
                list.add_circle(at, RADAR_DOT - 0.5, color)
                    .thickness(1.5)
                    .build();
            }
        }
    });

    // The view arrow: a triangle pointing along the heading.
    let (sin, cos) = radar.heading.sin_cos();
    let along = |forward: f32, side: f32| {
        [
            center[0] + sin * forward + cos * side,
            center[1] - cos * forward + sin * side,
        ]
    };
    let (tip, left, right) = (along(9.0, 0.0), along(-6.0, -6.0), along(-6.0, 6.0));
    list.add_triangle(tip, left, right, BLACK)
        .thickness(3.0)
        .build();
    list.add_triangle(tip, left, right, WHITE)
        .filled(true)
        .build();
    list.add_rect(min, max, BLACK).thickness(3.0).build();
    list.add_rect(min, max, WHITE).thickness(1.0).build();
}

/// Draws text of any size with the ESP font through the raw ImGui API, which the safe wrapper does not expose.
struct TextPainter {
    list: *mut sys::ImDrawList,
    font: *mut sys::ImFont,
}

impl TextPainter {
    fn new(ui: &Ui) -> Self {
        let font = match ui.fonts().fonts().get(FONT_INDEX) {
            Some(&id) => {
                let _font = ui.push_font(id);
                // SAFETY: called inside a frame; the pushed font is current until `_font` is dropped, and atlas fonts live as long as the context.
                unsafe { sys::igGetFont() }
            }
            // SAFETY: called inside a frame; the default font lives as long as the context.
            None => unsafe { sys::igGetFont() },
        };
        Self {
            // SAFETY: called inside a frame; the background list is valid until the frame ends.
            list: unsafe { sys::igGetBackgroundDrawList() },
            font,
        }
    }

    /// Returns the size of `text` drawn at `size` pixels.
    fn measure(&self, text: &str, size: f32) -> [f32; 2] {
        let mut out = sys::ImVec2 { x: 0.0, y: 0.0 };
        let range = text.as_bytes().as_ptr_range();
        // SAFETY: the font belongs to the current context and the text range is valid UTF-8 for the duration of the call.
        unsafe {
            sys::ImFont_CalcTextSizeA(
                &mut out,
                self.font,
                size,
                f32::MAX,
                0.0,
                range.start.cast::<c_char>(),
                range.end.cast::<c_char>(),
                std::ptr::null_mut(),
            );
        }
        [out.x, out.y]
    }

    fn draw(&self, pos: [f32; 2], color: [f32; 4], size: f32, text: &str) {
        let range = text.as_bytes().as_ptr_range();
        // SAFETY: the draw list and font are valid during the frame; ImGui copies the text into its vertex buffers.
        unsafe {
            sys::ImDrawList_AddText_FontPtr(
                self.list,
                self.font,
                size,
                sys::ImVec2 {
                    x: pos[0],
                    y: pos[1],
                },
                ImColor32::from(color).to_bits(),
                range.start.cast::<c_char>(),
                range.end.cast::<c_char>(),
                0.0,
                std::ptr::null(),
            );
        }
    }
}

struct Painter<'ui> {
    list: DrawListMut<'ui>,
    text: TextPainter,
    scale: [f32; 2],
    icons: &'ui Icons,
}

impl Painter<'_> {
    fn point(&self, p: [f32; 2]) -> [f32; 2] {
        [p[0] * self.scale[0], p[1] * self.scale[1]]
    }

    fn rect(&self, r: ScreenRect) -> ([f32; 2], [f32; 2]) {
        (self.point(r.min), self.point(r.max))
    }

    fn marker(&self, marker: &EspMarker, colors: &EspColors, sizes: &EspTextSizes) {
        match marker {
            EspMarker::Enemy {
                rect,
                parts,
                name,
                health,
                max_health,
            } => self.entity(
                *rect,
                *parts,
                name,
                colors.enemies,
                sizes.enemies,
                Some((*health, *max_health)),
            ),
            EspMarker::Player {
                rect,
                parts,
                name,
                health,
                max_health,
                dead,
            } => {
                let color = if *dead { colors.heads } else { colors.players };
                let health = (!dead).then_some((*health, *max_health));
                self.entity(*rect, *parts, name, color, sizes.players, health);
            }
            EspMarker::Valuable {
                pos,
                rect,
                parts,
                name,
                value,
                original_value,
            } => self.valuable(
                *pos,
                *rect,
                *parts,
                name,
                (*value, *original_value),
                colors.valuables,
                sizes.valuables,
            ),
            EspMarker::Extraction {
                pos,
                active,
                frozen,
                completed,
            } => {
                let color = if *frozen {
                    FROZEN_EXTRACTION
                } else if *active {
                    colors.extraction_active
                } else if *completed {
                    GREY
                } else {
                    colors.extraction_inactive
                };
                let center = self.point(*pos);
                match self.icons.extraction {
                    Some(texture) => self.icon(texture, center, EXTRACTION_ICON_SIZE, color),
                    None => {
                        self.list
                            .add_circle(center, 7.0, BLACK)
                            .filled(true)
                            .build();
                        self.list
                            .add_circle(center, 5.0, color)
                            .filled(true)
                            .build();
                    }
                }
            }
            EspMarker::PackZone { corners } => {
                // Edges with a corner behind the camera are skipped.
                for (start, end) in corners.iter().zip(corners.iter().cycle().skip(1)) {
                    if let (Some(start), Some(end)) = (start, end) {
                        let (start, end) = (self.point(*start), self.point(*end));
                        self.list.add_line(start, end, BLACK).thickness(3.0).build();
                        self.list
                            .add_line(start, end, colors.extraction_active)
                            .thickness(1.5)
                            .build();
                    }
                }
            }
            EspMarker::Truck { pos } => {
                let center = self.point(*pos);
                match self.icons.truck {
                    Some(texture) => self.icon(texture, center, TRUCK_ICON_SIZE, colors.truck),
                    None => {
                        let [x, y] = center;
                        self.list
                            .add_rect([x - 8.0, y - 5.0], [x + 8.0, y + 5.0], BLACK)
                            .filled(true)
                            .build();
                        self.list
                            .add_rect([x - 6.0, y - 3.0], [x + 6.0, y + 3.0], colors.truck)
                            .filled(true)
                            .build();
                    }
                }
            }
            EspMarker::CosmeticBox {
                pos,
                rect,
                parts,
                rarity,
                distance,
                health,
            } => {
                // Unknown rarities are drawn as common.
                let index = usize::try_from(*rarity)
                    .ok()
                    .filter(|&r| r < COSMETIC_RARITIES)
                    .unwrap_or(0);
                let color = COSMETIC_RARITY_COLORS.get(index).copied().unwrap_or(WHITE);
                let name = RARITY_NAMES.get(index).copied().unwrap_or_default();
                let screen_rect = rect.map(|rect| self.rect(rect));
                if let (Some((min, max)), Some((current, max_health))) =
                    (screen_rect.filter(|_| parts.bar), health)
                {
                    // Health values are small integers, so the conversions are exact.
                    self.bar(min, max, fill_ratio(*current as f32, *max_health as f32));
                }
                let anchor = match screen_rect.filter(|_| parts.boxed) {
                    Some((min, max)) => {
                        self.list.add_rect(min, max, BLACK).thickness(3.0).build();
                        self.list.add_rect(min, max, color).thickness(1.0).build();
                        [(min[0] + max[0]) / 2.0, min[1] - 2.0]
                    }
                    None => self.point(*pos),
                };
                if parts.text {
                    let label = format!("{name} | {distance:.0}m");
                    self.label(
                        anchor,
                        &label,
                        color,
                        sizes.boxes,
                        Align::Center,
                        VAlign::Above,
                    );
                }
            }
            EspMarker::Item {
                pos,
                rect,
                parts,
                name,
                distance,
            } => {
                let anchor = match rect.filter(|_| parts.boxed).map(|rect| self.rect(rect)) {
                    Some((min, max)) => {
                        self.list.add_rect(min, max, BLACK).thickness(3.0).build();
                        self.list
                            .add_rect(min, max, colors.items)
                            .thickness(1.0)
                            .build();
                        [(min[0] + max[0]) / 2.0, min[1] - 2.0]
                    }
                    None => self.point(*pos),
                };
                if parts.text {
                    let label = format!("{name} | {distance:.0}m");
                    self.label(
                        anchor,
                        &label,
                        colors.items,
                        sizes.items,
                        Align::Center,
                        VAlign::Above,
                    );
                }
            }
        }
    }

    /// An enemy or player: optional box with a health bar, optional name and health value.
    fn entity(
        &self,
        rect: ScreenRect,
        parts: MarkerParts,
        name: &str,
        color: [f32; 4],
        text_size: f32,
        health: Option<(i32, i32)>,
    ) {
        let (min, max) = self.rect(rect);
        let center_x = (min[0] + max[0]) / 2.0;
        // Health values are small integers, so the conversions are exact.
        let ratio =
            health.map(|(current, max_health)| fill_ratio(current as f32, max_health as f32));

        if parts.boxed {
            self.list.add_rect(min, max, BLACK).thickness(3.0).build();
            self.list.add_rect(min, max, color).thickness(1.0).build();
        }
        if let Some(ratio) = ratio.filter(|_| parts.bar) {
            self.bar(min, max, ratio);
        }

        if parts.text {
            // Without a box the label is tinted with the group color so groups stay distinguishable.
            let name_color = if parts.boxed { WHITE } else { color };
            self.label(
                [center_x, min[1] - 2.0],
                name,
                name_color,
                text_size,
                Align::Center,
                VAlign::Above,
            );
            if let (Some((current, max_health)), Some(ratio)) = (health, ratio) {
                let value = format!("{current}/{max_health}");
                if parts.boxed {
                    self.label(
                        [min[0] - 10.0, min[1]],
                        &current.to_string(),
                        health_color(ratio),
                        text_size,
                        Align::Right,
                        VAlign::Below,
                    );
                } else {
                    self.label(
                        [center_x, min[1]],
                        &value,
                        health_color(ratio),
                        text_size,
                        Align::Center,
                        VAlign::Below,
                    );
                }
            }
        }
    }

    /// A valuable: optional box, durability bar and label; `value` is `(current, original)`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the marker fields one to one"
    )]
    fn valuable(
        &self,
        pos: [f32; 2],
        rect: Option<ScreenRect>,
        parts: MarkerParts,
        name: &str,
        (value, original_value): (f32, f32),
        color: [f32; 4],
        text_size: f32,
    ) {
        let screen_rect = rect.map(|rect| self.rect(rect));
        if let Some((min, max)) = screen_rect.filter(|_| parts.bar) {
            self.bar(min, max, fill_ratio(value, original_value));
        }
        let anchor = match screen_rect.filter(|_| parts.boxed) {
            Some((min, max)) => {
                self.list.add_rect(min, max, BLACK).thickness(3.0).build();
                self.list.add_rect(min, max, color).thickness(1.0).build();
                [(min[0] + max[0]) / 2.0, min[1] - 2.0]
            }
            None => self.point(pos),
        };
        if parts.text {
            let label = format!("{name} | {value:.0}$");
            self.label(
                anchor,
                &label,
                color,
                text_size,
                Align::Center,
                VAlign::Above,
            );
        }
    }

    /// A white icon texture of `size` pixels centered on `center`, tinted with `color` over a black outline.
    fn icon(&self, texture: TextureId, center: [f32; 2], size: f32, color: [f32; 4]) {
        let half = size / 2.0;
        let min = [center[0] - half, center[1] - half];
        let max = [center[0] + half, center[1] + half];
        // The outline is the icon drawn in black, slightly shifted in four directions, as for labels.
        for (dx, dy) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            self.list
                .add_image(
                    texture,
                    [min[0] + dx, min[1] + dy],
                    [max[0] + dx, max[1] + dy],
                )
                .col(BLACK)
                .build();
        }
        self.list.add_image(texture, min, max).col(color).build();
    }

    /// A vertical bar just right of the screen box `min..max`, filled from the bottom by `ratio` and colored from red to green.
    fn bar(&self, min: [f32; 2], max: [f32; 2], ratio: f32) {
        let x = max[0] + BAR_GAP;
        let height = max[1] - min[1];
        self.list
            .add_line([x, min[1]], [x, max[1]], BLACK)
            .thickness(5.0)
            .build();
        self.list
            .add_line(
                [x, max[1] - height * ratio],
                [x, max[1]],
                health_color(ratio),
            )
            .thickness(3.0)
            .build();
    }

    /// Text with a one-pixel black outline.
    fn label(
        &self,
        anchor: [f32; 2],
        text: &str,
        color: [f32; 4],
        size: f32,
        align: Align,
        valign: VAlign,
    ) {
        let [width, height] = self.text.measure(text, size);
        let x = match align {
            Align::Center => anchor[0] - width / 2.0,
            Align::Right => anchor[0] - width,
        };
        let y = match valign {
            VAlign::Above => anchor[1] - height,
            VAlign::Below => anchor[1],
        };
        for (dx, dy) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            self.text.draw([x + dx, y + dy], BLACK, size, text);
        }
        self.text.draw([x, y], color, size, text);
    }
}

/// Logs the first frame that has markers, to confirm that ESP data reaches the render thread.
fn log_first_frame(frame: &EspFrame, display: [f32; 2]) {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        crate::log_info!(
            "drawing {} ESP markers: game screen {}x{}, display {}x{}",
            frame.markers.len(),
            frame.screen[0],
            frame.screen[1],
            display[0],
            display[1]
        );
    }
}

/// Interpolates from red (empty) to green (full).
fn health_color(ratio: f32) -> [f32; 4] {
    [1.0 - ratio, ratio, 0.0, 1.0]
}

/// Share of `max` that `current` makes up, clamped to `0.0..=1.0`; `0.0` when `max` is not positive.
///
/// Values above the maximum (a valuable priced up by the menu) show a full bar.
fn fill_ratio(current: f32, max: f32) -> f32 {
    if max > 0.0 {
        (current / max).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extraction_icon_is_a_square_mask() {
        let side = usize::try_from(ICON_MASK_SIZE).expect("icon size fits usize");
        for mask in [EXTRACTION_ICON_MASK, TRUCK_ICON_MASK] {
            assert_eq!(mask.len(), side * side);
            // An icon must not be blank or fully opaque.
            assert!(mask.contains(&0) && mask.contains(&u8::MAX));
        }
    }

    #[test]
    fn white_rgba_keeps_alpha() {
        assert_eq!(
            white_rgba(&[0, 128]),
            [255, 255, 255, 0, 255, 255, 255, 128]
        );
    }

    #[test]
    fn fill_ratio_is_clamped() {
        assert_eq!(fill_ratio(50.0, 200.0), 0.25);
        assert_eq!(fill_ratio(-5.0, 100.0), 0.0);
        assert_eq!(fill_ratio(999_999.0, 100.0), 1.0);
        assert_eq!(fill_ratio(10.0, 0.0), 0.0);
    }

    #[test]
    fn health_color_goes_from_red_to_green() {
        assert_eq!(health_color(0.0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(health_color(1.0), [0.0, 1.0, 0.0, 1.0]);
    }
}
