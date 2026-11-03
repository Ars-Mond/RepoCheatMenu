//! Contents of the menu tabs.
//!
//! Each tab has two columns of collapsible sections, in the order of the original menu.
//! Columns are child windows, so their contents lay out independently of each other.

use hudhook::imgui::{ItemHoveredFlags, StyleColor, TreeNodeFlags, Ui};

use super::lang::Text;
use super::{Menu, key_name, save_app_settings};
use crate::config;
use crate::game::state::{
    COSMETIC_RARITIES, Command, CosmeticInfo, GameView, HealthPackKind, MAX_TOKENS_PER_ADD,
    ObjectId, UpgradeKind, UsableItem, push_command,
};
use crate::settings::{
    self, CheatSettings, ESP_TEXT_SIZE_RANGE, EspColors, EspMode, EspTextSizes, Language,
};

/// Share of the column width given to sliders and other labelled widgets; the rest is left for the label.
const ITEM_WIDTH_SHARE: f32 = 0.55;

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

    /// `true` while the local client may use host-only features in a running level.
    fn host_in_game(&self) -> bool {
        !self.view.is_client && self.view.in_game
    }

    /// A collapsible section, open by default. Returns `true` if its contents should be drawn.
    fn section(&self, title: Text) -> bool {
        // `###` keeps the open state when the language changes the visible title.
        self.ui.collapsing_header(
            format!("{}###{title:?}", self.t(title)),
            TreeNodeFlags::DEFAULT_OPEN,
        )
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
        {
            let _disabled = self.ui.begin_disabled(self.view.is_client);
            self.ui.checkbox(self.t(label), value);
        }
        self.tooltip(Text::AvailableIfHost);
    }

    /// A button spanning the column width.
    fn wide_button(&self, label: &str, enabled: bool) -> bool {
        let _disabled = self.ui.begin_disabled(!enabled);
        self.ui.button_with_size(label, [-f32::MIN_POSITIVE, 0.0])
    }

    /// Two buttons sharing the column width equally. Returns which one was clicked.
    fn button_pair(&self, first: (&str, bool), second: (&str, bool)) -> (bool, bool) {
        let spacing = self.ui.clone_style().item_spacing[0];
        let width = ((self.ui.content_region_avail()[0] - spacing) / 2.0).max(1.0);
        let button = |(label, enabled): (&str, bool)| {
            let _disabled = self.ui.begin_disabled(!enabled);
            self.ui.button_with_size(label, [width, 0.0])
        };
        let first = button(first);
        self.ui.same_line();
        let second = button(second);
        (first, second)
    }

    /// Width of a button with `label`, including the spacing before it.
    fn button_width(&self, label: &str) -> f32 {
        let style = self.ui.clone_style();
        self.ui.calc_text_size(label)[0] + style.frame_padding[0] * 2.0 + style.item_spacing[0]
    }

    /// A combo over `names` that leaves room for a button with `button_label` on the same line; shows `-` when the list is empty.
    fn combo(&self, id: &str, selected: &mut usize, names: &[String], button_label: &str) {
        let width = self.ui.content_region_avail()[0] - self.button_width(button_label);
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

    /// A numeric text input that leaves room for a button with `button_label` on the same line.
    fn input_before_button(&self, id: &str, value: &mut String, hint: Text, button_label: &str) {
        let width = self.ui.content_region_avail()[0] - self.button_width(button_label);
        let _width = self.ui.push_item_width(width.max(50.0));
        self.ui
            .input_text(id, value)
            .hint(self.t(hint))
            .chars_decimal(true)
            .build();
    }

    /// A combo choosing how a group is shown through walls.
    fn esp_mode(&self, id: &str, mode: &mut EspMode) {
        let names: Vec<&str> = EspMode::ALL
            .iter()
            .map(|m| self.t(esp_mode_label(*m)))
            .collect();
        let mut index = EspMode::ALL.iter().position(|m| m == mode).unwrap_or(0);
        if self
            .ui
            .combo_simple_string(format!("{}{id}", self.t(Text::Esp)), &mut index, &names)
        {
            if let Some(&selected) = EspMode::ALL.get(index) {
                *mode = selected;
            }
        }
    }

    /// An integer slider whose value is shown as `display`.
    fn slider(&self, label: Text, min: i32, max: i32, value: &mut i32, display: &str) {
        self.ui
            .slider_config(self.t(label), min, max)
            .display_format(display.replace('%', "%%"))
            .build(value);
    }
}

/// Draws two columns side by side; `state` is passed to both halves in turn.
fn split<S>(
    ctx: &mut TabContext<'_>,
    state: &mut S,
    left: impl FnOnce(&mut TabContext<'_>, &mut S),
    right: impl FnOnce(&mut TabContext<'_>, &mut S),
) {
    let ui = ctx.ui;
    let spacing = ui.clone_style().item_spacing[0];
    let width = ((ui.content_region_avail()[0] - spacing) / 2.0).max(1.0);
    let column = |id: &str, width: f32, draw: &mut dyn FnMut()| {
        ui.child_window(id).size([width, 0.0]).build(|| {
            let _width = ui.push_item_width(ui.content_region_avail()[0] * ITEM_WIDTH_SHARE);
            draw();
        });
    };
    let mut left = Some(left);
    column("##left", width, &mut || {
        if let Some(left) = left.take() {
            left(ctx, state);
        }
    });
    ui.same_line();
    let mut right = Some(right);
    column("##right", 0.0, &mut || {
        if let Some(right) = right.take() {
            right(ctx, state);
        }
    });
}

/// "Default" for the neutral value, otherwise the formatted value.
fn default_or(ctx: &TabContext<'_>, is_default: bool, value: impl FnOnce() -> String) -> String {
    if is_default {
        ctx.t(Text::Default).to_owned()
    } else {
        value()
    }
}

fn esp_mode_label(mode: EspMode) -> Text {
    match mode {
        EspMode::Off => Text::EspOff,
        EspMode::Text => Text::EspLabel,
        EspMode::Box => Text::EspBox,
        EspMode::TextBox => Text::EspLabelBox,
        EspMode::XRay => Text::EspXRay,
        EspMode::TextXRay => Text::EspLabelXRay,
    }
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

/// Buttons laid out in rows of three, one per usable item.
fn item_buttons<K: Copy>(
    ctx: &TabContext<'_>,
    id: &str,
    items: &[UsableItem<K>],
    label: impl Fn(Option<K>) -> Text,
    disabled: impl Fn(&UsableItem<K>) -> bool,
    command: impl Fn(ObjectId) -> Command,
) {
    let ui = ctx.ui;
    if items.is_empty() {
        ui.text_disabled(ctx.t(Text::NothingAvailable));
        return;
    }
    for (index, item) in items.iter().enumerate() {
        if index % 3 != 0 {
            ui.same_line();
        }
        let _disabled = ui.begin_disabled(disabled(item));
        if ui.button(format!("{}###{id}{index}", ctx.t(label(item.kind)))) {
            push_command(command(item.id));
        }
    }
}

/// "Stats": health, movement, grab, upgrades and medkits.
pub(super) fn stats(ctx: &mut TabContext<'_>) {
    split(
        ctx,
        &mut (),
        |ctx, ()| {
            let ui = ctx.ui;
            if ctx.section(Text::Health) {
                ui.checkbox(ctx.t(Text::Godmode), &mut ctx.cheat.health.godmode);
                let health = ctx.view.local_health.filter(|_| ctx.view.in_game);
                match health {
                    Some((current, max)) => {
                        ui.text(format!("{}: {current} / {max}", ctx.t(Text::CurrentHealth)));
                    }
                    None => ui.text_disabled(ctx.t(Text::NotInGame)),
                }
                let can_heal = health.is_some_and(|(current, max)| current < max);
                if ctx.wide_button(ctx.t(Text::HealToMax), can_heal) {
                    push_command(Command::HealToMax);
                }
            }

            if ctx.section(Text::Movement) {
                ui.checkbox(
                    ctx.t(Text::InfiniteStamina),
                    &mut ctx.cheat.movement.inf_stamina,
                );
                let mut movement = ctx.cheat.movement;
                for (label, value) in [
                    (Text::WalkingSpeed, &mut movement.walk_mult),
                    (Text::RunningSpeed, &mut movement.sprint_mult),
                    (Text::CrouchingSpeed, &mut movement.crouch_mult),
                ] {
                    let display = default_or(ctx, *value <= 1, || format!("{value}x"));
                    ctx.slider(label, 1, 5, value, &display);
                }
                ctx.cheat.movement = movement;
                ui.checkbox(
                    ctx.t(Text::InfiniteJumps),
                    &mut ctx.cheat.movement.inf_jumps,
                );
                ui.checkbox(ctx.t(Text::DontTumble), &mut ctx.cheat.movement.no_tumble);
                ctx.tooltip(Text::DontTumbleHint);
            }
        },
        |ctx, ()| {
            let ui = ctx.ui;
            if ctx.section(Text::Grab) {
                let mut grab = ctx.cheat.grab;
                ctx.host_checkbox(Text::HighStrength, &mut grab.high_strength);
                ui.checkbox(ctx.t(Text::UnlimitedRange), &mut grab.unlimited_range);
                ui.checkbox(ctx.t(Text::NoOvercharge), &mut grab.no_overcharge);
                ctx.cheat.grab = grab;
            }

            if ctx.section(Text::Powerups) {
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
                item_buttons(
                    ctx,
                    "upgrade",
                    &ctx.view.upgrades,
                    upgrade_label,
                    |item| item.used,
                    Command::ApplyUpgrade,
                );
            }

            if ctx.section(Text::HealthPacks) {
                ui.text_disabled(ctx.t(Text::ApplyAidKit));
                let full_health = ctx
                    .view
                    .local_health
                    .is_none_or(|(health, max)| health >= max);
                item_buttons(
                    ctx,
                    "pack",
                    &ctx.view.health_packs,
                    health_pack_label,
                    |item| item.used || full_health,
                    Command::ApplyHealthPack,
                );
            }
        },
    );
}

/// "Entities": enemies and players.
pub(super) fn entities(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, menu| {
            let ui = ctx.ui;
            let view = ctx.view;
            if !ctx.section(Text::Enemies) {
                return;
            }
            let spawn = ctx.t(Text::Spawn);
            ctx.combo(
                "###enemy",
                &mut menu.selected_enemy,
                &view.enemy_names,
                spawn,
            );
            ui.same_line();
            {
                let _disabled =
                    ui.begin_disabled(!ctx.host_in_game() || view.enemy_names.is_empty());
                if ui.button(spawn) {
                    push_command(Command::SpawnEnemy(menu.selected_enemy));
                }
            }
            ctx.tooltip(Text::AvailableIfHost);
            if ctx.wide_button(ctx.t(Text::KillAllEnemies), ctx.host_in_game()) {
                push_command(Command::KillAllEnemies);
            }
            ctx.tooltip(Text::HostOnly);
            let mut enemies = ctx.cheat.enemies;
            ctx.host_checkbox(Text::NoAggro, &mut enemies.no_aggro);
            ctx.host_checkbox(Text::NoGrabLimit, &mut enemies.no_grab_max_time);
            ctx.esp_mode("###enemy_esp", &mut enemies.esp_mode);
            ctx.cheat.enemies = enemies;
        },
        |ctx, menu| {
            let ui = ctx.ui;
            let view = ctx.view;
            if !ctx.section(Text::Players) {
                return;
            }
            let mut esp = ctx.cheat.players.esp_mode;
            ctx.esp_mode("###player_esp", &mut esp);
            ctx.cheat.players.esp_mode = esp;

            // A selection that left the lobby falls back to the first player.
            let mut index = menu
                .selected_player
                .and_then(|id| view.players.iter().position(|p| p.id == id))
                .unwrap_or(0);
            let names: Vec<String> = view.players.iter().map(|p| p.name.clone()).collect();
            {
                let _width = ui.push_item_width(-f32::MIN_POSITIVE);
                if names.is_empty() {
                    let _disabled = ui.begin_disabled(true);
                    let mut none = 0;
                    ui.combo_simple_string("###player", &mut none, &["-"]);
                } else {
                    ui.combo_simple_string("###player", &mut index, &names);
                }
            }
            let player = view.players.get(index);
            menu.selected_player = player.map(|p| p.id);

            let host = ctx.host_in_game();
            if ctx.wide_button(
                ctx.t(Text::Tumble),
                host && player.is_some_and(|p| !p.disabled),
            ) {
                if let Some(player) = player {
                    push_command(Command::TumblePlayer(player.id));
                }
            }
            ctx.tooltip(Text::HostOnly);
            let (kill, revive) = ctx.button_pair(
                (ctx.t(Text::Kill), host && player.is_some_and(|p| !p.dead)),
                (ctx.t(Text::Revive), host && player.is_some_and(|p| p.dead)),
            );
            if let Some(player) = player {
                if kill {
                    push_command(Command::KillPlayer(player.id));
                }
                if revive {
                    push_command(Command::RevivePlayer(player.id));
                }
            }

            ui.text(ctx.t(Text::VoiceChat));
            let voice = view.voice_dead_mixer.filter(|_| view.in_game);
            let (alive, dead) = ctx.button_pair(
                (ctx.t(Text::Alive), voice == Some(true)),
                (ctx.t(Text::Dead), voice == Some(false)),
            );
            if alive {
                push_command(Command::SetVoiceChat { dead: false });
            }
            if dead {
                push_command(Command::SetVoiceChat { dead: true });
            }
        },
    );
}

/// "Vision": camera, flashlight and the dead head.
pub(super) fn vision(ctx: &mut TabContext<'_>) {
    split(
        ctx,
        &mut (),
        |ctx, ()| {
            let ui = ctx.ui;
            if !ctx.section(Text::View) {
                return;
            }
            let mut vision = ctx.cheat.vision;
            ui.checkbox(ctx.t(Text::BetterVision), &mut vision.improve);
            ui.checkbox(ctx.t(Text::ThirdPerson), &mut vision.third_person);
            let display = default_or(ctx, vision.fov <= 60, || format!("{}°", vision.fov));
            ctx.slider(Text::FieldOfView, 60, 140, &mut vision.fov, &display);
            ctx.cheat.vision = vision;
        },
        |ctx, ()| {
            let ui = ctx.ui;
            if ctx.section(Text::Flashlight) {
                let mut flashlight = ctx.cheat.flashlight;
                // The intensity is stored in tenths (10..=20), so the label shows it as a multiplier.
                let display = default_or(ctx, flashlight.intensity <= 10, || {
                    format!("x{:.1}", flashlight.intensity as f32 / 10.0)
                });
                ctx.slider(
                    Text::LightIntensity,
                    10,
                    20,
                    &mut flashlight.intensity,
                    &display,
                );
                let display = format!("{}°", flashlight.angle);
                ctx.slider(
                    Text::IlluminationAngle,
                    60,
                    120,
                    &mut flashlight.angle,
                    &display,
                );
                ui.checkbox(
                    ctx.t(Text::WorksWhileCrouching),
                    &mut flashlight.allow_in_crouch,
                );
                ctx.cheat.flashlight = flashlight;
            }
            if ctx.section(Text::DeadHead) {
                ui.checkbox(
                    ctx.t(Text::MaxBatteryHead),
                    &mut ctx.cheat.vision.head_max_battery,
                );
            }
        },
    );
}

/// "Valuables": ESP, value changes, extraction points and spawning.
pub(super) fn valuables(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, _| {
            let ui = ctx.ui;
            let mut valuables = ctx.cheat.valuables;
            if ctx.section(Text::Visuals) {
                ctx.esp_mode("###valuable_esp", &mut valuables.esp_mode);
                ctx.tooltip(Text::WithinSelectedDistance);
                let display = format!("{} {}", valuables.esp_distance, ctx.t(Text::Meters));
                ctx.slider(
                    Text::DisplayDistance,
                    5,
                    500,
                    &mut valuables.esp_distance,
                    &display,
                );
            }
            if ctx.section(Text::Value) {
                ctx.host_checkbox(Text::NoDamageValuables, &mut valuables.unbreakable);
                ui.text(ctx.t(Text::ChangeValue));
                let host = ctx.host_in_game();
                let (zero, max) =
                    ctx.button_pair((ctx.t(Text::ToZero), host), (ctx.t(Text::ToMax), host));
                if zero {
                    push_command(Command::ValuablesToZero);
                }
                if max {
                    push_command(Command::ValuablesToMax);
                }
            }
            ctx.cheat.valuables = valuables;
        },
        |ctx, menu| {
            let ui = ctx.ui;
            let view = ctx.view;
            if ctx.section(Text::Extraction) {
                let mut extraction = ctx.cheat.extraction;
                ui.checkbox(ctx.t(Text::DisplayThroughWalls), &mut extraction.esp);
                ctx.host_checkbox(Text::FreezeExtract, &mut extraction.freeze);
                ctx.cheat.extraction = extraction;
                let can_activate = view.in_game && view.extraction_active == Some(false);
                if ctx.wide_button(ctx.t(Text::ActivateNext), can_activate) {
                    push_command(Command::ActivateNextExtraction);
                }
            }
            if ctx.section(Text::SpawnHeader) {
                let spawn = ctx.t(Text::Spawn);
                ctx.combo(
                    "###valuable",
                    &mut menu.selected_valuable,
                    &view.valuable_names,
                    spawn,
                );
                ui.same_line();
                {
                    let enabled = ctx.host_in_game() && !view.valuable_names.is_empty();
                    let _disabled = ui.begin_disabled(!enabled);
                    if ui.button(spawn) {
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
                let _width = ui.push_item_width(-f32::MIN_POSITIVE);
                ui.input_text("###valuable_value", &mut menu.valuable_value)
                    .hint(ctx.t(Text::ValueHint))
                    .chars_decimal(true)
                    .build();
            }
        },
    );
}

/// "Items": guns and item spawning.
pub(super) fn items(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, _| {
            let ui = ctx.ui;
            if !ctx.section(Text::Guns) {
                return;
            }
            let mut items = ctx.cheat.items;
            ctx.host_checkbox(Text::MaxBatteryGun, &mut items.inf_battery);
            ui.checkbox(ctx.t(Text::LaserCrosshair), &mut items.laser);
            ctx.cheat.items = items;
        },
        |ctx, menu| {
            let ui = ctx.ui;
            let view = ctx.view;
            if !ctx.section(Text::SpawnHeader) {
                return;
            }
            let spawn = ctx.t(Text::Spawn);
            ctx.combo("###item", &mut menu.selected_item, &view.item_names, spawn);
            ui.same_line();
            {
                let enabled = ctx.host_in_game() && !view.item_names.is_empty();
                let _disabled = ui.begin_disabled(!enabled);
                if ui.button(spawn) {
                    push_command(Command::SpawnItem(menu.selected_item));
                }
            }
            ctx.tooltip(Text::AvailableIfHost);
        },
    );
}

/// "Level": level counter, next level and the map filter.
pub(super) fn level(ctx: &mut TabContext<'_>) {
    split(
        ctx,
        &mut (),
        |ctx, ()| {
            let ui = ctx.ui;
            let view = ctx.view;
            if !ctx.section(Text::General) {
                return;
            }
            let completed = view.levels_completed.unwrap_or(0);
            let enabled = ctx.host_in_game() && view.levels_completed.is_some();
            ui.text(ctx.t(Text::LevelsCompleted));
            {
                let _repeat = ui.push_button_repeat(true);
                {
                    let _disabled = ui.begin_disabled(!enabled || completed <= 0);
                    if ui.button("-###levels_minus") {
                        push_command(Command::AddLevelsCompleted(-1));
                    }
                }
                ui.same_line();
                ui.text(completed.to_string());
                ui.same_line();
                let _disabled = ui.begin_disabled(!enabled || completed >= 100);
                if ui.button("+###levels_plus") {
                    push_command(Command::AddLevelsCompleted(1));
                }
            }
            if ctx.wide_button(ctx.t(Text::NextLevel), ctx.host_in_game()) {
                push_command(Command::NextLevel);
            }
        },
        |ctx, ()| {
            let ui = ctx.ui;
            let view = ctx.view;
            if !ctx.section(Text::MapFilter) {
                return;
            }
            ui.text_wrapped(ctx.t(Text::MapFilterHint));
            let allowed = view.levels.iter().filter(|level| !level.banned).count();
            for (index, level) in view.levels.iter().enumerate() {
                // The last allowed map cannot be banned.
                let locked = view.is_client || (!level.banned && allowed <= 1);
                let _disabled = ui.begin_disabled(locked);
                let mut banned = level.banned;
                if ui.checkbox(format!("{}###level{index}", level.name), &mut banned) {
                    push_command(Command::ToggleLevelBan(index));
                }
            }
        },
    );
}

/// "Miscellaneous": truck and currency.
pub(super) fn misc(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, _menu| {
            let ui = ctx.ui;
            let view = ctx.view;
            if ctx.section(Text::Truck) {
                ui.checkbox(ctx.t(Text::DisplayThroughWalls), &mut ctx.cheat.truck.esp);
                let can_teleport = view.in_game && view.truck_available && !view.local_dead;
                if ctx.wide_button(ctx.t(Text::TeleportTruck), can_teleport) {
                    push_command(Command::TeleportToTruck);
                }
            }
        },
        |ctx, menu| {
            let ui = ctx.ui;
            let view = ctx.view;
            if !ctx.section(Text::Currency) {
                return;
            }
            let current = view
                .currency
                .map_or_else(|| "-".to_owned(), |value| format!("${value}K"));
            ui.text(format!("{}: {current}", ctx.t(Text::Current)));
            let set = ctx.t(Text::Set);
            ctx.input_before_button(
                "###currency",
                &mut menu.currency_input,
                Text::CurrencyHint,
                set,
            );
            ui.same_line();
            {
                let value = menu.currency_input.trim().parse::<i32>().ok();
                let _disabled = ui.begin_disabled(!ctx.host_in_game() || value.is_none());
                if ui.button(set) {
                    if let Some(value) = value {
                        push_command(Command::SetCurrency(value));
                    }
                }
            }
            ctx.tooltip(Text::AvailableIfHost);
        },
    );
}

/// Text colors of cosmetic rarities, by rarity index.
const RARITY_COLORS: [[f32; 4]; COSMETIC_RARITIES] = [
    [0.85, 0.85, 0.85, 1.0],
    [0.45, 0.9, 0.45, 1.0],
    [0.45, 0.65, 1.0, 1.0],
    [0.9, 0.55, 1.0, 1.0],
];

/// Catalog filters chosen in the cosmetics tab.
struct CosmeticFilter {
    /// Lowercase search text matched against the name and the type; empty matches everything.
    query: String,
    /// `0` matches every rarity, otherwise rarity index + 1.
    rarity: usize,
    only_locked: bool,
    show_unfinished: bool,
}

impl CosmeticFilter {
    /// Whether a catalog entry is listed.
    fn matches(&self, info: &CosmeticInfo, unlocked: bool) -> bool {
        (self.show_unfinished || info.finalized)
            && (self.rarity == 0 || self.rarity == info.rarity + 1)
            && !(self.only_locked && unlocked)
            && (self.query.is_empty()
                || info.name.to_lowercase().contains(&self.query)
                || info.type_name.to_lowercase().contains(&self.query))
    }
}

/// "Cosmetics": skins, tokens and cosmetic boxes.
pub(super) fn cosmetics(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, menu| {
            cosmetic_tokens(ctx, menu);
            cosmetic_boxes(ctx, menu);
        },
        cosmetic_catalog,
    );
}

/// Unspent tokens per rarity, adding and removing them.
fn cosmetic_tokens(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    if !ctx.section(Text::Tokens) {
        return;
    }
    let Some(cosmetics) = &ctx.view.cosmetics else {
        ui.text_wrapped(ctx.t(Text::CosmeticsNotLoaded));
        return;
    };
    for ((rarity, count), color) in RARITIES.iter().zip(cosmetics.tokens).zip(RARITY_COLORS) {
        ui.text_colored(color, format!("{}: {count}", ctx.t(*rarity)));
    }
    ui.text_wrapped(ctx.t(Text::TokensHint));

    let names: Vec<&str> = RARITIES.iter().map(|rarity| ctx.t(*rarity)).collect();
    ui.combo_simple_string(ctx.t(Text::Rarity), &mut menu.token_rarity, &names);
    let max = i32::try_from(MAX_TOKENS_PER_ADD).unwrap_or(i32::MAX);
    ui.slider(ctx.t(Text::TokenCount), 1, max, &mut menu.token_count);
    menu.token_count = menu.token_count.clamp(1, max);

    let total: u32 = cosmetics.tokens.iter().sum();
    let (add, remove) = ctx.button_pair(
        (ctx.t(Text::AddTokens), true),
        (ctx.t(Text::RemoveLastToken), total > 0),
    );
    if add {
        push_command(Command::AddCosmeticTokens {
            rarity: menu.token_rarity,
            count: u32::try_from(menu.token_count).unwrap_or(1),
        });
    }
    if remove {
        push_command(Command::RemoveCosmeticToken);
    }
}

/// Collection reset, cosmetic box options and spawning.
fn cosmetic_boxes(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    if !ctx.section(Text::Cosmetics) {
        return;
    }
    let (unlock, reset) = ctx.button_pair(
        (ctx.t(Text::UnlockAll), true),
        (ctx.t(Text::ResetCosmetic), true),
    );
    if unlock {
        push_command(Command::UnlockAllCosmetics);
    }
    if reset {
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
    if ctx.wide_button(ctx.t(Text::TeleportFarthestBox), ctx.host_in_game()) {
        push_command(Command::TeleportFarthestBox);
    }
    ctx.tooltip(Text::AvailableIfHost);
    ui.text(ctx.t(Text::CosmeticBox));
    let spawn = ctx.t(Text::Spawn);
    let names: Vec<String> = RARITIES.iter().map(|r| ctx.t(*r).to_owned()).collect();
    ctx.combo("###rarity", &mut menu.selected_rarity, &names, spawn);
    ui.same_line();
    {
        let _disabled = ui.begin_disabled(!ctx.host_in_game());
        if ui.button(format!("{spawn}###spawn_box")) {
            push_command(Command::SpawnCosmeticBox(menu.selected_rarity));
        }
    }
    ctx.tooltip(Text::AvailableIfHost);
}

/// Every cosmetic of the game with filters, unlocking the selected one.
fn cosmetic_catalog(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    if !ctx.section(Text::Skins) {
        return;
    }
    let Some(cosmetics) = &ctx.view.cosmetics else {
        ui.text_wrapped(ctx.t(Text::CosmeticsNotLoaded));
        return;
    };
    let unlocked_count = cosmetics
        .unlocked
        .iter()
        .filter(|&&unlocked| unlocked)
        .count();
    ui.text(format!(
        "{}: {unlocked_count} / {}",
        ctx.t(Text::UnlockedCount),
        cosmetics.catalog.len()
    ));

    {
        let _width = ui.push_item_width(-f32::MIN_POSITIVE);
        ui.input_text("###cosmetic_search", &mut menu.cosmetic_search)
            .hint(ctx.t(Text::SearchHint))
            .build();
        let mut rarities = vec![ctx.t(Text::AllRarities)];
        rarities.extend(RARITIES.iter().map(|rarity| ctx.t(*rarity)));
        ui.combo_simple_string(
            "###cosmetic_rarity",
            &mut menu.cosmetic_rarity_filter,
            &rarities,
        );
    }
    ui.checkbox(ctx.t(Text::OnlyLocked), &mut menu.cosmetic_only_locked);
    ui.checkbox(
        ctx.t(Text::ShowUnfinished),
        &mut menu.cosmetic_show_unfinished,
    );
    ctx.tooltip(Text::UnfinishedHint);

    let filter = CosmeticFilter {
        query: menu.cosmetic_search.trim().to_lowercase(),
        rarity: menu.cosmetic_rarity_filter,
        only_locked: menu.cosmetic_only_locked,
        show_unfinished: menu.cosmetic_show_unfinished,
    };
    let unlocked = |index: usize| cosmetics.is_unlocked(index);
    let visible: Vec<usize> = cosmetics
        .catalog
        .iter()
        .enumerate()
        .filter(|(index, info)| filter.matches(info, unlocked(*index)))
        .map(|(index, _)| index)
        .collect();
    if menu
        .selected_cosmetic
        .is_some_and(|selected| !visible.contains(&selected))
    {
        menu.selected_cosmetic = None;
    }

    // The list fills the column, leaving one row for the unlock button.
    let footer = ui.frame_height_with_spacing();
    ui.child_window("##cosmetic_list")
        .size([0.0, -footer])
        .border(true)
        .build(|| {
            for &index in &visible {
                let Some(info) = cosmetics.catalog.get(index) else {
                    continue;
                };
                let mut label = info.name.clone();
                if !info.type_name.is_empty() {
                    label.push_str(&format!(" ({})", info.type_name));
                }
                if !info.finalized {
                    label.push_str(&format!(" [{}]", ctx.t(Text::UnfinishedMark)));
                }
                let is_unlocked = unlocked(index);
                if is_unlocked {
                    label.push_str(&format!(" - {}", ctx.t(Text::UnlockedMark)));
                }
                let color = if is_unlocked {
                    ui.style_color(StyleColor::TextDisabled)
                } else {
                    RARITY_COLORS
                        .get(info.rarity)
                        .copied()
                        .unwrap_or([1.0, 1.0, 1.0, 1.0])
                };
                let _color = ui.push_style_color(StyleColor::Text, color);
                if ui
                    .selectable_config(format!("{label}###cosmetic{index}"))
                    .selected(menu.selected_cosmetic == Some(index))
                    .build()
                {
                    menu.selected_cosmetic = Some(index);
                }
            }
        });

    let can_unlock = menu
        .selected_cosmetic
        .is_some_and(|selected| !unlocked(selected));
    if ctx.wide_button(ctx.t(Text::UnlockSelected), can_unlock) {
        if let Some(selected) = menu.selected_cosmetic {
            push_command(Command::UnlockCosmetic(selected));
        }
    }
}

/// "Settings": language, hotkey, ESP colors and profiles.
pub(super) fn settings(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(ctx, menu, settings_general, settings_profiles);
}

fn settings_general(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    let mut app = settings::app();
    let before = app;

    if ctx.section(Text::SettingsHeader) {
        let names: Vec<&str> = Language::ALL.iter().map(|l| l.native_name()).collect();
        let mut index = Language::ALL
            .iter()
            .position(|l| *l == app.language)
            .unwrap_or(0);
        if ui.combo_simple_string(ctx.t(Text::Language), &mut index, &names) {
            if let Some(&selected) = Language::ALL.get(index) {
                app.language = selected;
            }
        }
        let hotkey = if menu.capturing_hotkey {
            ctx.t(Text::PressAnyKey).to_owned()
        } else {
            key_name(app.menu_key)
        };
        let width = ui.calc_item_width();
        if ui.button_with_size(format!("{hotkey}###hotkey"), [width, 0.0]) {
            menu.capturing_hotkey = true;
        }
        ui.same_line();
        ui.text(ctx.t(Text::MenuHotkey));
        ui.checkbox(ctx.t(Text::DarkenBackground), &mut app.darken_background);
    }

    if ctx.section(Text::EspColors) {
        let colors = &mut app.esp_colors;
        let sizes = &mut app.esp_text_sizes;
        // Groups with text labels get a size slider right under their color.
        let groups: [(Text, &mut [f32; 4], Option<&mut f32>); 6] = [
            (
                Text::ColorEnemies,
                &mut colors.enemies,
                Some(&mut sizes.enemies),
            ),
            (
                Text::ColorPlayers,
                &mut colors.players,
                Some(&mut sizes.players),
            ),
            (
                Text::ColorValuables,
                &mut colors.valuables,
                Some(&mut sizes.valuables),
            ),
            (
                Text::ColorExtractionActive,
                &mut colors.extraction_active,
                None,
            ),
            (
                Text::ColorExtractionInactive,
                &mut colors.extraction_inactive,
                None,
            ),
            (Text::ColorTruck, &mut colors.truck, None),
        ];
        for (index, (label, color, size)) in groups.into_iter().enumerate() {
            ui.color_edit4_config(ctx.t(label), color)
                .inputs(false)
                .build();
            if let Some(size) = size {
                let _id = ui.push_id_usize(index);
                ui.indent();
                ui.slider_config(
                    ctx.t(Text::LabelSize),
                    *ESP_TEXT_SIZE_RANGE.start(),
                    *ESP_TEXT_SIZE_RANGE.end(),
                )
                .display_format("%.0f px")
                .build(size);
                ui.unindent();
            }
        }
        if ctx.wide_button(ctx.t(Text::ResetColors), true) {
            *colors = EspColors::DEFAULT;
            *sizes = EspTextSizes::DEFAULT;
        }
    }

    if app != before {
        // The hotkey may have been reassigned by the capture in the meantime, so only this panel's fields are merged.
        let mut current = settings::app();
        current.language = app.language;
        current.darken_background = app.darken_background;
        current.esp_colors = app.esp_colors;
        current.esp_text_sizes = app.esp_text_sizes;
        settings::set_app(current);
        save_app_settings();
    }
}

fn settings_profiles(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    let lang = ctx.lang;
    if !ctx.section(Text::Profile) {
        return;
    }
    ui.text_disabled(ctx.t(Text::DefaultHint));

    let load = ctx.t(Text::Load);
    {
        let width = ui.content_region_avail()[0] - ctx.button_width(load);
        let _width = ui.push_item_width(width.max(50.0));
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
        if ui.button(load) {
            if let Some(name) = &selected {
                let result = config::load_profile(name);
                menu.report(lang, Text::Loaded, result);
            }
        }
    }
    let save_selected = format!("{}###save_selected", ctx.t(Text::Save));
    let (save, delete) = ctx.button_pair(
        (&save_selected, selected.is_some()),
        (ctx.t(Text::Delete), selected.is_some()),
    );
    if let Some(name) = &selected {
        if save {
            // The current widget edits are committed first, so the saved file matches what is on screen.
            settings::set_cheat(*ctx.cheat);
            let result = config::save_profile(name);
            menu.report(lang, Text::Saved, result);
        }
        if delete {
            let result = config::delete_profile(name);
            menu.report(lang, Text::Deleted, result);
            menu.refresh_profiles();
        }
    }

    ui.spacing();
    ui.text(ctx.t(Text::SaveAs));
    {
        let width = ui.content_region_avail()[0] - ctx.button_width(ctx.t(Text::Save));
        let _width = ui.push_item_width(width.max(50.0));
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

    ui.spacing();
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, type_name: &str, rarity: usize, finalized: bool) -> CosmeticInfo {
        CosmeticInfo {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            rarity,
            finalized,
        }
    }

    #[test]
    fn cosmetic_filter_applies_every_condition() {
        let mut filter = CosmeticFilter {
            query: String::new(),
            rarity: 0,
            only_locked: false,
            show_unfinished: false,
        };
        let hat = info("Top Hat", "Hat", 2, true);
        assert!(filter.matches(&hat, true));
        assert!(!filter.matches(&info("Draft", "Hat", 0, false), false));

        filter.query = "hat".to_owned();
        assert!(filter.matches(&hat, false));
        assert!(!filter.matches(&info("Glasses", "Eyewear", 2, true), false));

        filter.rarity = 3;
        assert!(filter.matches(&hat, false));
        filter.rarity = 1;
        assert!(!filter.matches(&hat, false));

        filter.rarity = 0;
        filter.only_locked = true;
        assert!(!filter.matches(&hat, true));
        assert!(filter.matches(&hat, false));
    }
}
