//! The Dear ImGui menu, rendered by `hudhook` from the DXGI `Present` hook.
//!
//! Rendering runs on the game's render thread, which is not attached to Mono: the menu only edits [`settings`] and raises requests that the game hooks execute on the main thread.

mod lang;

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
use crate::game::hooks::local_health;
use crate::input;
use crate::settings::{
    self, CheatSettings, HEAL_REQUESTED, Language, MENU_TOGGLE_REQUESTED, MENU_VISIBLE,
};

/// Pixel size of the interface font.
const FONT_SIZE: f32 = 18.0;
/// How long a profile operation result stays on screen.
const STATUS_DURATION: Duration = Duration::from_secs(3);
/// `VK_ESCAPE`: cancels hotkey capture.
const VK_ESCAPE: i32 = 0x1B;
/// First keyboard virtual-key code; lower codes are mouse buttons and `VK_CANCEL`.
const VK_FIRST_KEYBOARD: i32 = 0x08;

/// State of the menu window that lives on the render thread.
pub(crate) struct Menu {
    hotkey_was_down: bool,
    capturing_hotkey: bool,
    profiles: Vec<String>,
    selected_profile: usize,
    profile_name: String,
    status: Option<(String, Instant)>,
}

impl Menu {
    /// Creates the menu with the profile list read from disk.
    pub(crate) fn new() -> Self {
        let mut menu = Self {
            hotkey_was_down: false,
            capturing_hotkey: false,
            profiles: Vec::new(),
            selected_profile: 0,
            profile_name: config::DEFAULT_PROFILE.to_owned(),
            status: None,
        };
        menu.refresh_profiles();
        menu
    }

    fn refresh_profiles(&mut self) {
        self.profiles = config::list_profiles();
        self.selected_profile = self
            .profiles
            .iter()
            .position(|p| *p == self.profile_name)
            .unwrap_or(0);
    }

    fn set_status(&mut self, text: String) {
        self.status = Some((text, Instant::now()));
    }

    /// Opens or closes the menu on a fresh press of the hotkey.
    fn poll_hotkey(&mut self) {
        let down = input::is_key_down(settings::app().menu_key);
        if down && !self.hotkey_was_down && !self.capturing_hotkey {
            MENU_TOGGLE_REQUESTED.store(true, Ordering::Release);
        }
        self.hotkey_was_down = down;
    }

    /// While capturing, assigns the first pressed keyboard key as the menu hotkey. Escape cancels.
    fn poll_hotkey_capture(&mut self) {
        if !self.capturing_hotkey {
            return;
        }
        if input::is_key_down(VK_ESCAPE) {
            self.capturing_hotkey = false;
            return;
        }
        if let Some(vk) = (VK_FIRST_KEYBOARD..=0xFE).find(|&vk| input::is_key_down(vk)) {
            let mut app = settings::app();
            app.menu_key = vk;
            settings::set_app(app);
            if let Err(e) = config::save_app() {
                crate::log_warn!("failed to save app settings: {e}");
            }
            self.capturing_hotkey = false;
            // The key is still held, so the next poll must not treat it as a toggle press.
            self.hotkey_was_down = true;
        }
    }

    fn player_tab(&mut self, ui: &Ui, lang: Language, cheat: &mut CheatSettings) {
        ui.text(Text::Health.get(lang));
        ui.separator();
        ui.checkbox(Text::Godmode.get(lang), &mut cheat.health.godmode);
        match local_health() {
            Some((health, max)) => {
                ui.text(format!(
                    "{}: {health} / {max}",
                    Text::CurrentHealth.get(lang)
                ));
                let _disabled = ui.begin_disabled(health >= max);
                if ui.button(Text::HealToMax.get(lang)) {
                    HEAL_REQUESTED.store(true, Ordering::Release);
                }
            }
            None => ui.text_disabled(Text::NotInGame.get(lang)),
        }

        ui.spacing();
        ui.text(Text::Movement.get(lang));
        ui.separator();
        ui.checkbox(
            Text::InfiniteStamina.get(lang),
            &mut cheat.movement.inf_stamina,
        );
        multiplier_slider(
            ui,
            Text::WalkingSpeed.get(lang),
            &mut cheat.movement.walk_mult,
        );
        multiplier_slider(
            ui,
            Text::RunningSpeed.get(lang),
            &mut cheat.movement.sprint_mult,
        );
        multiplier_slider(
            ui,
            Text::CrouchingSpeed.get(lang),
            &mut cheat.movement.crouch_mult,
        );
        ui.checkbox(Text::InfiniteJumps.get(lang), &mut cheat.movement.inf_jumps);
        ui.checkbox(Text::DontTumble.get(lang), &mut cheat.movement.no_tumble);
        if ui.is_item_hovered() {
            ui.tooltip_text(Text::DontTumbleHint.get(lang));
        }
    }

    fn vision_tab(&mut self, ui: &Ui, lang: Language, cheat: &mut CheatSettings) {
        ui.text(Text::Flashlight.get(lang));
        ui.separator();
        // The intensity is stored in tenths (10..=20), so the label shows it as a multiplier.
        let intensity_label = format!("x{:.1}", cheat.flashlight.intensity as f32 / 10.0);
        ui.slider_config(Text::LightIntensity.get(lang), 10, 20)
            .display_format(&intensity_label)
            .build(&mut cheat.flashlight.intensity);
        let angle_label = format!("{}°", cheat.flashlight.angle);
        ui.slider_config(Text::IlluminationAngle.get(lang), 60, 120)
            .display_format(&angle_label)
            .build(&mut cheat.flashlight.angle);
        ui.checkbox(
            Text::WorksWhileCrouching.get(lang),
            &mut cheat.flashlight.allow_in_crouch,
        );
    }

    fn settings_tab(&mut self, ui: &Ui, lang: Language) {
        ui.text(Text::General.get(lang));
        ui.separator();

        let mut app = settings::app();
        let names: Vec<&str> = Language::ALL.iter().map(|l| l.native_name()).collect();
        let mut index = Language::ALL
            .iter()
            .position(|l| *l == app.language)
            .unwrap_or(0);
        if ui.combo_simple_string(Text::Language.get(lang), &mut index, &names) {
            if let Some(&selected) = Language::ALL.get(index) {
                app.language = selected;
                settings::set_app(app);
                if let Err(e) = config::save_app() {
                    crate::log_warn!("failed to save app settings: {e}");
                }
            }
        }

        let hotkey_label = if self.capturing_hotkey {
            format!("{}###hotkey", Text::PressAnyKey.get(lang))
        } else {
            format!("{}###hotkey", key_name(app.menu_key))
        };
        if ui.button(hotkey_label) {
            self.capturing_hotkey = true;
        }
        ui.same_line();
        ui.text(Text::MenuHotkey.get(lang));

        ui.spacing();
        ui.text(Text::Profile.get(lang));
        ui.separator();

        if !self.profiles.is_empty() {
            let mut selected = self.selected_profile.min(self.profiles.len() - 1);
            if ui.combo_simple_string(
                format!("{}###profiles", Text::ProfileName.get(lang)),
                &mut selected,
                &self.profiles,
            ) {
                self.selected_profile = selected;
                if let Some(name) = self.profiles.get(selected) {
                    self.profile_name.clone_from(name);
                }
            }
        }
        ui.input_text("###profile_name", &mut self.profile_name)
            .hint(Text::ProfileNameHint.get(lang))
            .build();

        let name_valid = config::is_valid_profile_name(&self.profile_name);
        {
            let _disabled = ui.begin_disabled(!name_valid);
            if ui.button(Text::Save.get(lang)) {
                let result = config::save_profile(&self.profile_name);
                self.report(lang, Text::Saved, result);
                self.refresh_profiles();
            }
            ui.same_line();
            let exists = name_valid && config::profile_exists(&self.profile_name);
            let _missing = ui.begin_disabled(!exists);
            if ui.button(Text::Load.get(lang)) {
                let result = config::load_profile(&self.profile_name);
                self.report(lang, Text::Loaded, result);
            }
            ui.same_line();
            if ui.button(Text::Delete.get(lang)) {
                let result = config::delete_profile(&self.profile_name);
                self.report(lang, Text::Deleted, result);
                self.refresh_profiles();
            }
        }
        if !name_valid {
            ui.text_disabled(Text::InvalidProfileName.get(lang));
        }

        if ui.button(Text::ResetDefaults.get(lang)) {
            settings::set_cheat(CheatSettings::DEFAULT);
        }
        ui.text_disabled(Text::DefaultHint.get(lang));

        if let Some((text, since)) = &self.status {
            if since.elapsed() < STATUS_DURATION {
                ui.text(text);
            } else {
                self.status = None;
            }
        }
    }

    fn report(&mut self, lang: Language, success: Text, result: Result<(), config::ConfigError>) {
        match result {
            Ok(()) => self.set_status(success.get(lang).to_owned()),
            Err(e) => {
                crate::log_warn!("profile operation on {:?} failed: {e}", self.profile_name);
                self.set_status(format!("{}: {e}", Text::Failed.get(lang)));
            }
        }
    }
}

impl ImguiRenderLoop for Menu {
    fn initialize<'a>(&'a mut self, ctx: &mut Context, _render_context: &'a mut dyn RenderContext) {
        ctx.set_ini_filename(None::<PathBuf>);

        let io = ctx.io_mut();
        // The OS cursor is forced visible by the input hooks, so ImGui must neither draw its own nor change the shape.
        io.mouse_draw_cursor = false;
        io.config_flags |= ConfigFlags::NO_MOUSE_CURSOR_CHANGE;

        match load_system_font() {
            Some(data) => {
                ctx.fonts().add_font(&[FontSource::TtfData {
                    data: &data,
                    size_pixels: FONT_SIZE,
                    config: Some(FontConfig {
                        glyph_ranges: FontGlyphRanges::cyrillic(),
                        ..FontConfig::default()
                    }),
                }]);
            }
            None => {
                crate::log_warn!("system font not found, Cyrillic text will not render");
                ctx.fonts()
                    .add_font(&[FontSource::DefaultFontData { config: None }]);
            }
        }
        crate::log_info!("ImGui context initialized");
    }

    fn before_render<'a>(
        &'a mut self,
        _ctx: &mut Context,
        _render_context: &'a mut dyn RenderContext,
    ) {
        self.poll_hotkey_capture();
        self.poll_hotkey();
    }

    fn render(&mut self, ui: &mut Ui) {
        if !MENU_VISIBLE.load(Ordering::Acquire) {
            return;
        }

        let lang = settings::app().language;
        let mut cheat = settings::cheat();
        let before = cheat;

        ui.window("REPO Cheat Menu")
            .size([560.0, 480.0], Condition::FirstUseEver)
            .collapsible(false)
            .build(|| {
                let Some(_tabs) = ui.tab_bar("tabs") else {
                    return;
                };
                // `###id` keeps tab identity stable when the language changes the visible label.
                if let Some(_tab) = ui.tab_item(format!("{}###player", Text::TabPlayer.get(lang))) {
                    self.player_tab(ui, lang, &mut cheat);
                }
                if let Some(_tab) = ui.tab_item(format!("{}###vision", Text::TabVision.get(lang))) {
                    self.vision_tab(ui, lang, &mut cheat);
                }
                if let Some(_tab) =
                    ui.tab_item(format!("{}###settings", Text::TabSettings.get(lang)))
                {
                    self.settings_tab(ui, lang);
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

/// Draws a 1..=5 speed multiplier slider labelled `1x`..`5x`.
fn multiplier_slider(ui: &Ui, label: &str, value: &mut i32) {
    let display = format!("{value}x");
    ui.slider_config(label, 1, 5)
        .display_format(&display)
        .build(value);
}

/// Reads a TrueType font with Cyrillic glyphs from the Windows fonts directory.
fn load_system_font() -> Option<Vec<u8>> {
    let windir =
        std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    ["segoeui.ttf", "arial.ttf", "tahoma.ttf"]
        .iter()
        .find_map(|name| std::fs::read(windir.join("Fonts").join(name)).ok())
}

/// Returns a human-readable name of a virtual key, e.g. `~` or `F5`.
fn key_name(vk: i32) -> String {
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

// The menu holds only plain data, but `ImguiRenderLoop` requires `Send + Sync` for hooks built from it.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Menu>();
};
