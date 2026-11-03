//! Draws ESP markers on the ImGui background draw list.

use std::sync::atomic::{AtomicBool, Ordering};

use hudhook::imgui::{DrawListMut, ImColor32, Ui};

use crate::game::state::{EspFrame, EspMarker, ScreenRect};
use crate::settings::EspColors;

const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
/// Color of dead players and completed extraction points.
const GREY: [f32; 4] = [0.33, 0.33, 0.33, 1.0];
/// Cosmetic box colors and labels by rarity.
const RARITIES: [([f32; 4], &str); 4] = [
    ([0.75, 0.75, 0.75, 1.0], "Common"),
    ([0.30, 0.91, 0.30, 1.0], "Uncommon"),
    ([0.30, 0.61, 1.0, 1.0], "Rare"),
    ([0.77, 0.30, 1.0, 1.0], "Ultra rare"),
];

/// Horizontal placement of a label relative to its anchor.
#[derive(Clone, Copy)]
enum Align {
    Center,
    /// The label ends at the anchor.
    Right,
}

/// Draws all markers of `frame`, scaled from game screen pixels to the ImGui display.
pub(super) fn draw(ui: &Ui, frame: &EspFrame, colors: &EspColors) {
    if frame.markers.is_empty() || frame.screen[0] <= 0.0 || frame.screen[1] <= 0.0 {
        return;
    }
    let display = ui.io().display_size;
    let scale = [display[0] / frame.screen[0], display[1] / frame.screen[1]];
    log_first_frame(frame, display);
    let painter = Painter {
        ui,
        list: ui.get_background_draw_list(),
        scale,
    };
    for marker in &frame.markers {
        painter.marker(marker, colors);
    }
}

struct Painter<'ui> {
    ui: &'ui Ui,
    list: DrawListMut<'ui>,
    scale: [f32; 2],
}

impl Painter<'_> {
    fn point(&self, p: [f32; 2]) -> [f32; 2] {
        [p[0] * self.scale[0], p[1] * self.scale[1]]
    }

    fn rect(&self, r: ScreenRect) -> ([f32; 2], [f32; 2]) {
        (self.point(r.min), self.point(r.max))
    }

    fn marker(&self, marker: &EspMarker, colors: &EspColors) {
        match marker {
            EspMarker::Enemy {
                rect,
                name,
                health,
                max_health,
            } => self.entity(*rect, name, colors.enemies, Some((*health, *max_health))),
            EspMarker::Player {
                rect,
                name,
                health,
                max_health,
                dead,
            } => {
                let color = if *dead { GREY } else { colors.players };
                let health = (!dead).then_some((*health, *max_health));
                self.entity(*rect, name, color, health);
            }
            EspMarker::Valuable { pos, name, value } => {
                let label = format!("{name} | {value:.0}$");
                self.label(self.point(*pos), &label, colors.valuables, Align::Center);
            }
            EspMarker::Extraction {
                pos,
                active,
                completed,
            } => {
                let color = if *active {
                    colors.extraction_active
                } else if *completed {
                    GREY
                } else {
                    colors.extraction_inactive
                };
                let center = self.point(*pos);
                self.list
                    .add_circle(center, 7.0, BLACK)
                    .filled(true)
                    .build();
                self.list
                    .add_circle(center, 5.0, color)
                    .filled(true)
                    .build();
            }
            EspMarker::Truck { pos } => {
                let [x, y] = self.point(*pos);
                self.list
                    .add_rect([x - 8.0, y - 5.0], [x + 8.0, y + 5.0], BLACK)
                    .filled(true)
                    .build();
                self.list
                    .add_rect([x - 6.0, y - 3.0], [x + 6.0, y + 3.0], colors.truck)
                    .filled(true)
                    .build();
            }
            EspMarker::CosmeticBox {
                pos,
                rarity,
                distance,
            } => {
                let (color, name) = usize::try_from(*rarity)
                    .ok()
                    .and_then(|r| RARITIES.get(r))
                    .copied()
                    .unwrap_or(RARITIES[0]);
                let label = format!("{name} | {distance:.0}m");
                self.label(self.point(*pos), &label, color, Align::Center);
            }
        }
    }

    /// A box with a name above it and, for living entities, a health bar and value on the left.
    fn entity(&self, rect: ScreenRect, name: &str, color: [f32; 4], health: Option<(i32, i32)>) {
        let (min, max) = self.rect(rect);
        self.list.add_rect(min, max, BLACK).thickness(3.0).build();
        self.list.add_rect(min, max, color).thickness(1.0).build();

        let text_height = self.ui.calc_text_size(name)[1];
        let center_x = (min[0] + max[0]) / 2.0;
        self.label(
            [center_x, min[1] - text_height - 2.0],
            name,
            WHITE,
            Align::Center,
        );

        if let Some((current, max_health)) = health {
            let ratio = if max_health > 0 {
                // Health values are small integers, so the conversion is exact.
                (current as f32 / max_health as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let bar_color = health_color(ratio);
            let x = min[0] - 6.0;
            let height = max[1] - min[1];
            self.list
                .add_line([x, min[1]], [x, max[1]], BLACK)
                .thickness(5.0)
                .build();
            self.list
                .add_line([x, max[1] - height * ratio], [x, max[1]], bar_color)
                .thickness(3.0)
                .build();
            self.label(
                [x - 4.0, min[1]],
                &current.to_string(),
                bar_color,
                Align::Right,
            );
        }
    }

    /// Text with a one-pixel black outline.
    fn label(&self, anchor: [f32; 2], text: &str, color: [f32; 4], align: Align) {
        let width = self.ui.calc_text_size(text)[0];
        let x = match align {
            Align::Center => anchor[0] - width / 2.0,
            Align::Right => anchor[0] - width,
        };
        let y = anchor[1];
        for (dx, dy) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            self.list
                .add_text([x + dx, y + dy], ImColor32::from(BLACK), text);
        }
        self.list.add_text([x, y], ImColor32::from(color), text);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_color_goes_from_red_to_green() {
        assert_eq!(health_color(0.0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(health_color(1.0), [0.0, 1.0, 0.0, 1.0]);
    }
}
