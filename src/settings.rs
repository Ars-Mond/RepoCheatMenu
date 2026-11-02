//! Shared mod state: feature toggles, app preferences and one-shot requests.
//!
//! The UI runs on the render thread and the game hooks run on the Unity main thread.
//! Settings are small `Copy` structs behind an [`RwLock`]: hooks take a snapshot with [`cheat`], the UI edits a copy and commits it with [`set_cheat`].
//! The structs double as the TOML file format (see [`crate::config`]); nested structs become TOML tables.

use std::sync::atomic::AtomicBool;
use std::sync::{PoisonError, RwLock};

use serde::{Deserialize, Serialize};

/// Interface language, stored in TOML as `"english"` or `"russian"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Language {
    #[default]
    English,
    Russian,
}

impl Language {
    /// All languages in the order shown in the UI.
    pub(crate) const ALL: [Language; 2] = [Language::English, Language::Russian];

    /// Native name of the language.
    pub(crate) fn native_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Russian => "Русский",
        }
    }
}

/// `[health]` table of a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct HealthSettings {
    pub(crate) godmode: bool,
}

impl HealthSettings {
    pub(crate) const DEFAULT: Self = Self { godmode: false };
}

impl Default for HealthSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `[movement]` table of a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct MovementSettings {
    pub(crate) inf_stamina: bool,
    /// Walk speed multiplier, 1..=5.
    pub(crate) walk_mult: i32,
    /// Sprint speed multiplier, 1..=5.
    pub(crate) sprint_mult: i32,
    /// Crouch speed multiplier, 1..=5.
    pub(crate) crouch_mult: i32,
    pub(crate) inf_jumps: bool,
    pub(crate) no_tumble: bool,
}

impl MovementSettings {
    pub(crate) const DEFAULT: Self = Self {
        inf_stamina: false,
        walk_mult: 1,
        sprint_mult: 1,
        crouch_mult: 1,
        inf_jumps: false,
        no_tumble: false,
    };
}

impl Default for MovementSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `[flashlight]` table of a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct FlashlightSettings {
    /// Intensity in tenths of the value computed by the game, 10..=20.
    pub(crate) intensity: i32,
    /// Spot angle in degrees, 60..=120.
    pub(crate) angle: i32,
    pub(crate) allow_in_crouch: bool,
}

impl FlashlightSettings {
    pub(crate) const DEFAULT: Self = Self {
        intensity: 10,
        angle: 60,
        allow_in_crouch: false,
    };
}

impl Default for FlashlightSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Feature toggles saved in profiles.
///
/// Missing tables and keys take their default values, and unknown keys are ignored, so profiles stay readable when features are added or removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CheatSettings {
    pub(crate) health: HealthSettings,
    pub(crate) movement: MovementSettings,
    pub(crate) flashlight: FlashlightSettings,
}

impl CheatSettings {
    /// Values used on first launch and by "Reset to defaults".
    pub(crate) const DEFAULT: Self = Self {
        health: HealthSettings::DEFAULT,
        movement: MovementSettings::DEFAULT,
        flashlight: FlashlightSettings::DEFAULT,
    };

    /// Clamps numeric values to the ranges offered by the UI, so a hand-edited profile cannot push the game into absurd values.
    #[must_use]
    pub(crate) fn clamped(mut self) -> Self {
        let movement = &mut self.movement;
        movement.walk_mult = movement.walk_mult.clamp(1, 5);
        movement.sprint_mult = movement.sprint_mult.clamp(1, 5);
        movement.crouch_mult = movement.crouch_mult.clamp(1, 5);
        let flashlight = &mut self.flashlight;
        flashlight.intensity = flashlight.intensity.clamp(10, 20);
        flashlight.angle = flashlight.angle.clamp(60, 120);
        self
    }
}

/// `VK_OEM_3`, the `~` key on US layouts.
pub(crate) const DEFAULT_MENU_KEY: i32 = 0xC0;

/// Preferences that are not part of profiles: stored in the global settings file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AppSettings {
    /// Virtual-key code that opens and closes the menu, 1..=254.
    pub(crate) menu_key: i32,
    pub(crate) language: Language,
}

impl AppSettings {
    pub(crate) const DEFAULT: Self = Self {
        menu_key: DEFAULT_MENU_KEY,
        language: Language::English,
    };

    /// Replaces an out-of-range menu key with the default one.
    #[must_use]
    pub(crate) fn validated(mut self) -> Self {
        if !(1..=0xFE).contains(&self.menu_key) {
            self.menu_key = DEFAULT_MENU_KEY;
        }
        self
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

static CHEAT: RwLock<CheatSettings> = RwLock::new(CheatSettings::DEFAULT);
static APP: RwLock<AppSettings> = RwLock::new(AppSettings::DEFAULT);

/// Whether the menu is open. Written on the window thread, read everywhere.
pub(crate) static MENU_VISIBLE: AtomicBool = AtomicBool::new(false);

/// Set by the render thread when the menu hotkey is pressed; consumed on the window thread, which owns the cursor state.
pub(crate) static MENU_TOGGLE_REQUESTED: AtomicBool = AtomicBool::new(false);

/// One-shot request to heal the local player, executed on the game thread.
pub(crate) static HEAL_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Returns a snapshot of the feature toggles.
pub(crate) fn cheat() -> CheatSettings {
    *CHEAT.read().unwrap_or_else(PoisonError::into_inner)
}

/// Replaces the feature toggles; values are clamped to their valid ranges.
pub(crate) fn set_cheat(value: CheatSettings) {
    *CHEAT.write().unwrap_or_else(PoisonError::into_inner) = value.clamped();
}

/// Returns a snapshot of the app preferences.
pub(crate) fn app() -> AppSettings {
    *APP.read().unwrap_or_else(PoisonError::into_inner)
}

/// Replaces the app preferences; an invalid menu key falls back to the default.
pub(crate) fn set_app(value: AppSettings) {
    *APP.write().unwrap_or_else(PoisonError::into_inner) = value.validated();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamped_limits_ranges() {
        let mut settings = CheatSettings::DEFAULT;
        settings.movement.walk_mult = 99;
        settings.flashlight.angle = 0;
        let settings = settings.clamped();
        assert_eq!(settings.movement.walk_mult, 5);
        assert_eq!(settings.flashlight.angle, 60);
    }

    #[test]
    fn validated_rejects_out_of_range_key() {
        let app = AppSettings {
            menu_key: 999,
            language: Language::Russian,
        }
        .validated();
        assert_eq!(app.menu_key, DEFAULT_MENU_KEY);
        assert_eq!(app.language, Language::Russian);
    }
}
