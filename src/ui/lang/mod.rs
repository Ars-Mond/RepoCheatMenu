//! Interface strings in every supported language.
//!
//! Each language lives in its own file named by its ISO 639-1 code ([`en`], [`ru`], [`la`], [`sr`], [`fi`], [`de`], [`pt`], [`zh`], [`ja`], [`ko`]) as a [`Translation`] constant compiled into the DLL, so nothing is read from disk.
//! A missing or misspelled string in a language file is a compile error, because every [`Translation`] field must be set.
//!
//! To add a language: add a variant to [`Language`], copy `en.rs` to a new file with the translated strings, declare the module below and map the variant in [`translation`].
//! The interface font covers Latin, Latin-1 and Cyrillic; Chinese, Japanese and Korean characters come from a second font that `build.rs` cuts down to the characters these files use, and that only rasterizes them (see [`wide_characters`]).
//! Any other character renders as `?`.

mod de;
mod en;
mod fi;
mod ja;
mod ko;
mod la;
mod pt;
mod ru;
mod sr;
mod zh;

use crate::settings::Language;

/// Declares [`Text`], the matching [`Translation`] fields and [`Text::get`] from a `Key => field` list.
macro_rules! texts {
    ($( $key:ident => $field:ident, )*) => {
        /// Identifier of a translatable interface string.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Text {
            $( $key, )*
        }

        /// Every interface string of one language, one field per [`Text`] key.
        pub(super) struct Translation {
            $( $field: &'static str, )*
        }

        impl Text {
            /// Every key.
            const ALL: &'static [Text] = &[$( Text::$key, )*];

            /// Returns the string in `lang`.
            pub(crate) fn get(self, lang: Language) -> &'static str {
                let translation = translation(lang);
                match self {
                    $( Text::$key => translation.$field, )*
                }
            }
        }
    };
}

/// Returns the strings of `lang`.
fn translation(lang: Language) -> &'static Translation {
    match lang {
        Language::English => &en::TEXTS,
        Language::Russian => &ru::TEXTS,
        Language::Latin => &la::TEXTS,
        Language::Serbian => &sr::TEXTS,
        Language::Finnish => &fi::TEXTS,
        Language::German => &de::TEXTS,
        Language::Portuguese => &pt::TEXTS,
        Language::Chinese => &zh::TEXTS,
        Language::Japanese => &ja::TEXTS,
        Language::Korean => &ko::TEXTS,
    }
}

/// Whether the interface font itself has a glyph for `c`: the ranges of `FontGlyphRanges::cyrillic`, which also cover Latin and Latin-1. `build.rs` has a copy that must stay equal.
pub(super) fn in_base_font(c: char) -> bool {
    matches!(c, '\u{20}'..='\u{FF}' | '\u{400}'..='\u{52F}' | '\u{2DE0}'..='\u{2DFF}' | '\u{A640}'..='\u{A69F}')
}

/// Every character of every string and language name that the interface font lacks, sorted and without repeats.
///
/// The CJK font is rasterized for exactly these characters, which keeps the font atlas small although the font file holds tens of thousands of glyphs.
pub(super) fn wide_characters() -> Vec<char> {
    let strings = Language::ALL.iter().flat_map(|&lang| {
        Text::ALL
            .iter()
            .map(move |text| text.get(lang))
            .chain(std::iter::once(lang.native_name()))
    });
    let mut chars: Vec<char> = strings
        .flat_map(str::chars)
        .filter(|&c| !in_base_font(c))
        .collect();
    chars.sort_unstable();
    chars.dedup();
    chars
}

texts! {
    TabStats => tab_stats,
    TabEntities => tab_entities,
    TabVision => tab_vision,
    TabValuables => tab_valuables,
    TabItems => tab_items,
    TabLevel => tab_level,
    TabMisc => tab_misc,
    TabCosmetics => tab_cosmetics,
    TabSettings => tab_settings,

    Health => health,
    Godmode => godmode,
    HealToMax => heal_to_max,
    CurrentHealth => current_health,
    NotInGame => not_in_game,

    Movement => movement,
    InfiniteStamina => infinite_stamina,
    Default => default,
    WalkingSpeed => walking_speed,
    RunningSpeed => running_speed,
    CrouchingSpeed => crouching_speed,
    InfiniteJumps => infinite_jumps,
    DontTumble => dont_tumble,
    DontTumbleHint => dont_tumble_hint,

    Grab => grab,
    HighStrength => high_strength,
    GrabStrength => grab_strength,
    GrabStrengthHint => grab_strength_hint,
    AvailableIfHost => available_if_host,
    HostOnly => host_only,
    UnlimitedRange => unlimited_range,
    NoOvercharge => no_overcharge,

    Powerups => powerups,
    AutoApplyUpgrades => auto_apply_upgrades,
    ChooseUpgrades => choose_upgrades,
    ManualApplication => manual_application,
    NothingAvailable => nothing_available,
    CrouchRest => crouch_rest,
    ExtraJump => extra_jump,
    Range => range,
    SprintSpeed => sprint_speed,
    Stamina => stamina,
    Strength => strength,
    Launch => launch,
    Wings => wings,
    HealthUpgrade => health_upgrade,
    PlayersCount => players_count,
    Climb => climb,
    UpgradeLevels => upgrade_levels,
    ThrowStrength => throw_strength,
    UpgradeStepHint => upgrade_step_hint,
    HeadBattery => head_battery,
    Unknown => unknown,

    HealthPacks => health_packs,
    ApplyAidKit => apply_aid_kit,
    Small => small,
    Medium => medium,
    Large => large,

    Enemies => enemies,
    Spawn => spawn,
    KillAllEnemies => kill_all_enemies,
    NoAggro => no_aggro,
    NoGrabLimit => no_grab_limit,
    DisplayThroughWalls => display_through_walls,

    Players => players,
    Esp => esp,
    EspOff => esp_off,
    EspLabel => esp_label,
    EspBox => esp_box,
    EspLabelBox => esp_label_box,
    EspXRay => esp_xray,
    EspLabelXRay => esp_label_xray,
    Tumble => tumble,
    Kill => kill,
    Revive => revive,
    VoiceChat => voice_chat,
    Alive => alive,
    Dead => dead,

    View => view,
    BetterVision => better_vision,
    ThirdPerson => third_person,
    FieldOfView => field_of_view,
    Freecam => freecam,
    FreecamEnable => freecam_enable,
    FreecamSmoothing => freecam_smoothing,
    FreecamSpeed => freecam_speed,
    FreecamControls => freecam_controls,
    Flashlight => flashlight,
    LightIntensity => light_intensity,
    IlluminationAngle => illumination_angle,
    WorksWhileCrouching => works_while_crouching,
    DeadHead => dead_head,
    MaxBatteryHead => max_battery_head,

    Visuals => visuals,
    WithinSelectedDistance => within_selected_distance,
    DisplayDistance => display_distance,
    Meters => meters,
    Value => value,
    NoDamageValuables => no_damage_valuables,
    ChangeValue => change_value,
    ToZero => to_zero,
    ToMax => to_max,
    Extraction => extraction,
    FreezeExtract => freeze_extract,
    ActivateNext => activate_next,
    PackValuables => pack_valuables,
    PackValuablesHint => pack_valuables_hint,
    ShowPackZone => show_pack_zone,
    ShowPackZoneHint => show_pack_zone_hint,
    Packing => packing,
    Packed => packed,
    PackNoPoint => pack_no_point,
    SpawnHeader => spawn_header,
    StartingValue => starting_value,
    ValueHint => value_hint,

    Guns => guns,
    MaxBatteryGun => max_battery_gun,
    LaserCrosshair => laser_crosshair,

    General => general,
    LevelsCompleted => levels_completed,
    NextLevel => next_level,
    RevealMap => reveal_map,
    RevealMapHint => reveal_map_hint,
    MapFilter => map_filter,
    MapFilterHint => map_filter_hint,

    Truck => truck,
    TeleportTruck => teleport_truck,
    Saves => saves,
    UnlimitedSaves => unlimited_saves,
    UnlimitedSavesHint => unlimited_saves_hint,
    Cinematic => cinematic,
    CinematicHint => cinematic_hint,
    CinematicHotkeyHint => cinematic_hotkey_hint,
    Lobby => lobby,
    CurrentMaxPlayers => current_max_players,
    LimitPlayers => limit_players,
    LimitPlayersHint => limit_players_hint,
    MaxPlayers => max_players,
    PhotonPlayerLimit => photon_player_limit,
    TabAimbot => tab_aimbot,
    Aimbot => aimbot,
    AimbotEnable => aimbot_enable,
    AimbotEnableHint => aimbot_enable_hint,
    AimKey => aim_key,
    AimKeyHint => aim_key_hint,
    AimMode => aim_mode,
    AimModeHint => aim_mode_hint,
    AimModeCamera => aim_mode_camera,
    AimModeWeapon => aim_mode_weapon,
    AimModeRotate => aim_mode_rotate,
    GunRange => gun_range,
    GunRangeHint => gun_range_hint,
    LimitDistance => limit_distance,
    LimitDistanceHint => limit_distance_hint,
    MaxDistance => max_distance,
    BeyondGunRange => beyond_gun_range,
    AimTargetLabel => aim_target_label,
    AimTargetHint => aim_target_hint,
    TargetNearest => target_nearest,
    TargetMostHealth => target_most_health,
    TargetCustom => target_custom,
    AimFov => aim_fov,
    AimFovHint => aim_fov_hint,
    ShowAimFov => show_aim_fov,
    AimSmooth => aim_smooth,
    AimSmoothHint => aim_smooth_hint,
    AimVisibleOnly => aim_visible_only,
    AimVisibleOnlyHint => aim_visible_only_hint,
    NoRecoil => no_recoil,
    NoRecoilHint => no_recoil_hint,
    AimOrder => aim_order,
    AimOrderHint => aim_order_hint,
    EnemyTypes => enemy_types,
    AimQueue => aim_queue,
    AimTypesEmpty => aim_types_empty,
    AimAdd => aim_add,
    AimRemove => aim_remove,
    AimUp => aim_up,
    AimDown => aim_down,
    Cosmetics => cosmetics,
    UnlockAll => unlock_all,
    ResetCosmetic => reset_cosmetic,
    RemoveCosmeticLimit => remove_cosmetic_limit,
    RemoveCosmeticLimitHint => remove_cosmetic_limit_hint,
    CosmeticBoxes => cosmetic_boxes,
    BoxesCounted => boxes_counted,
    BoxesNoLimit => boxes_no_limit,
    BoxGameLimit => box_game_limit,
    BoxLimitHint => box_limit_hint,
    BoxCooldown => box_cooldown,
    BoxCooldownHint => box_cooldown_hint,
    BoxSpawn => box_spawn,
    BoxSpawnNormal => box_spawn_normal,
    BoxSpawnAtLeastOne => box_spawn_at_least_one,
    BoxSpawnAllRarities => box_spawn_all_rarities,
    BoxSpawnHint => box_spawn_hint,
    BoxEspHint => box_esp_hint,
    TeleportFarthestBox => teleport_farthest_box,
    CosmeticBox => cosmetic_box,
    RarityCommon => rarity_common,
    RarityUncommon => rarity_uncommon,
    RarityRare => rarity_rare,
    RarityUltraRare => rarity_ultra_rare,
    Tokens => tokens,
    TokensHint => tokens_hint,
    Rarity => rarity,
    TokenCount => token_count,
    AddTokens => add_tokens,
    RemoveLastToken => remove_last_token,
    Skins => skins,
    UnlockedCount => unlocked_count,
    SearchHint => search_hint,
    AllRarities => all_rarities,
    OnlyLocked => only_locked,
    HideUnfinished => hide_unfinished,
    UnfinishedHint => unfinished_hint,
    UnlockedMark => unlocked_mark,
    SelectShown => select_shown,
    ClearSelection => clear_selection,
    UnlockSelected => unlock_selected,
    Backup => backup,
    BackupCreate => backup_create,
    OpenBackupFolder => open_backup_folder,
    Restore => restore,
    RestoreHint => restore_hint,
    BackupCreated => backup_created,
    BackupRestored => backup_restored,
    PreviousSavedAs => previous_saved_as,
    CosmeticsNotLoaded => cosmetics_not_loaded,
    Currency => currency,
    Current => current,
    Set => set,
    CurrencyHint => currency_hint,

    SettingsHeader => settings_header,
    Language => language,
    MenuHotkey => menu_hotkey,
    PressAnyKey => press_any_key,
    NoHotkey => no_hotkey,
    FreezeHotkeyHint => freeze_hotkey_hint,
    FreecamHotkeyHint => freecam_hotkey_hint,
    ClearHotkey => clear_hotkey,
    DarkenBackground => darken_background,
    CloseOnEscape => close_on_escape,
    ResetWindow => reset_window,
    ResetWindowHint => reset_window_hint,
    EspColors => esp_colors,
    ColorEnemies => color_enemies,
    ColorPlayers => color_players,
    ColorValuables => color_valuables,
    ColorExtractionActive => color_extraction_active,
    ColorExtractionInactive => color_extraction_inactive,
    ColorTruck => color_truck,
    DiscountHeader => discount_header,
    DiscountHeld => discount_held,
    DiscountLast => discount_last,
    DiscountNone => discount_none,
    DiscountRandom => discount_random,
    DiscountPercent => discount_percent,
    DiscountButton => discount_button,
    DiscountHint => discount_hint,
    DiscountHotkeyHint => discount_hotkey_hint,
    InventoryHeader => inventory_header,
    ExtraSlot => extra_slot,
    ExtraSlotHint => extra_slot_hint,
    ExtraSlotHotkeyHint => extra_slot_hotkey_hint,
    ItemEspHint => item_esp_hint,
    Radar => radar,
    RadarEnable => radar_enable,
    RadarHint => radar_hint,
    RadarMap => radar_map,
    RadarMapHint => radar_map_hint,
    RadarRotate => radar_rotate,
    RadarEnemies => radar_enemies,
    RadarPlayers => radar_players,
    RadarHeads => radar_heads,
    RadarValuables => radar_valuables,
    RadarItems => radar_items,
    RadarRange => radar_range,
    RadarSize => radar_size,
    RadarCornerLabel => radar_corner_label,
    CornerTopLeft => corner_top_left,
    CornerTopRight => corner_top_right,
    CornerBottomLeft => corner_bottom_left,
    CornerBottomRight => corner_bottom_right,
    ColorItems => color_items,
    ColorHeads => color_heads,
    ColorBoxes => color_boxes,
    LabelSize => label_size,
    ResetColors => reset_colors,

    Profile => profile,
    SaveAs => save_as,
    ProfileNameHint => profile_name_hint,
    Load => load,
    Save => save,
    Delete => delete,
    ResetDefaults => reset_defaults,
    DefaultHint => default_hint,
    InvalidProfileName => invalid_profile_name,
    Saved => saved,
    Loaded => loaded,
    Deleted => deleted,
    Failed => failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_translated() {
        for &text in Text::ALL {
            for lang in Language::ALL {
                assert!(!text.get(lang).is_empty(), "{text:?} is empty in {lang:?}");
            }
        }
        assert_ne!(
            Text::Godmode.get(Language::English),
            Text::Godmode.get(Language::Russian)
        );
    }

    /// Blocks the CJK font is used for: CJK punctuation, hiragana and katakana, ideographs, Hangul syllables and fullwidth forms.
    fn in_cjk_font(c: char) -> bool {
        matches!(c, '\u{3000}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{FF00}'..='\u{FFEF}')
    }

    /// Characters that render: the interface font, or a CJK block taken from the second font.
    fn in_font(c: char) -> bool {
        in_base_font(c) || in_cjk_font(c)
    }

    #[test]
    fn wide_characters_are_sorted_cjk_only() {
        let chars = wide_characters();
        assert!(chars.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(chars.iter().all(|&c| in_cjk_font(c)));
        assert!(chars.contains(&'中') && chars.contains(&'한'));
    }

    #[test]
    fn every_string_renders_with_the_embedded_font() {
        for lang in Language::ALL {
            assert!(lang.native_name().chars().all(in_font), "{lang:?} name");
            for &text in Text::ALL {
                let value = text.get(lang);
                assert!(
                    value.chars().all(in_font),
                    "{text:?} in {lang:?} has a character outside the font: {value:?}"
                );
            }
        }
    }
}
