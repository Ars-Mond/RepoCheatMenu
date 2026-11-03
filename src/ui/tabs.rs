//! Contents of the menu tabs. Each tab has two columns of panels, in the order of the original menu.

use hudhook::imgui::{ItemHoveredFlags, Ui};

use super::lang::Text;
use super::{Menu, key_name, save_app_settings};
use crate::config;
use crate::game::state::{
    COSMETIC_RARITIES, Command, GameView, HealthPackKind, UpgradeKind, push_command,
};
use crate::settings::{self, CheatSettings, EspColors, Language};

/// Everything a tab needs to draw itself.
pub(super) struct TabContext<'a> {
    pub(super) ui: &'a Ui,
    pub(super) lang: Language,
    pub(super) view: &'a GameView,
    pub(super) cheat: &'a mut CheatSettings,
}

impl TabContext<'_> {
    fn t(&self, text: Text) -> &'static str {
        text.get(self.lang)
    }

    /// Panel title followed by a separator.
    fn header(&self, text: Text) {
        self.ui.spacing();
        self.ui.text_colored([0.95, 0.75, 0.3, 1.0], self.t(text));
        self.ui.separator();
    }

    /// Shows `hint` as a tooltip of the previous widget, even if it is disabled.
    fn tooltip(&self, hint: Text) {
        if self
            .ui
            .is_item_hovered_with_flags(ItemHoveredFlags::ALLOW_WHEN_DISABLED)
        {
            self.ui.tooltip_text(self.t(hint));
        }
    }

    /// A checkbox that is disabled on clients, with a "host only" tooltip.
    fn host_checkbox(&self, label: Text, value: &mut bool) {
        let client = self.view.is_client;
        {
            let _disabled = self.ui.begin_disabled(client);
            self.ui.checkbox(self.t(label), value);
        }
        self.tooltip(Text::AvailableIfHost);
    }

    /// A button spanning the column width.
    fn wide_button(&self, label: &str, enabled: bool) -> bool {
        let _disabled = self.ui.begin_disabled(!enabled);
        self.ui.button_with_size(label, [-1.0, 0.0])
    }

    /// A button taking half of the column width; call twice with `same_line` between.
    fn half_button(&self, label: &str, enabled: bool) -> bool {
        let width =
            (self.ui.content_region_avail()[0] - self.ui.clone_style().item_spacing[0]) / 2.0;
        let _disabled = self.ui.begin_disabled(!enabled);
        self.ui.button_with_size(label, [width.max(1.0), 0.0])
    }

    /// A combo over `names`; shows `-` when the list is empty. Returns the clamped selection.
    fn combo(&self, id: &str, selected: &mut usize, names: &[String]) {
        let width = self.ui.content_region_avail()[0]
            - self.ui.calc_text_size(self.t(Text::Spawn))[0]
            - self.ui.clone_style().frame_padding[0] * 2.0
            - self.ui.clone_style().item_spacing[0];
        let _width = self.ui.push_item_width(width.max(50.0));
        if names.is_empty() {
            let _disabled = self.ui.begin_disabled(true);
            let mut none = 0;
            self.ui.combo_simple_string(id, &mut none, &["-"]);
            return;
        }
        *selected = (*selected).min(names.len() - 1);
        self.ui.combo_simple_string(id, selected, names);
    }

    fn columns(&self) {
        self.ui.columns(2, "columns", false);
    }

    fn end_columns(&self) {
        self.ui.columns(1, "columns_end", false);
    }
}

/// A 1..=5 speed multiplier slider labelled "Default" or `Nx`.
fn multiplier_slider(ctx: &TabContext<'_>, label: Text, value: &mut i32) {
    let display = if *value <= 1 {
        ctx.t(Text::Default).to_owned()
    } else {
        format!("{value}x")
    };
    ctx.ui
        .slider_config(ctx.t(label), 1, 5)
        .display_format(escape_percent(&display))
        .build(value);
}

/// Escapes `%` so a label can be used as an ImGui format string.
fn escape_percent(text: &str) -> String {
    text.replace('%', "%%")
}

fn upgrade_label(kind: Option<UpgradeKind>) -> Text {
    match kind {
        Some(UpgradeKind::Rest) => Text::CrouchRest,
        Some(UpgradeKind::Jump) => Text::ExtraJump,
        Some(UpgradeKind::Range) => Text::Range,
        Some(UpgradeKind::SprintSpeed) => Text::SprintSpeed,
        Some(UpgradeKind::Stamina) => Text::Stamina,
        Some(UpgradeKind::Strength) => Text::Strength,
        Some(UpgradeKind::Launch) => Text::Launch,
        Some(UpgradeKind::Wings) => Text::Wings,
        Some(UpgradeKind::Health) => Text::HealthUpgrade,
        Some(UpgradeKind::PlayersCount) => Text::PlayersCount,
        Some(UpgradeKind::Climb) => Text::Climb,
        Some(UpgradeKind::HeadBattery) => Text::HeadBattery,
        None => Text::Unknown,
    }
}

fn health_pack_label(kind: Option<HealthPackKind>) -> Text {
    match kind {
        Some(HealthPackKind::Small) => Text::Small,
        Some(HealthPackKind::Medium) => Text::Medium,
        Some(HealthPackKind::Large) => Text::Large,
        None => Text::Unknown,
    }
}

const RARITIES: [Text; COSMETIC_RARITIES] = [
    Text::RarityCommon,
    Text::RarityUncommon,
    Text::RarityRare,
    Text::RarityUltraRare,
];

/// "Stats": health, movement, grab, upgrades and medkits.
pub(super) fn stats(ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    ctx.columns();

    ctx.header(Text::Health);
    ui.checkbox(ctx.t(Text::Godmode), &mut ctx.cheat.health.godmode);
    match ctx.view.local_health.filter(|_| ctx.view.in_game) {
        Some((health, max)) => {
            ui.text(format!("{}: {health} / {max}", ctx.t(Text::CurrentHealth)));
            if ctx.wide_button(ctx.t(Text::HealToMax), health < max) {
                push_command(Command::HealToMax);
            }
        }
        None => {
            ui.text_disabled(ctx.t(Text::NotInGame));
            ctx.wide_button(ctx.t(Text::HealToMax), false);
        }
    }

    ctx.header(Text::Movement);
    ui.checkbox(
        ctx.t(Text::InfiniteStamina),
        &mut ctx.cheat.movement.inf_stamina,
    );
    let mut movement = ctx.cheat.movement;
    multiplier_slider(ctx, Text::WalkingSpeed, &mut movement.walk_mult);
    multiplier_slider(ctx, Text::RunningSpeed, &mut movement.sprint_mult);
    multiplier_slider(ctx, Text::CrouchingSpeed, &mut movement.crouch_mult);
    ctx.cheat.movement = movement;
    ui.checkbox(
        ctx.t(Text::InfiniteJumps),
        &mut ctx.cheat.movement.inf_jumps,
    );
    ui.checkbox(ctx.t(Text::DontTumble), &mut ctx.cheat.movement.no_tumble);
    ctx.tooltip(Text::DontTumbleHint);

    ui.next_column();

    ctx.header(Text::Grab);
    let mut grab = ctx.cheat.grab;
    ctx.host_checkbox(Text::HighStrength, &mut grab.high_strength);
    ui.checkbox(ctx.t(Text::UnlimitedRange), &mut grab.unlimited_range);
    ui.checkbox(ctx.t(Text::NoOvercharge), &mut grab.no_overcharge);
    ctx.cheat.grab = grab;

    ctx.header(Text::Powerups);
    ui.checkbox(
        ctx.t(Text::AutoApplyUpgrades),
        &mut ctx.cheat.upgrades.auto_use,
    );
    ui.same_line();
    if ui.small_button("...###upgrade_types") {
        ui.open_popup("upgrade_types");
    }
    ctx.tooltip(Text::ChooseUpgrades);
    ui.popup("upgrade_types", || {
        let mut upgrades = ctx.cheat.upgrades;
        for (kind, flag) in UpgradeKind::ALL.into_iter().zip(upgrades.flags_mut()) {
            ui.checkbox(ctx.t(upgrade_label(Some(kind))), flag);
        }
        ctx.cheat.upgrades = upgrades;
    });
    ui.text(ctx.t(Text::ManualApplication));
    if ctx.view.upgrades.is_empty() {
        ui.text_disabled(ctx.t(Text::NothingAvailable));
    }
    for (index, upgrade) in ctx.view.upgrades.iter().enumerate() {
        if index % 3 != 0 {
            ui.same_line();
        }
        let _disabled = ui.begin_disabled(upgrade.used);
        if ui.button(format!(
            "{}###upgrade{index}",
            ctx.t(upgrade_label(upgrade.kind))
        )) {
            push_command(Command::ApplyUpgrade(upgrade.id));
        }
    }

    ctx.header(Text::HealthPacks);
    ui.text_disabled(ctx.t(Text::ApplyAidKit));
    if ctx.view.health_packs.is_empty() {
        ui.text_disabled(ctx.t(Text::NothingAvailable));
    }
    let full_health = ctx
        .view
        .local_health
        .is_none_or(|(health, max)| health >= max);
    for (index, pack) in ctx.view.health_packs.iter().enumerate() {
        if index % 3 != 0 {
            ui.same_line();
        }
        let _disabled = ui.begin_disabled(pack.used || full_health);
        if ui.button(format!(
            "{}###pack{index}",
            ctx.t(health_pack_label(pack.kind))
        )) {
            push_command(Command::ApplyHealthPack(pack.id));
        }
    }

    ctx.end_columns();
}

/// "Entities": enemies and players.
pub(super) fn entities(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let view = ctx.view;
    let host_in_game = !view.is_client && view.in_game;
    ctx.columns();

    ctx.header(Text::Enemies);
    ctx.combo("###enemy", &mut menu.selected_enemy, &view.enemy_names);
    ui.same_line();
    {
        let _disabled = ui.begin_disabled(!host_in_game || view.enemy_names.is_empty());
        if ui.button(ctx.t(Text::Spawn)) {
            push_command(Command::SpawnEnemy(menu.selected_enemy));
        }
    }
    ctx.tooltip(Text::AvailableIfHost);
    if ctx.wide_button(ctx.t(Text::KillAllEnemies), host_in_game) {
        push_command(Command::KillAllEnemies);
    }
    ctx.tooltip(Text::HostOnly);
    let mut enemies = ctx.cheat.enemies;
    ctx.host_checkbox(Text::NoGrabLimit, &mut enemies.no_grab_max_time);
    ui.checkbox(ctx.t(Text::DisplayThroughWalls), &mut enemies.esp);
    ctx.cheat.enemies = enemies;

    ui.next_column();

    ctx.header(Text::Players);
    ui.checkbox(
        format!("{}###players_esp", ctx.t(Text::DisplayThroughWalls)),
        &mut ctx.cheat.players.esp,
    );
    ui.checkbox(ctx.t(Text::XrayHighlight), &mut ctx.cheat.players.chams);

    // A selection that left the lobby is dropped.
    let selected = menu
        .selected_player
        .and_then(|id| view.players.iter().find(|p| p.id == id));
    if selected.is_none() {
        menu.selected_player = None;
    }
    let names: Vec<String> = view.players.iter().map(|p| p.name.clone()).collect();
    let mut index = selected
        .and_then(|s| view.players.iter().position(|p| p.id == s.id))
        .unwrap_or(0);
    {
        let _width = ui.push_item_width(-1.0);
        if names.is_empty() {
            let _disabled = ui.begin_disabled(true);
            let mut none = 0;
            ui.combo_simple_string("###player", &mut none, &["-"]);
        } else if ui.combo_simple_string("###player", &mut index, &names) || selected.is_none() {
            menu.selected_player = view.players.get(index).map(|p| p.id);
        }
    }
    let player = menu
        .selected_player
        .and_then(|id| view.players.iter().find(|p| p.id == id));
    let can_tumble = host_in_game && player.is_some_and(|p| !p.disabled);
    if ctx.wide_button(ctx.t(Text::Tumble), can_tumble) {
        if let Some(player) = player {
            push_command(Command::TumblePlayer(player.id));
        }
    }
    ctx.tooltip(Text::HostOnly);
    if ctx.half_button(
        ctx.t(Text::Kill),
        host_in_game && player.is_some_and(|p| !p.dead),
    ) {
        if let Some(player) = player {
            push_command(Command::KillPlayer(player.id));
        }
    }
    ctx.tooltip(Text::HostOnly);
    ui.same_line();
    if ctx.half_button(
        ctx.t(Text::Revive),
        host_in_game && player.is_some_and(|p| p.dead),
    ) {
        if let Some(player) = player {
            push_command(Command::RevivePlayer(player.id));
        }
    }
    ctx.tooltip(Text::HostOnly);

    ui.text(ctx.t(Text::VoiceChat));
    let voice = view.voice_dead_mixer.filter(|_| view.in_game);
    if ctx.half_button(ctx.t(Text::Alive), voice == Some(true)) {
        push_command(Command::SetVoiceChat { dead: false });
    }
    ui.same_line();
    if ctx.half_button(ctx.t(Text::Dead), voice == Some(false)) {
        push_command(Command::SetVoiceChat { dead: true });
    }

    ctx.end_columns();
}

/// "Vision": camera, flashlight and the dead head.
pub(super) fn vision(ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    ctx.columns();

    ctx.header(Text::View);
    let mut vision = ctx.cheat.vision;
    ui.checkbox(ctx.t(Text::BetterVision), &mut vision.improve);
    ui.checkbox(ctx.t(Text::ThirdPerson), &mut vision.third_person);
    let fov_label = if vision.fov <= 60 {
        ctx.t(Text::Default).to_owned()
    } else {
        format!("{}°", vision.fov)
    };
    ui.slider_config(ctx.t(Text::FieldOfView), 60, 140)
        .display_format(escape_percent(&fov_label))
        .build(&mut vision.fov);
    ctx.cheat.vision = vision;

    ui.next_column();

    ctx.header(Text::Flashlight);
    let mut flashlight = ctx.cheat.flashlight;
    // The intensity is stored in tenths (10..=20), so the label shows it as a multiplier.
    let intensity_label = if flashlight.intensity <= 10 {
        ctx.t(Text::Default).to_owned()
    } else {
        format!("x{:.1}", flashlight.intensity as f32 / 10.0)
    };
    ui.slider_config(ctx.t(Text::LightIntensity), 10, 20)
        .display_format(escape_percent(&intensity_label))
        .build(&mut flashlight.intensity);
    let angle_label = format!("{}°", flashlight.angle);
    ui.slider_config(ctx.t(Text::IlluminationAngle), 60, 120)
        .display_format(escape_percent(&angle_label))
        .build(&mut flashlight.angle);
    ui.checkbox(
        ctx.t(Text::WorksWhileCrouching),
        &mut flashlight.allow_in_crouch,
    );
    ctx.cheat.flashlight = flashlight;

    ctx.header(Text::DeadHead);
    ui.checkbox(
        ctx.t(Text::MaxBatteryHead),
        &mut ctx.cheat.vision.head_max_battery,
    );

    ctx.end_columns();
}

/// "Valuables": ESP, value changes, extraction points and spawning.
pub(super) fn valuables(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let view = ctx.view;
    let host_in_game = !view.is_client && view.in_game;
    ctx.columns();

    ctx.header(Text::Visuals);
    let mut valuables = ctx.cheat.valuables;
    ui.checkbox(ctx.t(Text::DisplayThroughWalls), &mut valuables.esp);
    ctx.tooltip(Text::WithinSelectedDistance);
    let distance_label = format!("{} {}", valuables.esp_distance, ctx.t(Text::Meters));
    ui.slider_config(ctx.t(Text::DisplayDistance), 5, 500)
        .display_format(escape_percent(&distance_label))
        .build(&mut valuables.esp_distance);
    ui.checkbox(ctx.t(Text::XrayHighlight), &mut valuables.chams);
    ctx.tooltip(Text::NotAllHighlighted);

    ctx.header(Text::Value);
    ctx.host_checkbox(Text::NoDamageValuables, &mut valuables.unbreakable);
    ctx.cheat.valuables = valuables;
    ui.text(ctx.t(Text::ChangeValue));
    if ctx.half_button(ctx.t(Text::ToZero), host_in_game) {
        push_command(Command::ValuablesToZero);
    }
    ctx.tooltip(Text::HostOnly);
    ui.same_line();
    if ctx.half_button(ctx.t(Text::ToMax), host_in_game) {
        push_command(Command::ValuablesToMax);
    }
    ctx.tooltip(Text::HostOnly);

    ui.next_column();

    ctx.header(Text::Extraction);
    let mut extraction = ctx.cheat.extraction;
    ui.checkbox(
        format!("{}###extraction_esp", ctx.t(Text::DisplayThroughWalls)),
        &mut extraction.esp,
    );
    ctx.host_checkbox(Text::FreezeExtract, &mut extraction.freeze);
    ctx.cheat.extraction = extraction;
    let can_activate = view.in_game && view.extraction_active == Some(false);
    if ctx.wide_button(ctx.t(Text::ActivateNext), can_activate) {
        push_command(Command::ActivateNextExtraction);
    }

    ctx.header(Text::SpawnHeader);
    ctx.combo(
        "###valuable",
        &mut menu.selected_valuable,
        &view.valuable_names,
    );
    ui.same_line();
    {
        let _disabled = ui.begin_disabled(!host_in_game || view.valuable_names.is_empty());
        if ui.button(format!("{}###spawn_valuable", ctx.t(Text::Spawn))) {
            let value = menu
                .valuable_value
                .trim()
                .parse::<i32>()
                .unwrap_or(0)
                .max(0);
            push_command(Command::SpawnValuable {
                index: menu.selected_valuable,
                value,
            });
        }
    }
    ctx.tooltip(Text::AvailableIfHost);
    ui.text(ctx.t(Text::StartingValue));
    {
        let _width = ui.push_item_width(-1.0);
        ui.input_text("###valuable_value", &mut menu.valuable_value)
            .hint(ctx.t(Text::ValueHint))
            .chars_decimal(true)
            .build();
    }

    ctx.end_columns();
}

/// "Items": guns and item spawning.
pub(super) fn items(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let view = ctx.view;
    ctx.columns();

    ctx.header(Text::Guns);
    let mut items = ctx.cheat.items;
    ctx.host_checkbox(Text::MaxBatteryGun, &mut items.inf_battery);
    ui.checkbox(ctx.t(Text::LaserCrosshair), &mut items.laser);
    ctx.cheat.items = items;

    ui.next_column();

    ctx.header(Text::SpawnHeader);
    ctx.combo("###item", &mut menu.selected_item, &view.item_names);
    ui.same_line();
    {
        let enabled = !view.is_client && view.in_game && !view.item_names.is_empty();
        let _disabled = ui.begin_disabled(!enabled);
        if ui.button(ctx.t(Text::Spawn)) {
            push_command(Command::SpawnItem(menu.selected_item));
        }
    }
    ctx.tooltip(Text::AvailableIfHost);

    ctx.end_columns();
}

/// "Level": level counter, next level and the map filter.
pub(super) fn level(ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let view = ctx.view;
    let host_in_game = !view.is_client && view.in_game;
    ctx.columns();

    ctx.header(Text::General);
    let completed = view.levels_completed.unwrap_or(0);
    ui.text(format!("{}: {completed}", ctx.t(Text::LevelsCompleted)));
    ui.same_line();
    {
        let enabled = host_in_game && view.levels_completed.is_some();
        let _repeat = ui.push_button_repeat(true);
        {
            let _disabled = ui.begin_disabled(!enabled || completed <= 0);
            if ui.small_button(" - ") {
                push_command(Command::AddLevelsCompleted(-1));
            }
        }
        ui.same_line();
        let _disabled = ui.begin_disabled(!enabled || completed >= 100);
        if ui.small_button(" + ") {
            push_command(Command::AddLevelsCompleted(1));
        }
    }
    if ctx.wide_button(ctx.t(Text::NextLevel), host_in_game) {
        push_command(Command::NextLevel);
    }

    ui.next_column();

    ctx.header(Text::MapFilter);
    ui.text_wrapped(ctx.t(Text::MapFilterHint));
    let allowed = view.levels.iter().filter(|level| !level.banned).count();
    for (index, level) in view.levels.iter().enumerate() {
        // The last allowed map cannot be banned.
        let locked = view.is_client || (!level.banned && allowed <= 1);
        let _disabled = ui.begin_disabled(locked);
        let label = if level.banned {
            format!("[x] {}###level{index}", level.name)
        } else {
            format!("[ ] {}###level{index}", level.name)
        };
        if ui
            .selectable_config(label)
            .selected(level.banned && !view.is_client)
            .build()
        {
            push_command(Command::ToggleLevelBan(index));
        }
    }

    ctx.end_columns();
}

/// "Miscellaneous": truck, cosmetics and currency.
pub(super) fn misc(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let view = ctx.view;
    let host_in_game = !view.is_client && view.in_game;
    ctx.columns();

    ctx.header(Text::Truck);
    ui.checkbox(ctx.t(Text::DisplayThroughWalls), &mut ctx.cheat.truck.esp);
    let can_teleport = view.in_game && view.truck_available && !view.local_dead;
    if ctx.wide_button(ctx.t(Text::TeleportTruck), can_teleport) {
        push_command(Command::TeleportToTruck);
    }

    ctx.header(Text::Cosmetics);
    if ctx.half_button(ctx.t(Text::UnlockAll), true) {
        push_command(Command::UnlockAllCosmetics);
    }
    ui.same_line();
    if ctx.half_button(ctx.t(Text::ResetCosmetic), true) {
        push_command(Command::ResetCosmetics);
    }
    let mut cosmetics = ctx.cheat.cosmetics;
    ui.checkbox(
        ctx.t(Text::RemoveCosmeticLimit),
        &mut cosmetics.remove_limit,
    );
    ctx.tooltip(Text::EnableBeforeLevel);
    ui.checkbox(ctx.t(Text::CosmeticBoxesEsp), &mut cosmetics.boxes_esp);
    ctx.tooltip(Text::DisplayThroughWalls);
    ctx.cheat.cosmetics = cosmetics;
    if ctx.wide_button(ctx.t(Text::TeleportFarthestBox), host_in_game) {
        push_command(Command::TeleportFarthestBox);
    }
    ctx.tooltip(Text::AvailableIfHost);
    ui.text(ctx.t(Text::CosmeticBox));
    let rarity_names: Vec<String> = RARITIES.iter().map(|r| ctx.t(*r).to_owned()).collect();
    ctx.combo("###rarity", &mut menu.selected_rarity, &rarity_names);
    ui.same_line();
    {
        let _disabled = ui.begin_disabled(!host_in_game);
        if ui.button(format!("{}###spawn_box", ctx.t(Text::Spawn))) {
            push_command(Command::SpawnCosmeticBox(menu.selected_rarity));
        }
    }
    ctx.tooltip(Text::AvailableIfHost);

    ui.next_column();

    ctx.header(Text::Currency);
    let current = view
        .currency
        .map_or_else(|| "-".to_owned(), |value| format!("${value}K"));
    ui.text(format!("{}: {current}", ctx.t(Text::Current)));
    let set_width = ui.calc_text_size(ctx.t(Text::Set))[0]
        + ui.clone_style().frame_padding[0] * 2.0
        + ui.clone_style().item_spacing[0];
    {
        let _width = ui.push_item_width((ui.content_region_avail()[0] - set_width).max(50.0));
        ui.input_text("###currency", &mut menu.currency_input)
            .hint(ctx.t(Text::CurrencyHint))
            .chars_decimal(true)
            .build();
    }
    ui.same_line();
    {
        let value = menu.currency_input.trim().parse::<i32>().ok();
        let _disabled = ui.begin_disabled(!host_in_game || value.is_none());
        if ui.button(ctx.t(Text::Set)) {
            if let Some(value) = value {
                push_command(Command::SetCurrency(value));
            }
        }
    }
    ctx.tooltip(Text::AvailableIfHost);

    ctx.end_columns();
}

/// "Settings": language, hotkey, ESP colors and profiles.
pub(super) fn settings(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let lang = ctx.lang;
    ctx.columns();

    ctx.header(Text::SettingsHeader);
    let mut app = settings::app();
    let app_before = app;
    ui.text(ctx.t(Text::Language));
    let names: Vec<&str> = Language::ALL.iter().map(|l| l.native_name()).collect();
    let mut index = Language::ALL
        .iter()
        .position(|l| *l == app.language)
        .unwrap_or(0);
    {
        let _width = ui.push_item_width(-1.0);
        if ui.combo_simple_string("###language", &mut index, &names) {
            if let Some(&selected) = Language::ALL.get(index) {
                app.language = selected;
            }
        }
    }
    let hotkey_label = if menu.capturing_hotkey {
        format!("{}###hotkey", ctx.t(Text::PressAnyKey))
    } else {
        format!("{}###hotkey", key_name(app.menu_key))
    };
    if ui.button(hotkey_label) {
        menu.capturing_hotkey = true;
    }
    ui.same_line();
    ui.text(ctx.t(Text::MenuHotkey));
    ui.checkbox(ctx.t(Text::DarkenBackground), &mut app.darken_background);

    ctx.header(Text::EspColors);
    let colors = &mut app.esp_colors;
    ui.color_edit4(ctx.t(Text::ColorEnemies), &mut colors.enemies);
    ui.color_edit4(ctx.t(Text::ColorPlayers), &mut colors.players);
    ui.color_edit4(ctx.t(Text::ColorValuables), &mut colors.valuables);
    ui.color_edit4(
        ctx.t(Text::ColorExtractionActive),
        &mut colors.extraction_active,
    );
    ui.color_edit4(
        ctx.t(Text::ColorExtractionInactive),
        &mut colors.extraction_inactive,
    );
    ui.color_edit4(ctx.t(Text::ColorTruck), &mut colors.truck);
    if ctx.wide_button(ctx.t(Text::ResetColors), true) {
        *colors = EspColors::DEFAULT;
    }
    if app != app_before {
        // The hotkey may have been reassigned by the capture in the meantime, so only this tab's fields are merged.
        let mut current = settings::app();
        current.language = app.language;
        current.darken_background = app.darken_background;
        current.esp_colors = app.esp_colors;
        settings::set_app(current);
        save_app_settings();
    }

    ui.next_column();

    ctx.header(Text::Profile);
    ui.text_disabled(ctx.t(Text::DefaultHint));
    ui.text(ctx.t(Text::ProfileName));
    let load_width = ui.calc_text_size(ctx.t(Text::Load))[0]
        + ui.clone_style().frame_padding[0] * 2.0
        + ui.clone_style().item_spacing[0];
    {
        let _width = ui.push_item_width((ui.content_region_avail()[0] - load_width).max(50.0));
        if menu.profiles.is_empty() {
            let _disabled = ui.begin_disabled(true);
            let mut none = 0;
            ui.combo_simple_string("###profiles", &mut none, &["-"]);
        } else {
            menu.selected_profile = menu.selected_profile.min(menu.profiles.len() - 1);
            ui.combo_simple_string("###profiles", &mut menu.selected_profile, &menu.profiles);
        }
    }
    let selected = menu.profiles.get(menu.selected_profile).cloned();
    ui.same_line();
    {
        let _disabled = ui.begin_disabled(selected.is_none());
        if ui.button(ctx.t(Text::Load)) {
            if let Some(name) = &selected {
                let result = config::load_profile(name);
                menu.report(lang, Text::Loaded, result);
            }
        }
    }
    if ctx.half_button(
        &format!("{}###save_selected", ctx.t(Text::Save)),
        selected.is_some(),
    ) {
        if let Some(name) = &selected {
            // The current widget edits are committed first, so the saved file matches what is on screen.
            settings::set_cheat(*ctx.cheat);
            let result = config::save_profile(name);
            menu.report(lang, Text::Saved, result);
        }
    }
    ui.same_line();
    if ctx.half_button(ctx.t(Text::Delete), selected.is_some()) {
        if let Some(name) = &selected {
            let result = config::delete_profile(name);
            menu.report(lang, Text::Deleted, result);
            menu.refresh_profiles();
        }
    }

    ui.text(ctx.t(Text::SaveAs));
    let save_width = ui.calc_text_size(ctx.t(Text::Save))[0]
        + ui.clone_style().frame_padding[0] * 2.0
        + ui.clone_style().item_spacing[0];
    {
        let _width = ui.push_item_width((ui.content_region_avail()[0] - save_width).max(50.0));
        ui.input_text("###new_profile", &mut menu.new_profile_name)
            .hint(ctx.t(Text::ProfileNameHint))
            .build();
    }
    ui.same_line();
    let name_valid = config::is_valid_profile_name(&menu.new_profile_name);
    {
        let _disabled = ui.begin_disabled(!name_valid);
        if ui.button(format!("{}###save_as", ctx.t(Text::Save))) {
            settings::set_cheat(*ctx.cheat);
            let name = std::mem::take(&mut menu.new_profile_name);
            let result = config::save_profile(&name);
            menu.report(lang, Text::Saved, result);
            menu.refresh_profiles();
            if let Some(position) = menu.profiles.iter().position(|p| *p == name) {
                menu.selected_profile = position;
            }
        }
    }
    if !menu.new_profile_name.is_empty() && !name_valid {
        ui.text_disabled(ctx.t(Text::InvalidProfileName));
    }

    if ctx.wide_button(ctx.t(Text::ResetDefaults), true) {
        *ctx.cheat = CheatSettings::DEFAULT;
    }

    if let Some((text, since)) = &menu.status {
        if since.elapsed() < super::STATUS_DURATION {
            ui.text(text);
        } else {
            menu.status = None;
        }
    }

    ctx.end_columns();
}
