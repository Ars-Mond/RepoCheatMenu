//! The Dear ImGui menu and ESP overlay, rendered by `hudhook` from the DXGI `Present` hook.
//!
//! Rendering runs on the game's render thread, which is not attached to Mono: the UI reads the [`state::GameView`] snapshot, edits [`settings`] and queues [`state::Command`]s for the main thread.

mod esp;
mod lang;
mod tabs;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hudhook::imgui::{
    Condition, ConfigFlags, Context, FontConfig, FontGlyphRanges, FontSource, Io, Ui,
};
use hudhook::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyNameTextW, MAPVK_VK_TO_VSC, MapVirtualKeyW,
};
use hudhook::{ImguiRenderLoop, MessageFilter, RenderContext};

use self::lang::Text;
use crate::config;
use crate::game::state::{self, ObjectId};
use crate::input;
use crate::settings::{self, Language, MENU_TOGGLE_REQUESTED, MENU_VISIBLE};

/// Pixel size of the interface font.
const FONT_SIZE: f32 = 16.0;
/// JetBrains Mono Regular, embedded so the menu does not depend on fonts installed on the player's system. It covers Latin and Cyrillic.
const FONT_DATA: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/resources/fonts/jetbrains_mono/JetBrainsMono-Regular.ttf"
));
/// Sarasa Mono Slab SC Regular cut down by `build.rs` to the Chinese, Japanese and Korean characters of the translations; merged into the interface font.
///
/// One regional variant serves all three languages; it draws Han characters in the Simplified Chinese style.
const CJK_FONT_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cjk_subset.ttf"));
/// How long a profile operation result stays on screen.
const STATUS_DURATION: Duration = Duration::from_secs(3);
/// `VK_ESCAPE`: cancels hotkey capture.
const VK_ESCAPE: i32 = 0x1B;
/// First keyboard virtual-key code; lower codes are mouse buttons and `VK_CANCEL`.
const VK_FIRST_KEYBOARD: i32 = 0x08;

/// Tabs in the order of the original menu.
const TABS: [(Text, &str); 10] = [
    (Text::TabStats, "stats"),
    (Text::TabEntities, "entities"),
    (Text::TabVision, "vision"),
    (Text::TabValuables, "valuables"),
    (Text::TabItems, "items"),
    (Text::TabAimbot, "aimbot"),
    (Text::TabLevel, "level"),
    (Text::TabMisc, "misc"),
    (Text::TabCosmetics, "cosmetics"),
    (Text::TabSettings, "settings"),
];

/// A configurable hotkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HotkeyTarget {
    /// Opens and closes the menu.
    Menu,
    /// Toggles "freeze extraction".
    FreezeExtraction,
    /// Toggles the free camera.
    Freecam,
    /// Held to aim; unlike the toggles it may be a mouse button.
    Aimbot,
    /// Toggles the game's cinematic mode.
    Cinematic,
    /// Discounts the held or last held shop item.
    Discount,
}

/// Whether `hotkey` went down since the previous poll; `was_down` keeps the state between polls. Hotkey `0` means none.
fn fresh_press(hotkey: i32, was_down: &mut bool) -> bool {
    let down = hotkey != 0 && input::is_hotkey_down(hotkey);
    let fresh = down && !*was_down;
    *was_down = down;
    fresh
}

/// State of the menu window that lives on the render thread.
pub(crate) struct Menu {
    hotkey_was_down: bool,
    /// Whether Escape was held during the previous poll, so holding it does not close the menu again after reopening.
    escape_was_down: bool,
    freeze_key_was_down: bool,
    freecam_key_was_down: bool,
    cinematic_key_was_down: bool,
    discount_key_was_down: bool,
    /// Applies the saved window layout, or the default one, on the next frame: set at startup and by "reset window".
    restore_window: bool,
    /// The hotkey that the next key press is assigned to.
    capturing: Option<HotkeyTarget>,
    icons: esp::Icons,
    profiles: Vec<String>,
    selected_profile: usize,
    new_profile_name: String,
    status: Option<(String, Instant)>,
    selected_enemy: usize,
    selected_player: Option<ObjectId>,
    selected_valuable: usize,
    valuable_value: String,
    selected_item: usize,
    selected_rarity: usize,
    currency_input: String,
    cosmetic_search: String,
    /// `0` shows every rarity, otherwise rarity index + 1.
    cosmetic_rarity_filter: usize,
    cosmetic_only_locked: bool,
    cosmetic_hide_unfinished: bool,
    /// Catalog indices of locked cosmetics picked for unlocking; kept while the filters change.
    selected_cosmetics: BTreeSet<usize>,
    /// Catalog index of the last row clicked without Shift, where a Shift range starts.
    cosmetic_anchor: Option<usize>,
    token_rarity: usize,
    token_count: i32,
    /// Backup file names, newest first, with the time they were read from disk.
    backups: Vec<String>,
    backups_listed: Option<Instant>,
    selected_backup: usize,
    backup_status: Option<(String, Instant)>,
    /// Enemy type picked in the aimbot's list of available types.
    aim_type_selected: Option<String>,
    /// Row picked in the aimbot's target order.
    aim_order_selected: Option<usize>,
    /// Player whose upgrades the upgrade editor shows; `None` shows the local player.
    upgrade_player: Option<ObjectId>,
}

impl Menu {
    /// Creates the menu with the profile list read from disk.
    pub(crate) fn new() -> Self {
        let mut menu = Self {
            hotkey_was_down: false,
            escape_was_down: false,
            freeze_key_was_down: false,
            freecam_key_was_down: false,
            cinematic_key_was_down: false,
            discount_key_was_down: false,
            restore_window: true,
            capturing: None,
            icons: esp::Icons::default(),
            profiles: Vec::new(),
            selected_profile: 0,
            new_profile_name: String::new(),
            status: None,
            selected_enemy: 0,
            selected_player: None,
            selected_valuable: 0,
            valuable_value: String::new(),
            selected_item: 0,
            selected_rarity: 0,
            currency_input: String::new(),
            cosmetic_search: String::new(),
            cosmetic_rarity_filter: 0,
            cosmetic_only_locked: false,
            cosmetic_hide_unfinished: false,
            selected_cosmetics: BTreeSet::new(),
            cosmetic_anchor: None,
            token_rarity: 0,
            token_count: 1,
            backups: Vec::new(),
            backups_listed: None,
            selected_backup: 0,
            backup_status: None,
            aim_type_selected: None,
            aim_order_selected: None,
            upgrade_player: None,
        };
        menu.refresh_profiles();
        menu
    }

    fn refresh_profiles(&mut self) {
        self.profiles = config::list_profiles();
        if self.selected_profile >= self.profiles.len() {
            self.selected_profile = 0;
        }
    }

    fn set_status(&mut self, text: String) {
        self.status = Some((text, Instant::now()));
    }

    /// Shows the result of a profile operation.
    fn report(&mut self, lang: Language, success: Text, result: Result<(), config::ConfigError>) {
        match result {
            Ok(()) => self.set_status(success.get(lang).to_owned()),
            Err(e) => {
                crate::log_warn!("profile operation failed: {e}");
                self.set_status(format!("{}: {e}", Text::Failed.get(lang)));
            }
        }
    }

    /// Opens or closes the menu on a fresh press of the hotkey, and closes it on a fresh press of Escape when enabled.
    ///
    /// Escape never opens the menu, so in the game it keeps opening the pause menu.
    fn poll_hotkey(&mut self) {
        let app = settings::app();
        let capturing = self.capturing.is_some();
        let down = input::is_hotkey_down(app.menu_key);
        let mut toggle = down && !self.hotkey_was_down && !capturing;
        self.hotkey_was_down = down;

        let escape = input::is_key_down(VK_ESCAPE);
        // An Escape hotkey already toggles the menu above.
        if escape
            && !self.escape_was_down
            && !capturing
            && app.close_on_escape
            && settings::hotkey_key(app.menu_key) != VK_ESCAPE
            && MENU_VISIBLE.load(Ordering::Acquire)
        {
            toggle = true;
        }
        self.escape_was_down = escape;

        if toggle {
            MENU_TOGGLE_REQUESTED.store(true, Ordering::Release);
        }
    }

    /// Polls the toggle hotkeys: "freeze extraction" (host only), the free camera, the cinematic mode and the shop discount (host only).
    ///
    /// Presses are ignored while the menu is open and a text field has focus, so typing a letter that happens to be a hotkey does not toggle anything.
    fn poll_toggle_hotkeys(&mut self, typing: bool) {
        let app = settings::app();
        let freeze = fresh_press(app.freeze_extraction_key, &mut self.freeze_key_was_down);
        let freecam = fresh_press(app.freecam_key, &mut self.freecam_key_was_down);
        let cinematic = fresh_press(app.cinematic_key, &mut self.cinematic_key_was_down);
        let discount = fresh_press(app.discount_key, &mut self.discount_key_was_down);
        let typing = typing && MENU_VISIBLE.load(Ordering::Acquire);
        if typing || self.capturing.is_some() || !(freeze || freecam || cinematic || discount) {
            return;
        }
        let view = state::view();
        if freeze && !view.is_client {
            let mut cheat = settings::cheat();
            cheat.extraction.freeze = !cheat.extraction.freeze;
            settings::set_cheat(cheat);
            crate::log_info!("freeze extraction: {}", cheat.extraction.freeze);
        }
        if let Some(camera) = view.freecam.filter(|_| freecam) {
            state::push_command(state::Command::SetFreecam(!camera.enabled));
        }
        if let Some(active) = view.cinematic.filter(|_| cinematic) {
            state::push_command(state::Command::SetCinematic(!active));
        }
        if discount && !view.is_client {
            state::push_command(state::Command::DiscountShopItem);
        }
    }

    /// While capturing, assigns the first pressed keyboard key, together with the Ctrl, Shift and Alt keys held at that moment, to the captured hotkey. Escape cancels.
    ///
    /// Modifier keys alone are not taken, so they can be pressed first to build a combination.
    /// Hotkeys never share a combination: a toggle hotkey cannot take the menu's, and assigning one clears any other toggle hotkey that had it.
    fn poll_hotkey_capture(&mut self) {
        let Some(target) = self.capturing else {
            return;
        };
        if input::is_key_down(VK_ESCAPE) {
            self.capturing = None;
            // The same press must not also close the menu.
            self.escape_was_down = true;
            return;
        }
        let mut app = settings::app();
        let modifiers = input::held_modifiers();
        let mouse: &[i32] = if target == HotkeyTarget::Aimbot {
            &input::TRACKED_MOUSE_BUTTONS
        } else {
            &[]
        };
        let pressed = mouse
            .iter()
            .copied()
            .chain(VK_FIRST_KEYBOARD..=0xFE)
            .filter(|&vk| !input::is_modifier_key(vk))
            .map(|vk| vk | modifiers)
            .filter(|&hotkey| target == HotkeyTarget::Menu || hotkey != app.menu_key)
            .find(|&hotkey| input::is_key_down(settings::hotkey_key(hotkey)));
        let Some(vk) = pressed else {
            return;
        };
        for key in [
            &mut app.freeze_extraction_key,
            &mut app.freecam_key,
            &mut app.aimbot_key,
            &mut app.cinematic_key,
            &mut app.discount_key,
        ] {
            if *key == vk {
                *key = 0;
            }
        }
        // The key is still held, so the next poll must not treat it as a toggle press.
        match target {
            HotkeyTarget::Menu => {
                app.menu_key = vk;
                self.hotkey_was_down = true;
            }
            HotkeyTarget::FreezeExtraction => {
                app.freeze_extraction_key = vk;
                self.freeze_key_was_down = true;
            }
            HotkeyTarget::Freecam => {
                app.freecam_key = vk;
                self.freecam_key_was_down = true;
            }
            HotkeyTarget::Aimbot => app.aimbot_key = vk,
            HotkeyTarget::Cinematic => {
                app.cinematic_key = vk;
                self.cinematic_key_was_down = true;
            }
            HotkeyTarget::Discount => {
                app.discount_key = vk;
                self.discount_key_was_down = true;
            }
        }
        settings::set_app(app);
        save_app_settings();
        self.capturing = None;
    }
}

/// Builds an ImGui glyph range list for sorted, distinct characters: pairs of first and last code points of each run, ended by `0`.
///
/// The list must outlive the font atlas, which lives as long as the ImGui context, so it is leaked; this runs once when the context is created.
fn glyph_ranges(chars: &[char]) -> &'static [u32] {
    Box::leak(range_pairs(chars).into_boxed_slice())
}

/// The run pairs of [`glyph_ranges`], ended by `0`.
fn range_pairs(chars: &[char]) -> Vec<u32> {
    let mut ranges: Vec<u32> = Vec::with_capacity(chars.len() * 2 + 1);
    for code in chars.iter().map(|&c| u32::from(c)) {
        match ranges.last_mut() {
            // Consecutive code points extend the current run.
            Some(last) if last.checked_add(1) == Some(code) => *last = code,
            _ => ranges.extend([code, code]),
        }
    }
    ranges.push(0);
    ranges
}

/// Layout of the menu window before the user moves or resizes it.
const DEFAULT_WINDOW: settings::WindowLayout = settings::WindowLayout {
    x: 60.0,
    y: 60.0,
    width: 860.0,
    height: 600.0,
};

/// Saves the position and size of the current window once the user has moved or resized it, if they differ from `saved`.
///
/// Nothing is written while a mouse button is held, so a drag is saved once when it ends rather than every frame.
fn remember_window_layout(ui: &Ui, saved: Option<settings::WindowLayout>) {
    if ui.is_any_mouse_down() {
        return;
    }
    let ([x, y], [width, height]) = (ui.window_pos(), ui.window_size());
    let layout = settings::WindowLayout {
        x,
        y,
        width,
        height,
    };
    let unchanged = saved.unwrap_or(DEFAULT_WINDOW);
    let moved = [
        layout.x - unchanged.x,
        layout.y - unchanged.y,
        layout.width - unchanged.width,
        layout.height - unchanged.height,
    ]
    .iter()
    .any(|delta| delta.abs() >= 1.0);
    if moved && layout.is_valid() {
        let mut app = settings::app();
        app.menu_window = Some(layout);
        settings::set_app(app);
        save_app_settings();
    }
}

/// Saves app preferences, logging failures.
fn save_app_settings() {
    if let Err(e) = config::save_app() {
        crate::log_warn!("failed to save app settings: {e}");
    }
}

impl ImguiRenderLoop for Menu {
    fn before_wnd_proc(
        &self,
        _hwnd: hudhook::windows::Win32::Foundation::HWND,
        umsg: u32,
        wparam: hudhook::windows::Win32::Foundation::WPARAM,
        lparam: hudhook::windows::Win32::Foundation::LPARAM,
    ) -> hudhook::BeforeWndProc {
        input::track_mouse_message(umsg, wparam.0, lparam.0);
        hudhook::BeforeWndProc::Continue
    }

    fn initialize<'a>(&'a mut self, ctx: &mut Context, render_context: &'a mut dyn RenderContext) {
        for (name, mask, slot) in [
            (
                "extraction",
                esp::EXTRACTION_ICON_MASK,
                &mut self.icons.extraction,
            ),
            ("truck", esp::TRUCK_ICON_MASK, &mut self.icons.truck),
        ] {
            let rgba = esp::white_rgba(mask);
            match render_context.load_texture(&rgba, esp::ICON_MASK_SIZE, esp::ICON_MASK_SIZE) {
                Ok(texture) => *slot = Some(texture),
                Err(e) => crate::log_warn!("failed to load the {name} icon: {e:?}"),
            }
        }

        ctx.set_ini_filename(None::<PathBuf>);

        let io = ctx.io_mut();
        // The OS cursor is forced visible by the input hooks, so ImGui must neither draw its own nor change the shape.
        io.mouse_draw_cursor = false;
        io.config_flags |= ConfigFlags::NO_MOUSE_CURSOR_CHANGE;

        // The first font is the interface default; the second, larger one is scaled down for ESP labels so they stay sharp at any configured size.
        // Only the interface font shows translated strings, so only it gets the CJK glyphs, merged in as a second source.
        let base = |size_pixels| FontSource::TtfData {
            data: FONT_DATA,
            size_pixels,
            config: Some(FontConfig {
                // Latin, Latin-1 (includes `°`) and Cyrillic.
                glyph_ranges: FontGlyphRanges::cyrillic(),
                ..FontConfig::default()
            }),
        };
        let cjk = FontSource::TtfData {
            data: CJK_FONT_DATA,
            size_pixels: FONT_SIZE,
            config: Some(FontConfig {
                glyph_ranges: FontGlyphRanges::from_slice(glyph_ranges(&lang::wide_characters())),
                ..FontConfig::default()
            }),
        };
        ctx.fonts().add_font(&[base(FONT_SIZE), cjk]);
        ctx.fonts().add_font(&[base(esp::FONT_SIZE)]);
        crate::log_info!("ImGui context initialized");
    }

    fn before_render<'a>(
        &'a mut self,
        ctx: &mut Context,
        _render_context: &'a mut dyn RenderContext,
    ) {
        self.poll_hotkey_capture();
        self.poll_hotkey();
        self.poll_toggle_hotkeys(ctx.io().want_text_input);
    }

    fn render(&mut self, ui: &mut Ui) {
        let app = settings::app();
        let visible = MENU_VISIBLE.load(Ordering::Acquire);

        esp::draw(
            ui,
            &state::esp(),
            &app.esp_colors,
            &app.esp_text_sizes,
            &self.icons,
        );
        if !visible {
            return;
        }
        if app.darken_background {
            let size = ui.io().display_size;
            ui.get_background_draw_list()
                .add_rect([0.0, 0.0], size, [0.0, 0.0, 0.0, 0.9])
                .filled(true)
                .build();
        }

        let lang = app.language;
        let view = state::view();
        let mut cheat = settings::cheat();
        let before = cheat;

        // `###menu` keeps the window identity stable while the title text is built at runtime.
        let title = format!(
            "REPO Cheat Menu v{} (REPO {})###menu",
            env!("CARGO_PKG_VERSION"),
            crate::repo_version()
        );
        // The saved layout (or the default one after a reset) is applied once; afterwards the user moves the window freely.
        let mut window = ui.window(title).collapsible(false);
        if std::mem::take(&mut self.restore_window) {
            let layout = app
                .menu_window
                .unwrap_or(DEFAULT_WINDOW)
                .fitted(ui.io().display_size);
            window = window
                .position([layout.x, layout.y], Condition::Always)
                .size([layout.width, layout.height], Condition::Always);
        } else {
            window = window.size(
                [DEFAULT_WINDOW.width, DEFAULT_WINDOW.height],
                Condition::FirstUseEver,
            );
        }
        window.build(|| {
            remember_window_layout(ui, app.menu_window);
            let Some(_tabs) = ui.tab_bar("tabs") else {
                return;
            };
            for (index, (title, id)) in TABS.iter().enumerate() {
                // `###id` keeps tab identity stable when the language changes the visible label.
                let Some(_tab) = ui.tab_item(format!("{}###{id}", title.get(lang))) else {
                    continue;
                };
                let mut ctx = tabs::TabContext {
                    ui,
                    lang,
                    view: &view,
                    cheat: &mut cheat,
                };
                match index {
                    0 => tabs::stats(self, &mut ctx),
                    1 => tabs::entities(self, &mut ctx),
                    2 => tabs::vision(self, &mut ctx),
                    3 => tabs::valuables(self, &mut ctx),
                    4 => tabs::items(self, &mut ctx),
                    5 => tabs::aimbot(self, &mut ctx),
                    6 => tabs::level(&mut ctx),
                    7 => tabs::misc(self, &mut ctx),
                    8 => tabs::cosmetics(self, &mut ctx),
                    _ => tabs::settings(self, &mut ctx),
                }
            }
        });

        // The settings tab may replace the settings itself (load, reset), so only widget edits are written back.
        if cheat != before {
            settings::set_cheat(cheat);
        }
    }

    fn message_filter(&self, _io: &Io) -> MessageFilter {
        if MENU_VISIBLE.load(Ordering::Acquire) {
            MessageFilter::InputKeyboard | MessageFilter::InputMouse | MessageFilter::InputRaw
        } else {
            MessageFilter::empty()
        }
    }
}

/// Returns a human-readable name of a hotkey, e.g. `~`, `F5` or `Ctrl+Shift+F`.
fn hotkey_name(hotkey: i32) -> String {
    format!(
        "{}{}",
        modifier_prefix(hotkey),
        key_name(settings::hotkey_key(hotkey))
    )
}

/// Returns the modifiers of a hotkey as a `Ctrl+Shift+Alt+` style prefix, in that fixed order.
fn modifier_prefix(hotkey: i32) -> String {
    [
        (settings::HOTKEY_CTRL, "Ctrl+"),
        (settings::HOTKEY_SHIFT, "Shift+"),
        (settings::HOTKEY_ALT, "Alt+"),
    ]
    .into_iter()
    .filter(|&(flag, _)| hotkey & flag != 0)
    .map(|(_, name)| name)
    .collect()
}

/// Returns a human-readable name of a virtual key, e.g. `~` or `F5`.
fn key_name(vk: i32) -> String {
    if let Some(index) = input::TRACKED_MOUSE_BUTTONS
        .iter()
        .position(|&button| button == vk)
    {
        // The buttons are listed in order: right is mouse 2, middle is mouse 3, the side buttons are 4 and 5.
        return format!("Mouse{}", index + 2);
    }
    let fallback = || format!("VK 0x{vk:02X}");
    let Ok(code) = u32::try_from(vk) else {
        return fallback();
    };

    // SAFETY: MapVirtualKeyW accepts any code and returns 0 for unknown keys.
    let scan = unsafe { MapVirtualKeyW(code, MAPVK_VK_TO_VSC) };
    if scan == 0 {
        return fallback();
    }
    let mut buf = [0u16; 64];
    // GetKeyNameTextW expects the scan code in bits 16..24 of an lParam-style value; scan codes fit in 8 bits.
    let lparam = i32::try_from(scan << 16).unwrap_or(0);
    // SAFETY: `buf` is a valid writable buffer; the function writes at most its length.
    let len = unsafe { GetKeyNameTextW(lparam, &mut buf) };
    match usize::try_from(len) {
        Ok(len) if len > 0 => String::from_utf16_lossy(buf.get(..len).unwrap_or(&[])),
        _ => fallback(),
    }
}

// `ImguiRenderLoop` requires `Send + Sync` for hooks built from the menu, which holds only plain data.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Menu>();
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_prefix_lists_flags_in_order() {
        assert_eq!(modifier_prefix(0x46), "");
        let all = 0x46 | settings::HOTKEY_ALT | settings::HOTKEY_SHIFT | settings::HOTKEY_CTRL;
        assert_eq!(modifier_prefix(all), "Ctrl+Shift+Alt+");
        assert_eq!(modifier_prefix(0x46 | settings::HOTKEY_ALT), "Alt+");
    }

    #[test]
    fn glyph_ranges_merge_consecutive_characters() {
        assert_eq!(range_pairs(&[]), [0]);
        assert_eq!(
            range_pairs(&['あ', 'ぃ', 'い', '中']),
            [0x3042, 0x3044, 0x4E2D, 0x4E2D, 0]
        );
    }
}
