//! Shared mod settings and flags.
//!
//! The UI runs on the render thread and the game hooks run on the Unity main thread.
//! Settings are small `Copy` structs behind an [`RwLock`]: hooks take a snapshot with [`cheat`], the UI edits a copy and commits it with [`set_cheat`].
//! The structs double as the TOML file format (see [`crate::config`]); nested structs become TOML tables.

use std::sync::atomic::AtomicBool;
use std::sync::{PoisonError, RwLock};

use serde::{Deserialize, Serialize};

/// Interface language, stored in TOML by its lowercase English name, e.g. `"english"` or `"german"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Language {
    #[default]
    English,
    Russian,
    Latin,
    /// Serbian in Cyrillic script: the Latin script needs glyphs the embedded font does not include.
    Serbian,
    Finnish,
    German,
    Portuguese,
    /// Simplified Chinese.
    Chinese,
    Japanese,
    Korean,
}

impl Language {
    /// All languages in the order shown in the UI.
    pub(crate) const ALL: [Language; 10] = [
        Language::English,
        Language::Russian,
        Language::Latin,
        Language::Serbian,
        Language::Finnish,
        Language::German,
        Language::Portuguese,
        Language::Chinese,
        Language::Japanese,
        Language::Korean,
    ];

    /// Native name of the language.
    pub(crate) fn native_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Russian => "Русский",
            Language::Latin => "Latina",
            Language::Serbian => "Српски",
            Language::Finnish => "Suomi",
            Language::German => "Deutsch",
            Language::Portuguese => "Português",
            Language::Chinese => "简体中文",
            Language::Japanese => "日本語",
            Language::Korean => "한국어",
        }
    }
}

/// How an object group is shown through walls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EspMode {
    #[default]
    Off,
    /// A text label.
    Text,
    /// A screen-space box.
    Box,
    /// A label and a box.
    TextBox,
    /// The object's own meshes drawn in a flat color on top of everything.
    XRay,
    /// A label and x-ray highlighting.
    TextXRay,
}

impl EspMode {
    /// All modes in the order shown in the UI.
    pub(crate) const ALL: [EspMode; 6] = [
        EspMode::Off,
        EspMode::Text,
        EspMode::Box,
        EspMode::TextBox,
        EspMode::XRay,
        EspMode::TextXRay,
    ];

    /// Whether a text label is drawn.
    pub(crate) fn text(self) -> bool {
        matches!(self, EspMode::Text | EspMode::TextBox | EspMode::TextXRay)
    }

    /// Whether a box is drawn.
    pub(crate) fn boxed(self) -> bool {
        matches!(self, EspMode::Box | EspMode::TextBox)
    }

    /// Whether the meshes are highlighted through walls.
    pub(crate) fn xray(self) -> bool {
        matches!(self, EspMode::XRay | EspMode::TextXRay)
    }

    /// Whether a vertical health or durability bar is drawn next to the object: with a box or with x-ray.
    pub(crate) fn bar(self) -> bool {
        self.boxed() || self.xray()
    }

    /// Whether screen-space markers (text, box or bar) are collected.
    pub(crate) fn markers(self) -> bool {
        self.text() || self.bar()
    }
}

/// How cosmetic boxes spawn when a level is generated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BoxSpawn {
    /// The game's own chance.
    #[default]
    Normal,
    /// The first spawn roll of every level succeeds, so each level has at least one box; the rarity is still random.
    AtLeastOne,
    /// One box of every rarity in every level, instead of the random rolls.
    AllRarities,
}

impl BoxSpawn {
    /// All modes in the order shown in the UI.
    pub(crate) const ALL: [BoxSpawn; 3] = [
        BoxSpawn::Normal,
        BoxSpawn::AtLeastOne,
        BoxSpawn::AllRarities,
    ];
}

/// Declares a profile table: a `Copy` struct with `#[serde(default)]`, a `DEFAULT` constant and a matching `Default` impl.
/// How the aimbot turns toward its target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AimMode {
    /// Turns the camera; the game then points the held weapon where the player looks. Works on clients too.
    #[default]
    Camera,
    /// Turns only the held weapon, which the game rotates physically toward its aim; host only.
    Weapon,
    /// Turns only the held weapon through the game's own "rotate object" control, which every player has; the game freezes the camera while an object is rotated.
    Rotate,
}

impl AimMode {
    pub(crate) const ALL: [AimMode; 3] = [AimMode::Camera, AimMode::Weapon, AimMode::Rotate];

    /// Whether the mode needs the host.
    pub(crate) fn host_only(self) -> bool {
        self == AimMode::Weapon
    }
}

/// Which enemy the aimbot picks among those inside its field of view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AimTarget {
    /// The closest enemy.
    #[default]
    Nearest,
    /// The enemy with the most health left.
    MostHealth,
    /// Enemy types of the custom list, in its order; other types are ignored.
    Custom,
}

impl AimTarget {
    pub(crate) const ALL: [AimTarget; 3] =
        [AimTarget::Nearest, AimTarget::MostHealth, AimTarget::Custom];
}

/// Valid range of the aimbot field of view in degrees: the full angle of the cone around the crosshair.
pub(crate) const AIM_FOV_RANGE: std::ops::RangeInclusive<i32> = 2..=180;
/// Valid range of the aimbot smoothing; 0 turns instantly.
pub(crate) const AIM_SMOOTH_RANGE: std::ops::RangeInclusive<i32> = 0..=20;
/// Valid range of the aimbot maximum distance in meters.
pub(crate) const AIM_DISTANCE_RANGE: std::ops::RangeInclusive<i32> = 5..=300;

/// One entry of the aimbot's custom target list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AimPriority {
    /// Enemy type, as `EnemyParent.enemyName`.
    pub(crate) name: String,
    /// Unchecked entries stay in the list but are never targeted.
    #[serde(default = "enabled_by_default")]
    pub(crate) enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

macro_rules! settings_table {
    (
        $(#[$attr:meta])*
        $name:ident {
            $( $(#[$fattr:meta])* $field:ident : $ty:ty = $default:expr, )*
        }
    ) => {
        $(#[$attr])*
        #[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub(crate) struct $name {
            $( $(#[$fattr])* pub(crate) $field: $ty, )*
        }

        impl $name {
            pub(crate) const DEFAULT: Self = Self { $( $field: $default, )* };
        }

        impl Default for $name {
            fn default() -> Self {
                Self::DEFAULT
            }
        }
    };
}

settings_table! {
    /// `[health]` table of a profile.
    HealthSettings {
        godmode: bool = false,
    }
}

settings_table! {
    /// `[movement]` table of a profile.
    MovementSettings {
        inf_stamina: bool = false,
        /// Walk speed multiplier, 1..=5.
        walk_mult: i32 = 1,
        /// Sprint speed multiplier, 1..=5.
        sprint_mult: i32 = 1,
        /// Crouch speed multiplier, 1..=5.
        crouch_mult: i32 = 1,
        inf_jumps: bool = false,
        no_tumble: bool = false,
    }
}

/// Allowed values of [`GrabSettings::strength`].
pub(crate) const GRAB_STRENGTH_RANGE: std::ops::RangeInclusive<i32> = 2..=50;

settings_table! {
    /// `[grab]` table of a profile.
    GrabSettings {
        /// Raises grab strength to [`GrabSettings::strength`]; host only.
        high_strength: bool = false,
        /// Grab strength used by `high_strength`, within [`GRAB_STRENGTH_RANGE`]. The game starts at 1 and each strength upgrade adds 0.2.
        strength: i32 = 20,
        unlimited_range: bool = false,
        no_overcharge: bool = false,
    }
}

settings_table! {
    /// `[upgrades]` table of a profile: automatic use of purchased upgrades, per upgrade type.
    UpgradeSettings {
        auto_use: bool = false,
        rest: bool = false,
        jump: bool = false,
        range: bool = false,
        sprint_speed: bool = false,
        stamina: bool = false,
        strength: bool = false,
        launch: bool = false,
        wings: bool = false,
        health: bool = false,
        players_count: bool = false,
        climb: bool = false,
        head_battery: bool = false,
    }
}

impl UpgradeSettings {
    /// Per-type flags in the order of [`crate::game::state::UpgradeKind::ALL`].
    pub(crate) fn flags_mut(&mut self) -> [&mut bool; 12] {
        [
            &mut self.rest,
            &mut self.jump,
            &mut self.range,
            &mut self.sprint_speed,
            &mut self.stamina,
            &mut self.strength,
            &mut self.launch,
            &mut self.wings,
            &mut self.health,
            &mut self.players_count,
            &mut self.climb,
            &mut self.head_battery,
        ]
    }

    /// Whether upgrade type `index` (see [`UpgradeSettings::flags_mut`]) is used automatically.
    pub(crate) fn is_auto(mut self, index: usize) -> bool {
        self.auto_use && self.flags_mut().get(index).is_some_and(|flag| **flag)
    }
}

settings_table! {
    /// `[vision]` table of a profile.
    VisionSettings {
        /// Extends the far clip plane and disables post-processing effects.
        improve: bool = false,
        /// Minimum field of view in degrees, 60..=140; 60 keeps the game value.
        fov: i32 = 60,
        third_person: bool = false,
        /// Keeps the dead head battery full.
        head_max_battery: bool = false,
    }
}

settings_table! {
    /// `[flashlight]` table of a profile.
    FlashlightSettings {
        /// Intensity in tenths of the value computed by the game, 10..=20.
        intensity: i32 = 10,
        /// Spot angle in degrees, 60..=120.
        angle: i32 = 60,
        allow_in_crouch: bool = false,
    }
}

settings_table! {
    /// `[enemies]` table of a profile.
    EnemySettings {
        /// Lets players hold enemies indefinitely; host only.
        no_grab_max_time: bool = false,
        /// Enemies ignore the local player: it is added to the list of players hidden from enemy vision; host only.
        no_aggro: bool = false,
        esp_mode: EspMode = EspMode::Off,
    }
}

settings_table! {
    /// `[players]` table of a profile.
    PlayerSettings {
        esp_mode: EspMode = EspMode::Off,
    }
}

settings_table! {
    /// `[valuables]` table of a profile.
    ValuableSettings {
        esp_mode: EspMode = EspMode::Off,
        /// Maximum ESP distance in meters, 5..=500; applies to every ESP mode.
        esp_distance: i32 = 50,
        /// Valuables take no damage; host only.
        unbreakable: bool = false,
    }
}

settings_table! {
    /// `[extraction]` table of a profile.
    ExtractionSettings {
        esp: bool = false,
        /// Prevents extraction points from completing; host only.
        freeze: bool = false,
        /// Outlines the floor area of the active extraction point that valuables are packed onto.
        show_pack_zone: bool = false,
    }
}

settings_table! {
    /// `[items]` table of a profile.
    ItemSettings {
        /// Keeps held weapons fully charged; host only.
        inf_battery: bool = false,
        laser: bool = false,
        /// How items lying in the level are shown through walls.
        esp_mode: EspMode = EspMode::Off,
        /// Maximum item ESP distance in meters, 5..=500.
        esp_distance: i32 = 50,
        /// Share of the price a shop discount takes, in percent, see [`DISCOUNT_PERCENT_RANGE`].
        discount_percent: i32 = 50,
        /// Takes a random share in the shop keeper's range instead of `discount_percent`.
        discount_random: bool = false,
        /// Adds a fourth inventory slot, used with [`AppSettings::extra_slot_key`].
        extra_slot: bool = false,
    }
}

/// Valid shop discount in percent of the price.
pub(crate) const DISCOUNT_PERCENT_RANGE: std::ops::RangeInclusive<i32> = 1..=95;

/// Corner of the screen the radar is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RadarCorner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

impl RadarCorner {
    pub(crate) const ALL: [RadarCorner; 4] = [
        RadarCorner::TopLeft,
        RadarCorner::TopRight,
        RadarCorner::BottomLeft,
        RadarCorner::BottomRight,
    ];
}

/// Valid radar range in meters: the distance from the center to the edge.
pub(crate) const RADAR_RANGE: std::ops::RangeInclusive<i32> = 10..=150;
/// Valid radar size in pixels.
pub(crate) const RADAR_SIZE: std::ops::RangeInclusive<i32> = 120..=600;

settings_table! {
    /// `[radar]` table of a profile.
    RadarSettings {
        enabled: bool = false,
        /// Draws the level plan of the current floor, read from the game's map.
        show_map: bool = true,
        show_enemies: bool = true,
        show_players: bool = true,
        show_valuables: bool = false,
        show_items: bool = false,
        /// Heads of dead players.
        show_heads: bool = true,
        /// Turns the radar with the view, so that up is where the player looks; otherwise north stays up.
        rotate: bool = true,
        /// Distance from the center to the edge in meters, see [`RADAR_RANGE`].
        range: i32 = 40,
        /// Side of the radar in pixels, see [`RADAR_SIZE`].
        size: i32 = 260,
        corner: RadarCorner = RadarCorner::TopRight,
    }
}

settings_table! {
    /// `[truck]` table of a profile.
    TruckSettings {
        esp: bool = false,
    }
}

settings_table! {
    /// `[aimbot]` table of a profile. The custom target order is stored next to it, see [`aim_priority`].
    AimbotSettings {
        enabled: bool = false,
        mode: AimMode = AimMode::Camera,
        /// Full angle of the cone around the crosshair that enemies must be inside, in degrees.
        fov: i32 = 30,
        /// Outlines the field of view on screen.
        show_fov: bool = false,
        /// Camera turn smoothing, see [`AIM_SMOOTH_RANGE`]; the weapon mode is smoothed by the game physics.
        smooth: i32 = 4,
        target: AimTarget = AimTarget::Nearest,
        /// Skips enemies that a shot from the muzzle would not reach.
        visible_only: bool = true,
        /// Removes the push of a shot on the weapon (host only) and the camera shake.
        no_recoil: bool = false,
        /// Uses [`AimbotSettings::max_distance`] instead of the range of the held weapon.
        limit_distance: bool = false,
        /// Maximum distance to a target in meters, see [`AIM_DISTANCE_RANGE`]; bullets still fly no farther than the weapon range.
        max_distance: i32 = 50,
    }
}

settings_table! {
    /// `[saves]` table of a profile.
    SaveSettings {
        /// Lifts the game limit of 10 save files when starting a new game.
        unlimited: bool = false,
    }
}

/// Valid range of the lobby size the mod can set; the game caps it further at its Photon limit.
pub(crate) const MAX_PLAYERS_RANGE: std::ops::RangeInclusive<i32> = 2..=20;

settings_table! {
    /// `[lobby]` table of a profile.
    LobbySettings {
        /// Keeps the lobby size at [`LobbySettings::max_players`]: the lobby the host is in, and the next one they create.
        limit_players: bool = false,
        /// Lobby size, see [`MAX_PLAYERS_RANGE`]; the game's default is 6.
        max_players: i32 = 6,
    }
}

settings_table! {
    /// `[cosmetics]` table of a profile.
    CosmeticSettings {
        /// How cosmetic boxes are shown through walls; colored by rarity.
        esp_mode: EspMode = EspMode::Off,
        /// Gives every level the most box spawn attempts; must be enabled before entering a level.
        remove_limit: bool = false,
        /// How cosmetic boxes spawn in a level; applied when the level is generated, host only.
        box_spawn: BoxSpawn = BoxSpawn::Normal,
    }
}

/// Feature toggles saved in profiles.
///
/// Missing tables and keys take their default values, and unknown keys are ignored, so profiles stay readable when features are added or removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CheatSettings {
    pub(crate) health: HealthSettings,
    pub(crate) movement: MovementSettings,
    pub(crate) grab: GrabSettings,
    pub(crate) upgrades: UpgradeSettings,
    pub(crate) vision: VisionSettings,
    pub(crate) flashlight: FlashlightSettings,
    pub(crate) enemies: EnemySettings,
    pub(crate) players: PlayerSettings,
    pub(crate) valuables: ValuableSettings,
    pub(crate) extraction: ExtractionSettings,
    pub(crate) items: ItemSettings,
    pub(crate) truck: TruckSettings,
    pub(crate) saves: SaveSettings,
    pub(crate) lobby: LobbySettings,
    pub(crate) radar: RadarSettings,
    pub(crate) aimbot: AimbotSettings,
    pub(crate) cosmetics: CosmeticSettings,
}

impl CheatSettings {
    /// Values used on first launch and by "Reset to defaults".
    pub(crate) const DEFAULT: Self = Self {
        health: HealthSettings::DEFAULT,
        movement: MovementSettings::DEFAULT,
        grab: GrabSettings::DEFAULT,
        upgrades: UpgradeSettings::DEFAULT,
        vision: VisionSettings::DEFAULT,
        flashlight: FlashlightSettings::DEFAULT,
        enemies: EnemySettings::DEFAULT,
        players: PlayerSettings::DEFAULT,
        valuables: ValuableSettings::DEFAULT,
        extraction: ExtractionSettings::DEFAULT,
        items: ItemSettings::DEFAULT,
        truck: TruckSettings::DEFAULT,
        saves: SaveSettings::DEFAULT,
        lobby: LobbySettings::DEFAULT,
        radar: RadarSettings::DEFAULT,
        aimbot: AimbotSettings::DEFAULT,
        cosmetics: CosmeticSettings::DEFAULT,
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
        self.vision.fov = self.vision.fov.clamp(60, 140);
        self.valuables.esp_distance = self.valuables.esp_distance.clamp(5, 500);
        self.items.esp_distance = self.items.esp_distance.clamp(5, 500);
        self.items.discount_percent = self.items.discount_percent.clamp(
            *DISCOUNT_PERCENT_RANGE.start(),
            *DISCOUNT_PERCENT_RANGE.end(),
        );
        self.radar.range = self
            .radar
            .range
            .clamp(*RADAR_RANGE.start(), *RADAR_RANGE.end());
        self.radar.size = self
            .radar
            .size
            .clamp(*RADAR_SIZE.start(), *RADAR_SIZE.end());
        self.grab.strength = self
            .grab
            .strength
            .clamp(*GRAB_STRENGTH_RANGE.start(), *GRAB_STRENGTH_RANGE.end());
        self.aimbot.fov = self
            .aimbot
            .fov
            .clamp(*AIM_FOV_RANGE.start(), *AIM_FOV_RANGE.end());
        self.aimbot.smooth = self
            .aimbot
            .smooth
            .clamp(*AIM_SMOOTH_RANGE.start(), *AIM_SMOOTH_RANGE.end());
        self.aimbot.max_distance = self
            .aimbot
            .max_distance
            .clamp(*AIM_DISTANCE_RANGE.start(), *AIM_DISTANCE_RANGE.end());
        self.lobby.max_players = self
            .lobby
            .max_players
            .clamp(*MAX_PLAYERS_RANGE.start(), *MAX_PLAYERS_RANGE.end());
        self
    }

    /// Turns off features that only work for the host.
    #[must_use]
    pub(crate) fn without_host_only(mut self) -> Self {
        self.enemies.no_grab_max_time = false;
        self.enemies.no_aggro = false;
        self.valuables.unbreakable = false;
        self.grab.high_strength = false;
        self.items.inf_battery = false;
        self.cosmetics.box_spawn = BoxSpawn::Normal;
        if self.aimbot.mode.host_only() {
            self.aimbot.mode = AimMode::Camera;
        }
        self
    }
}

/// `VK_OEM_3`, the `~` key on US layouts.
pub(crate) const DEFAULT_MENU_KEY: i32 = 0xC0;
/// The `4` key of the top row, next to the game's keys `1`-`3` of the other inventory slots.
pub(crate) const DEFAULT_EXTRA_SLOT_KEY: i32 = 0x34;

/// Hotkey flag: Ctrl must be held. A hotkey is one integer: the virtual-key code in the low byte, plus these flags.
///
/// The encoding keeps plain key codes valid, so settings written before modifiers existed still load.
pub(crate) const HOTKEY_CTRL: i32 = 0x100;
/// Hotkey flag: Shift must be held.
pub(crate) const HOTKEY_SHIFT: i32 = 0x200;
/// Hotkey flag: Alt must be held.
pub(crate) const HOTKEY_ALT: i32 = 0x400;
/// Bits of a hotkey that hold the virtual-key code.
const HOTKEY_KEY_MASK: i32 = 0xFF;

/// Returns the virtual-key code of a hotkey, without modifier flags.
#[must_use]
pub(crate) fn hotkey_key(hotkey: i32) -> i32 {
    hotkey & HOTKEY_KEY_MASK
}

/// Whether `hotkey` is a key code in 1..=254 with only known modifier flags.
#[must_use]
pub(crate) fn is_valid_hotkey(hotkey: i32) -> bool {
    let known = HOTKEY_KEY_MASK | HOTKEY_CTRL | HOTKEY_SHIFT | HOTKEY_ALT;
    (1..=0xFE).contains(&hotkey_key(hotkey)) && hotkey & !known == 0
}

settings_table! {
    /// RGBA colors of ESP markers.
    EspColors {
        enemies: [f32; 4] = [1.0, 0.0, 0.0, 1.0],
        players: [f32; 4] = [0.0, 1.0, 0.0, 1.0],
        valuables: [f32; 4] = [1.0, 1.0, 0.0, 1.0],
        extraction_active: [f32; 4] = [0.0, 1.0, 0.0, 1.0],
        extraction_inactive: [f32; 4] = [1.0, 0.0, 0.0, 1.0],
        truck: [f32; 4] = [0.0, 1.0, 0.0, 1.0],
        items: [f32; 4] = [0.3, 0.8, 1.0, 1.0],
        /// Heads of dead players.
        heads: [f32; 4] = [84.0 / 255.0, 84.0 / 255.0, 84.0 / 255.0, 1.0],
    }
}

impl EspColors {
    /// Clamps every channel to `0.0..=1.0`.
    #[must_use]
    fn clamped(mut self) -> Self {
        for color in [
            &mut self.enemies,
            &mut self.players,
            &mut self.valuables,
            &mut self.extraction_active,
            &mut self.extraction_inactive,
            &mut self.truck,
            &mut self.items,
            &mut self.heads,
        ] {
            for channel in color.iter_mut() {
                *channel = channel.clamp(0.0, 1.0);
            }
        }
        self
    }
}

/// Allowed ESP text sizes in pixels.
pub(crate) const ESP_TEXT_SIZE_RANGE: std::ops::RangeInclusive<f32> = 8.0..=32.0;

settings_table! {
    /// ESP text sizes in pixels, 8..=32.
    EspTextSizes {
        enemies: f32 = 14.0,
        players: f32 = 14.0,
        valuables: f32 = 13.0,
        /// Cosmetic boxes.
        boxes: f32 = 13.0,
        items: f32 = 13.0,
    }
}

impl EspTextSizes {
    /// Clamps every size to [`ESP_TEXT_SIZE_RANGE`]; a non-finite value falls back to the default.
    #[must_use]
    fn clamped(mut self) -> Self {
        let defaults = Self::DEFAULT;
        for (size, default) in [
            (&mut self.enemies, defaults.enemies),
            (&mut self.players, defaults.players),
            (&mut self.valuables, defaults.valuables),
            (&mut self.boxes, defaults.boxes),
            (&mut self.items, defaults.items),
        ] {
            *size = if size.is_finite() {
                size.clamp(*ESP_TEXT_SIZE_RANGE.start(), *ESP_TEXT_SIZE_RANGE.end())
            } else {
                default
            };
        }
        self
    }
}

settings_table! {
    /// Preferences that are not part of profiles: stored in the global settings file.
    AppSettings {
        /// Hotkey that opens and closes the menu: a key code with optional [`HOTKEY_CTRL`]-style flags.
        menu_key: i32 = DEFAULT_MENU_KEY,
        language: Language = Language::English,
        /// Darkens the screen behind the open menu.
        darken_background: bool = false,
        /// Escape closes the open menu; it never opens it.
        close_on_escape: bool = true,
        /// Hotkey that toggles "freeze extraction"; `0` means none. Never equal to `menu_key`.
        freeze_extraction_key: i32 = 0,
        /// Hotkey that toggles the free camera; `0` means none. Never equal to `menu_key` or `freeze_extraction_key`.
        freecam_key: i32 = 0,
        /// Key that must be held for the aimbot to aim; `0` means it aims whenever a ranged weapon is held. May be a mouse button other than the left one.
        aimbot_key: i32 = 0,
        /// Hotkey that toggles the game's cinematic mode; `0` means none.
        cinematic_key: i32 = 0,
        /// Hotkey that discounts the held or last held shop item; `0` means none.
        discount_key: i32 = 0,
        /// Hotkey of the fourth inventory slot, see [`ItemSettings::extra_slot`]; `0` means none.
        extra_slot_key: i32 = DEFAULT_EXTRA_SLOT_KEY,
        esp_colors: EspColors = EspColors::DEFAULT,
        esp_text_sizes: EspTextSizes = EspTextSizes::DEFAULT,
        /// Position and size of the menu window, saved when the user moves or resizes it; `None` uses the default layout.
        menu_window: Option<WindowLayout> = None,
    }
}

/// Position and size of a window in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct WindowLayout {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

impl WindowLayout {
    /// Smallest window side kept from a saved layout, in pixels.
    pub(crate) const MIN_SIDE: f32 = 200.0;

    /// Whether every value is finite and the window is not smaller than [`WindowLayout::MIN_SIDE`].
    #[must_use]
    pub(crate) fn is_valid(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
            && self.width >= Self::MIN_SIDE
            && self.height >= Self::MIN_SIDE
    }

    /// The layout moved and shrunk to fit a `display` of `[width, height]` pixels, so a window saved on a larger screen stays reachable.
    #[must_use]
    pub(crate) fn fitted(self, display: [f32; 2]) -> Self {
        let width = self
            .width
            .min(display[0])
            .max(Self::MIN_SIDE.min(display[0]));
        let height = self
            .height
            .min(display[1])
            .max(Self::MIN_SIDE.min(display[1]));
        Self {
            x: self.x.clamp(0.0, (display[0] - width).max(0.0)),
            y: self.y.clamp(0.0, (display[1] - height).max(0.0)),
            width,
            height,
        }
    }
}

impl AppSettings {
    /// Replaces invalid values with valid ones.
    ///
    /// An out-of-range toggle hotkey, or one that repeats an earlier hotkey, is removed.
    #[must_use]
    pub(crate) fn validated(mut self) -> Self {
        if !is_valid_hotkey(self.menu_key) {
            self.menu_key = DEFAULT_MENU_KEY;
        }
        let mut taken = vec![self.menu_key];
        for key in [
            &mut self.freeze_extraction_key,
            &mut self.freecam_key,
            &mut self.aimbot_key,
            &mut self.cinematic_key,
            &mut self.discount_key,
            &mut self.extra_slot_key,
        ] {
            if !is_valid_hotkey(*key) || taken.contains(key) {
                *key = 0;
            } else {
                taken.push(*key);
            }
        }
        self.esp_colors = self.esp_colors.clamped();
        self.esp_text_sizes = self.esp_text_sizes.clamped();
        self.menu_window = self.menu_window.filter(|layout| layout.is_valid());
        self
    }
}

static CHEAT: RwLock<CheatSettings> = RwLock::new(CheatSettings::DEFAULT);
static APP: RwLock<AppSettings> = RwLock::new(AppSettings::DEFAULT);
static AIM_PRIORITY: RwLock<Vec<AimPriority>> = RwLock::new(Vec::new());

/// Whether the menu is open. Written on the window thread, read everywhere.
pub(crate) static MENU_VISIBLE: AtomicBool = AtomicBool::new(false);

/// Set by the render thread when the menu hotkey is pressed; consumed on the window thread, which owns the cursor state.
pub(crate) static MENU_TOGGLE_REQUESTED: AtomicBool = AtomicBool::new(false);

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

/// Replaces the app preferences; invalid values are corrected.
pub(crate) fn set_app(value: AppSettings) {
    *APP.write().unwrap_or_else(PoisonError::into_inner) = value.validated();
}

/// Returns the aimbot's custom target order, first priority first.
///
/// It is part of the profile but lives outside [`CheatSettings`], which is `Copy`.
pub(crate) fn aim_priority() -> Vec<AimPriority> {
    AIM_PRIORITY
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Replaces the aimbot's custom target order; empty names and repeated types are dropped.
pub(crate) fn set_aim_priority(mut value: Vec<AimPriority>) {
    let mut seen = std::collections::HashSet::new();
    value.retain(|entry| !entry.name.is_empty() && seen.insert(entry.name.clone()));
    *AIM_PRIORITY.write().unwrap_or_else(PoisonError::into_inner) = value;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamped_limits_ranges() {
        let mut settings = CheatSettings::DEFAULT;
        settings.movement.walk_mult = 99;
        settings.flashlight.angle = 0;
        settings.vision.fov = 1000;
        settings.valuables.esp_distance = 0;
        settings.grab.strength = 1000;
        let settings = settings.clamped();
        assert_eq!(settings.movement.walk_mult, 5);
        assert_eq!(settings.flashlight.angle, 60);
        assert_eq!(settings.vision.fov, 140);
        assert_eq!(settings.valuables.esp_distance, 5);
        assert_eq!(settings.grab.strength, *GRAB_STRENGTH_RANGE.end());
    }

    #[test]
    fn validated_fixes_key_and_colors() {
        let mut app = AppSettings::DEFAULT;
        // An unknown flag bit makes the hotkey invalid.
        app.menu_key = 0x10C0;
        app.language = Language::Russian;
        app.esp_colors.truck = [2.0, -1.0, 0.5, 1.0];
        let app = app.validated();
        assert_eq!(app.menu_key, DEFAULT_MENU_KEY);
        assert_eq!(app.language, Language::Russian);
        assert_eq!(app.esp_colors.truck, [1.0, 0.0, 0.5, 1.0]);
    }

    #[test]
    fn validated_clamps_text_sizes() {
        let mut app = AppSettings::DEFAULT;
        app.esp_text_sizes.enemies = 100.0;
        app.esp_text_sizes.players = f32::NAN;
        app.esp_text_sizes.valuables = 1.0;
        let sizes = app.validated().esp_text_sizes;
        assert_eq!(sizes.enemies, 32.0);
        assert_eq!(sizes.players, EspTextSizes::DEFAULT.players);
        assert_eq!(sizes.valuables, 8.0);
    }

    #[test]
    fn validated_drops_invalid_freeze_hotkey() {
        let mut app = AppSettings::DEFAULT;
        app.freeze_extraction_key = 0x46;
        assert_eq!(app.validated().freeze_extraction_key, 0x46);
        app.freeze_extraction_key = app.menu_key;
        assert_eq!(app.validated().freeze_extraction_key, 0);
        app.freeze_extraction_key = 0x1FF;
        assert_eq!(app.validated().freeze_extraction_key, 0);
    }

    #[test]
    fn window_layout_fits_a_smaller_screen() {
        let layout = WindowLayout {
            x: 2400.0,
            y: 1300.0,
            width: 900.0,
            height: 700.0,
        };
        let fitted = layout.fitted([1920.0, 1080.0]);
        assert_eq!(
            fitted,
            WindowLayout {
                x: 1020.0,
                y: 380.0,
                width: 900.0,
                height: 700.0,
            }
        );
        let huge = WindowLayout {
            x: -50.0,
            y: 0.0,
            width: 5000.0,
            height: 5000.0,
        };
        let fitted = huge.fitted([1280.0, 720.0]);
        assert_eq!(
            (fitted.x, fitted.width, fitted.height),
            (0.0, 1280.0, 720.0)
        );
        assert!(
            !WindowLayout {
                width: f32::NAN,
                ..layout
            }
            .is_valid()
        );
    }

    #[test]
    fn validated_drops_repeated_freecam_hotkey() {
        let mut app = AppSettings::DEFAULT;
        app.freeze_extraction_key = 0x46;
        app.freecam_key = 0x47;
        assert_eq!(app.validated().freecam_key, 0x47);
        app.freecam_key = 0x46;
        let app = app.validated();
        assert_eq!((app.freeze_extraction_key, app.freecam_key), (0x46, 0));
    }

    #[test]
    fn extra_slot_key_defaults_to_four_and_yields_to_earlier_hotkeys() {
        assert_eq!(
            AppSettings::DEFAULT.validated().extra_slot_key,
            DEFAULT_EXTRA_SLOT_KEY
        );
        let mut app = AppSettings::DEFAULT;
        app.discount_key = DEFAULT_EXTRA_SLOT_KEY;
        let app = app.validated();
        assert_eq!(
            (app.discount_key, app.extra_slot_key),
            (DEFAULT_EXTRA_SLOT_KEY, 0)
        );
    }

    #[test]
    fn hotkeys_carry_modifier_flags() {
        let combo = 0x46 | HOTKEY_CTRL | HOTKEY_SHIFT;
        assert!(is_valid_hotkey(combo) && is_valid_hotkey(0x46 | HOTKEY_ALT));
        assert_eq!(hotkey_key(combo), 0x46);
        assert!(
            !is_valid_hotkey(HOTKEY_CTRL),
            "a modifier alone is not a hotkey"
        );
        assert!(!is_valid_hotkey(0x46 | 0x800), "unknown flag");

        // The same key with different modifiers is a different hotkey.
        let mut app = AppSettings::DEFAULT;
        app.freeze_extraction_key = 0x46;
        app.freecam_key = 0x46 | HOTKEY_CTRL;
        let app = app.validated();
        assert_eq!(app.freecam_key, 0x46 | HOTKEY_CTRL);
    }

    #[test]
    fn esp_modes_combine_parts() {
        assert!(!EspMode::Off.markers() && !EspMode::Off.xray());
        assert!(EspMode::Text.text() && !EspMode::Text.boxed());
        assert!(EspMode::TextBox.text() && EspMode::TextBox.boxed());
        assert!(EspMode::XRay.xray() && EspMode::XRay.bar() && EspMode::XRay.markers());
        assert!(EspMode::Box.bar() && !EspMode::Text.bar());
        assert!(EspMode::TextXRay.text() && EspMode::TextXRay.xray() && !EspMode::TextXRay.boxed());
    }

    #[test]
    fn upgrade_auto_use_requires_master_switch() {
        let mut upgrades = UpgradeSettings::DEFAULT;
        upgrades.jump = true;
        assert!(!upgrades.is_auto(1));
        upgrades.auto_use = true;
        assert!(upgrades.is_auto(1));
        assert!(!upgrades.is_auto(0));
        assert!(!upgrades.is_auto(99));
    }

    #[test]
    fn host_only_features_are_cleared() {
        let mut settings = CheatSettings::DEFAULT;
        settings.grab.high_strength = true;
        settings.items.inf_battery = true;
        settings.enemies.no_aggro = true;
        settings.cosmetics.box_spawn = BoxSpawn::AllRarities;
        settings.health.godmode = true;
        let settings = settings.without_host_only();
        assert!(!settings.grab.high_strength && !settings.items.inf_battery);
        assert!(!settings.enemies.no_aggro);
        assert_eq!(settings.cosmetics.box_spawn, BoxSpawn::Normal);
        assert!(settings.health.godmode);
    }
}
