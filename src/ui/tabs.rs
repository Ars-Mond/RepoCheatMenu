//! Contents of the menu tabs.
//!
//! Each tab has two columns of collapsible sections, in the order of the original menu.
//! Columns are child windows, so their contents lay out independently of each other.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use hudhook::imgui::{Direction, ItemHoveredFlags, StyleColor, TreeNodeFlags, Ui};

use super::lang::{self, Text};
use super::{HotkeyTarget, Menu, save_app_settings};
use crate::game::state::{
    BackupResult, COSMETIC_RARITIES, Command, CosmeticInfo, CosmeticStage, GameView,
    HealthPackKind, MAX_TOKENS_PER_ADD, ObjectId, PackView, PlayerInfo, UpgradeKind, UsableItem,
    push_command, take_backup_result,
};
use crate::settings::{
    self, AIM_DISTANCE_RANGE, AIM_FOV_RANGE, AIM_SMOOTH_RANGE, AimMode, AimPriority, AimTarget,
    BoxSpawn, CheatSettings, DISCOUNT_PERCENT_RANGE, ESP_TEXT_SIZE_RANGE, EspColors, EspMode,
    EspTextSizes, GRAB_STRENGTH_RANGE, Language, MAX_PLAYERS_RANGE, RADAR_RANGE, RADAR_SIZE,
    RadarCorner,
};
use crate::{backup, config, input};

/// Longest tooltip line, in columns of the monospace interface font.
const TOOLTIP_LINE_WIDTH: usize = 75;

/// Breaks `text` into lines of at most `width` columns, at spaces, so words are never split.
///
/// Chinese, Japanese and Korean characters take two columns and may end a line next to any other character, as their scripts allow; a word longer than a line is kept whole on a line of its own. Existing line breaks are kept.
fn wrap_hint(text: &str, width: usize) -> String {
    /// Units that lines are built from: a word, or a single wide character, and whether a space precedes it.
    struct Unit {
        text: String,
        columns: usize,
        spaced: bool,
    }

    let mut out = String::with_capacity(text.len() + text.len() / width.max(1));
    for (index, paragraph) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut spaced = false;
        let mut word = String::new();
        let flush = |word: &mut String, units: &mut Vec<Unit>, spaced: &mut bool| {
            if !word.is_empty() {
                let columns = word.chars().count();
                units.push(Unit {
                    text: std::mem::take(word),
                    columns,
                    spaced: std::mem::take(spaced),
                });
            }
        };
        for c in paragraph.chars() {
            if c.is_whitespace() {
                flush(&mut word, &mut units, &mut spaced);
                spaced = true;
            } else if lang::in_base_font(c) {
                word.push(c);
            } else {
                flush(&mut word, &mut units, &mut spaced);
                units.push(Unit {
                    text: c.to_string(),
                    columns: 2,
                    spaced: std::mem::take(&mut spaced),
                });
            }
        }
        flush(&mut word, &mut units, &mut spaced);

        let mut line = 0;
        for unit in units {
            let gap = usize::from(unit.spaced);
            if line > 0 && line + gap + unit.columns > width {
                out.push('\n');
                line = 0;
            } else if line > 0 && unit.spaced {
                out.push(' ');
                line += 1;
            }
            out.push_str(&unit.text);
            line += unit.columns;
        }
    }
    out
}

/// Share of the column width given to sliders and other labelled widgets; the rest is left for the label.
const ITEM_WIDTH_SHARE: f32 = 0.55;
/// `VK_SHIFT`: either Shift key.
const VK_SHIFT: i32 = 0x10;
/// `VK_CONTROL`: either Ctrl key.
const VK_CONTROL: i32 = 0x11;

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
            self.ui
                .tooltip_text(wrap_hint(self.t(hint), TOOLTIP_LINE_WIDTH));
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

fn box_spawn_label(mode: BoxSpawn) -> Text {
    match mode {
        BoxSpawn::Normal => Text::BoxSpawnNormal,
        BoxSpawn::AtLeastOne => Text::BoxSpawnAtLeastOne,
        BoxSpawn::AllRarities => Text::BoxSpawnAllRarities,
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

/// The menu label of an upgrade by its internal name in the game's stats, if the menu has one.
fn upgrade_name_label(name: &str) -> Option<Text> {
    Some(match name {
        "CrouchRest" => Text::CrouchRest,
        "ExtraJump" => Text::ExtraJump,
        "Range" => Text::Range,
        "Speed" => Text::SprintSpeed,
        "Stamina" => Text::Stamina,
        "Strength" => Text::Strength,
        "Throw" => Text::ThrowStrength,
        "Launch" => Text::Launch,
        "TumbleWings" => Text::Wings,
        "Health" => Text::HealthUpgrade,
        "MapPlayerCount" => Text::PlayersCount,
        "TumbleClimb" => Text::Climb,
        "DeathHeadBattery" => Text::HeadBattery,
        _ => return None,
    })
}

/// Clicks with Shift held change an upgrade by this many levels.
const UPGRADE_SHIFT_STEP: i32 = 10;

/// "Upgrade levels": every upgrade of a chosen player with buttons that change its level; host only.
fn upgrade_editor(ctx: &TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    let view = ctx.view;
    if !ctx.section(Text::UpgradeLevels) {
        return;
    }
    let players: Vec<&PlayerInfo> = view
        .players
        .iter()
        .filter(|player| view.upgrade_levels.iter().any(|u| u.player == player.id))
        .collect();
    // The choice falls back to the local player, then to the first one, when the chosen player leaves.
    let mut index = menu
        .upgrade_player
        .or(view.local_player)
        .and_then(|id| players.iter().position(|p| p.id == id))
        .unwrap_or(0);
    {
        let _width = ui.push_item_width(-f32::MIN_POSITIVE);
        if players.is_empty() {
            let _disabled = ui.begin_disabled(true);
            let mut none = 0;
            ui.combo_simple_string("###upgrade_player", &mut none, &["-"]);
        } else {
            let names: Vec<&str> = players.iter().map(|p| p.name.as_str()).collect();
            ui.combo_simple_string("###upgrade_player", &mut index, &names);
        }
    }
    let Some(player) = players.get(index) else {
        ui.text_disabled(ctx.t(Text::NotInGame));
        return;
    };
    menu.upgrade_player = Some(player.id);
    let Some(upgrades) = view.upgrade_levels.iter().find(|u| u.player == player.id) else {
        return;
    };

    let host = ctx.host_in_game();
    let step = if input::is_key_down(VK_SHIFT) {
        UPGRADE_SHIFT_STEP
    } else {
        1
    };
    let buttons_at = ui.content_region_avail()[0] * ITEM_WIDTH_SHARE;
    for upgrade in &upgrades.levels {
        let label =
            upgrade_name_label(&upgrade.name).map_or(upgrade.name.as_str(), |text| ctx.t(text));
        ui.text(label);
        ui.same_line_with_pos(buttons_at);
        let _disabled = ui.begin_disabled(!host);
        if ui.small_button(format!("-###down_{}", upgrade.name)) && upgrade.level > 0 {
            push_command(Command::ChangeUpgrade {
                player: player.id,
                name: upgrade.name.clone(),
                delta: -step.min(upgrade.level),
            });
        }
        ctx.tooltip(Text::UpgradeStepHint);
        ui.same_line();
        ui.text(format!("{:>3}", upgrade.level));
        ui.same_line();
        if ui.small_button(format!("+###up_{}", upgrade.name)) {
            push_command(Command::ChangeUpgrade {
                player: player.id,
                name: upgrade.name.clone(),
                delta: step,
            });
        }
        ctx.tooltip(Text::UpgradeStepHint);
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
pub(super) fn stats(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, menu| {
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
            upgrade_editor(ctx, menu);
        },
        |ctx, _menu| {
            let ui = ctx.ui;
            if ctx.section(Text::Grab) {
                let mut grab = ctx.cheat.grab;
                ctx.host_checkbox(Text::HighStrength, &mut grab.high_strength);
                if grab.high_strength {
                    let display = format!("{}x", grab.strength);
                    ctx.slider(
                        Text::GrabStrength,
                        *GRAB_STRENGTH_RANGE.start(),
                        *GRAB_STRENGTH_RANGE.end(),
                        &mut grab.strength,
                        &display,
                    );
                    ctx.tooltip(Text::GrabStrengthHint);
                }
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
/// The game's free camera: on/off, smoothing, current speed and the controls.
///
/// The checkboxes show the game's state and queue a command on click, since the camera lives in the game rather than in the profile.
fn freecam(ctx: &TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    let state = ctx.view.freecam;
    let _disabled = ui.begin_disabled(state.is_none());
    let mut enabled = state.is_some_and(|s| s.enabled);
    if ui.checkbox(ctx.t(Text::FreecamEnable), &mut enabled) {
        push_command(Command::SetFreecam(enabled));
    }
    ui.same_line();
    toggle_hotkey(ctx, menu, HotkeyTarget::Freecam, Text::FreecamHotkeyHint);
    let mut smoothing = state.is_some_and(|s| s.smoothing);
    if ui.checkbox(ctx.t(Text::FreecamSmoothing), &mut smoothing) {
        push_command(Command::SetFreecamSmoothing(smoothing));
    }
    if let Some(state) = state {
        ui.text(format!(
            "{}: {:.1} m/s",
            ctx.t(Text::FreecamSpeed),
            state.speed
        ));
    }
    ui.text_wrapped(ctx.t(Text::FreecamControls));
}

/// The game's cinematic mode with its hotkey; like the free camera, the checkbox shows the game's state and queues a command.
fn cinematic(ctx: &TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    let state = ctx.view.cinematic;
    {
        let _disabled = ui.begin_disabled(state.is_none());
        let mut active = state.unwrap_or(false);
        if ui.checkbox(ctx.t(Text::Cinematic), &mut active) {
            push_command(Command::SetCinematic(active));
        }
    }
    ctx.tooltip(Text::CinematicHint);
    ui.same_line();
    toggle_hotkey(
        ctx,
        menu,
        HotkeyTarget::Cinematic,
        Text::CinematicHotkeyHint,
    );
}

pub(super) fn vision(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, menu| {
            let ui = ctx.ui;
            if ctx.section(Text::View) {
                let mut vision = ctx.cheat.vision;
                ui.checkbox(ctx.t(Text::BetterVision), &mut vision.improve);
                ui.checkbox(ctx.t(Text::ThirdPerson), &mut vision.third_person);
                let display = default_or(ctx, vision.fov <= 60, || format!("{}°", vision.fov));
                ctx.slider(Text::FieldOfView, 60, 140, &mut vision.fov, &display);
                ctx.cheat.vision = vision;
                cinematic(ctx, menu);
            }
            if ctx.section(Text::Freecam) {
                freecam(ctx, menu);
            }
        },
        |ctx, _menu| {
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
            if ctx.section(Text::Radar) {
                radar(ctx);
            }
        },
    );
}

fn radar_corner_label(corner: RadarCorner) -> Text {
    match corner {
        RadarCorner::TopLeft => Text::CornerTopLeft,
        RadarCorner::TopRight => Text::CornerTopRight,
        RadarCorner::BottomLeft => Text::CornerBottomLeft,
        RadarCorner::BottomRight => Text::CornerBottomRight,
    }
}

/// The radar: on/off, the level plan, what it shows, and its range, size and corner.
fn radar(ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let mut radar = ctx.cheat.radar;
    ui.checkbox(ctx.t(Text::RadarEnable), &mut radar.enabled);
    ctx.tooltip(Text::RadarHint);
    if radar.enabled {
        ui.checkbox(ctx.t(Text::RadarMap), &mut radar.show_map);
        ctx.tooltip(Text::RadarMapHint);
        ui.checkbox(ctx.t(Text::RadarRotate), &mut radar.rotate);
        for (label, value) in [
            (Text::RadarEnemies, &mut radar.show_enemies),
            (Text::RadarPlayers, &mut radar.show_players),
            (Text::RadarHeads, &mut radar.show_heads),
            (Text::RadarValuables, &mut radar.show_valuables),
            (Text::RadarItems, &mut radar.show_items),
        ] {
            ui.checkbox(ctx.t(label), value);
        }
        let display = format!("{} {}", radar.range, ctx.t(Text::Meters));
        ctx.slider(
            Text::RadarRange,
            *RADAR_RANGE.start(),
            *RADAR_RANGE.end(),
            &mut radar.range,
            &display,
        );
        let display = format!("{} px", radar.size);
        ctx.slider(
            Text::RadarSize,
            *RADAR_SIZE.start(),
            *RADAR_SIZE.end(),
            &mut radar.size,
            &display,
        );
        radar.corner = enum_combo(
            ctx,
            Text::RadarCornerLabel,
            &RadarCorner::ALL,
            radar.corner,
            radar_corner_label,
        );
    }
    ctx.cheat.radar = radar;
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
                ui.same_line();
                freeze_hotkey(ctx, menu);
                let can_activate = view.in_game && view.extraction_active == Some(false);
                if ctx.wide_button(ctx.t(Text::ActivateNext), can_activate) {
                    push_command(Command::ActivateNextExtraction);
                }
                pack_valuables(ctx);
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

/// "Items": guns, the fourth inventory slot, cosmetic boxes and item spawning.
pub(super) fn items(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, menu| {
            let ui = ctx.ui;
            if ctx.section(Text::Guns) {
                let mut items = ctx.cheat.items;
                ctx.host_checkbox(Text::MaxBatteryGun, &mut items.inf_battery);
                ui.checkbox(ctx.t(Text::LaserCrosshair), &mut items.laser);
                ctx.cheat.items = items;
            }
            if ctx.section(Text::InventoryHeader) {
                let mut items = ctx.cheat.items;
                ui.checkbox(ctx.t(Text::ExtraSlot), &mut items.extra_slot);
                ctx.tooltip(Text::ExtraSlotHint);
                ctx.cheat.items = items;
                ui.same_line();
                toggle_hotkey(
                    ctx,
                    menu,
                    HotkeyTarget::ExtraSlot,
                    Text::ExtraSlotHotkeyHint,
                );
            }
            cosmetic_boxes(ctx, menu);
        },
        |ctx, menu| {
            let ui = ctx.ui;
            let view = ctx.view;
            if ctx.section(Text::Visuals) {
                let mut items = ctx.cheat.items;
                ctx.esp_mode("###item_esp", &mut items.esp_mode);
                ctx.tooltip(Text::ItemEspHint);
                let display = format!("{} {}", items.esp_distance, ctx.t(Text::Meters));
                ctx.slider(
                    Text::DisplayDistance,
                    5,
                    500,
                    &mut items.esp_distance,
                    &display,
                );
                ctx.cheat.items = items;
            }
            if ctx.section(Text::DiscountHeader) {
                shop_discount(ctx, menu);
            }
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

/// The shop discount: the item it applies to, the discount size, and the button with its hotkey.
fn shop_discount(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    match &ctx.view.discount {
        Some(target) => {
            let whose = if target.held {
                Text::DiscountHeld
            } else {
                Text::DiscountLast
            };
            ui.text(format!(
                "{}: {} (${}K)",
                ctx.t(whose),
                target.name,
                target.value
            ));
        }
        None => ui.text_disabled(ctx.t(Text::DiscountNone)),
    }
    let mut items = ctx.cheat.items;
    ui.checkbox(ctx.t(Text::DiscountRandom), &mut items.discount_random);
    if !items.discount_random {
        let display = format!("{}%", items.discount_percent);
        ctx.slider(
            Text::DiscountPercent,
            *DISCOUNT_PERCENT_RANGE.start(),
            *DISCOUNT_PERCENT_RANGE.end(),
            &mut items.discount_percent,
            &display,
        );
    }
    ctx.cheat.items = items;
    {
        let enabled = ctx.host_in_game() && ctx.view.discount.is_some();
        let _disabled = ui.begin_disabled(!enabled);
        if ui.button(ctx.t(Text::DiscountButton)) {
            push_command(Command::DiscountShopItem);
        }
    }
    ctx.tooltip(Text::DiscountHint);
    ui.same_line();
    let _disabled = ui.begin_disabled(ctx.view.is_client);
    toggle_hotkey(ctx, menu, HotkeyTarget::Discount, Text::DiscountHotkeyHint);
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
            if ctx.wide_button(ctx.t(Text::RevealMap), ctx.view.in_game) {
                push_command(Command::RevealMap);
            }
            ctx.tooltip(Text::RevealMapHint);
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

/// Packing valuables onto the extraction platform: the button, its progress and the area outline.
fn pack_valuables(ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let view = ctx.view;
    let working = view.pack == PackView::Working;
    let can_pack = ctx.host_in_game() && view.extraction_active == Some(true) && !working;
    if ctx.wide_button(ctx.t(Text::PackValuables), can_pack) {
        push_command(Command::PackValuables);
    }
    ctx.tooltip(Text::PackValuablesHint);
    match view.pack {
        PackView::Idle => {}
        PackView::Working => ui.text_disabled(ctx.t(Text::Packing)),
        PackView::Done { placed, total } => {
            ui.text_disabled(format!("{}: {placed} / {total}", ctx.t(Text::Packed)));
        }
        PackView::NoPoint => ui.text_disabled(ctx.t(Text::PackNoPoint)),
    }
    let mut extraction = ctx.cheat.extraction;
    ui.checkbox(ctx.t(Text::ShowPackZone), &mut extraction.show_pack_zone);
    ctx.tooltip(Text::ShowPackZoneHint);
    ctx.cheat.extraction = extraction;
}

/// The "freeze extraction" hotkey button, disabled on clients.
fn freeze_hotkey(ctx: &TabContext<'_>, menu: &mut Menu) {
    let _disabled = ctx.ui.begin_disabled(ctx.view.is_client);
    toggle_hotkey(
        ctx,
        menu,
        HotkeyTarget::FreezeExtraction,
        Text::FreezeHotkeyHint,
    );
}

/// The setting that stores a toggle hotkey; `None` for the menu hotkey, which has its own wide button in the settings tab and cannot be removed.
fn toggle_hotkey_field(app: &mut settings::AppSettings, target: HotkeyTarget) -> Option<&mut i32> {
    match target {
        HotkeyTarget::FreezeExtraction => Some(&mut app.freeze_extraction_key),
        HotkeyTarget::Freecam => Some(&mut app.freecam_key),
        HotkeyTarget::Aimbot => Some(&mut app.aimbot_key),
        HotkeyTarget::Cinematic => Some(&mut app.cinematic_key),
        HotkeyTarget::Discount => Some(&mut app.discount_key),
        HotkeyTarget::ExtraSlot => Some(&mut app.extra_slot_key),
        HotkeyTarget::Menu => None,
    }
}

/// A small button with a toggle hotkey: a click starts capturing a new key (Escape cancels), and the small button after it removes the hotkey.
fn toggle_hotkey(ctx: &TabContext<'_>, menu: &mut Menu, target: HotkeyTarget, hint: Text) {
    let ui = ctx.ui;
    let mut app = settings::app();
    let Some(key) = toggle_hotkey_field(&mut app, target).map(|key| *key) else {
        return;
    };
    let label = if menu.capturing == Some(target) {
        ctx.t(Text::PressAnyKey).to_owned()
    } else if key == 0 {
        ctx.t(Text::NoHotkey).to_owned()
    } else {
        input::hotkey_name(key)
    };
    if ui.small_button(format!("{label}###hotkey_{target:?}")) {
        menu.capturing = Some(target);
    }
    ctx.tooltip(hint);
    if key != 0 {
        ui.same_line();
        if ui.small_button(format!("X###clear_hotkey_{target:?}")) {
            if let Some(key) = toggle_hotkey_field(&mut app, target) {
                *key = 0;
            }
            settings::set_app(app);
            save_app_settings();
        }
        ctx.tooltip(Text::ClearHotkey);
    }
}

fn aim_mode_label(mode: AimMode) -> Text {
    match mode {
        AimMode::Camera => Text::AimModeCamera,
        AimMode::Weapon => Text::AimModeWeapon,
        AimMode::Rotate => Text::AimModeRotate,
    }
}

fn aim_target_label(target: AimTarget) -> Text {
    match target {
        AimTarget::Nearest => Text::TargetNearest,
        AimTarget::MostHealth => Text::TargetMostHealth,
        AimTarget::Custom => Text::TargetCustom,
    }
}

/// A combo over `all` labelled `label`; returns the picked value.
fn enum_combo<T: Copy + PartialEq>(
    ctx: &TabContext<'_>,
    label: Text,
    all: &[T],
    value: T,
    name: impl Fn(T) -> Text,
) -> T {
    let names: Vec<&str> = all.iter().map(|v| ctx.t(name(*v))).collect();
    let mut index = all.iter().position(|v| *v == value).unwrap_or(0);
    if ctx.ui.combo_simple_string(ctx.t(label), &mut index, &names) {
        if let Some(&picked) = all.get(index) {
            return picked;
        }
    }
    value
}

/// "Aimbot": aiming at enemies with ranged weapons, and the custom target order.
pub(super) fn aimbot(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, menu| {
            let ui = ctx.ui;
            if !ctx.section(Text::Aimbot) {
                return;
            }
            let mut aim = ctx.cheat.aimbot;
            ui.checkbox(ctx.t(Text::AimbotEnable), &mut aim.enabled);
            ctx.tooltip(Text::AimbotEnableHint);
            ui.text(format!("{}:", ctx.t(Text::AimKey)));
            ui.same_line();
            toggle_hotkey(ctx, menu, HotkeyTarget::Aimbot, Text::AimKeyHint);
            // Clients are offered only the modes that work for them.
            let modes: Vec<AimMode> = AimMode::ALL
                .into_iter()
                .filter(|mode| !(ctx.view.is_client && mode.host_only()))
                .collect();
            aim.mode = enum_combo(ctx, Text::AimMode, &modes, aim.mode, aim_mode_label);
            ctx.tooltip(Text::AimModeHint);
            aim.target = enum_combo(
                ctx,
                Text::AimTargetLabel,
                &AimTarget::ALL,
                aim.target,
                aim_target_label,
            );
            ctx.tooltip(Text::AimTargetHint);
            let display = format!("{}°", aim.fov);
            ctx.slider(
                Text::AimFov,
                *AIM_FOV_RANGE.start(),
                *AIM_FOV_RANGE.end(),
                &mut aim.fov,
                &display,
            );
            ctx.tooltip(Text::AimFovHint);
            ui.checkbox(ctx.t(Text::ShowAimFov), &mut aim.show_fov);
            aim_distance(ctx, &mut aim);
            {
                // Only the camera mode is smoothed by the menu; the weapon modes are smoothed by the game physics.
                let _disabled = ui.begin_disabled(aim.mode != AimMode::Camera);
                let display = aim.smooth.to_string();
                ctx.slider(
                    Text::AimSmooth,
                    *AIM_SMOOTH_RANGE.start(),
                    *AIM_SMOOTH_RANGE.end(),
                    &mut aim.smooth,
                    &display,
                );
            }
            ctx.tooltip(Text::AimSmoothHint);
            ui.checkbox(ctx.t(Text::AimVisibleOnly), &mut aim.visible_only);
            ctx.tooltip(Text::AimVisibleOnlyHint);
            ui.checkbox(ctx.t(Text::NoRecoil), &mut aim.no_recoil);
            ctx.tooltip(Text::NoRecoilHint);
            ctx.cheat.aimbot = aim;
        },
        aim_order,
    );
}

/// The weapon range and the optional distance limit; the slider and its notes show only while the limit is on.
fn aim_distance(ctx: &TabContext<'_>, aim: &mut settings::AimbotSettings) {
    let ui = ctx.ui;
    let range = ctx.view.gun_range;
    let shown = range.map_or_else(
        || "-".to_owned(),
        |range| format!("{range:.0} {}", ctx.t(Text::Meters)),
    );
    ui.text(format!("{}: {shown}", ctx.t(Text::GunRange)));
    ctx.tooltip(Text::GunRangeHint);
    ui.checkbox(ctx.t(Text::LimitDistance), &mut aim.limit_distance);
    ctx.tooltip(Text::LimitDistanceHint);
    if !aim.limit_distance {
        return;
    }
    let display = format!("{} {}", aim.max_distance, ctx.t(Text::Meters));
    ctx.slider(
        Text::MaxDistance,
        *AIM_DISTANCE_RANGE.start(),
        *AIM_DISTANCE_RANGE.end(),
        &mut aim.max_distance,
        &display,
    );
    // The setting is clamped to 5..=300, so the conversion is exact.
    if range.is_some_and(|range| aim.max_distance as f32 > range) {
        ui.text_colored([1.0, 0.75, 0.2, 1.0], ctx.t(Text::BeyondGunRange));
    }
}

/// The custom target order: available enemy types on the left, the aiming order on the right, moved between them with arrow buttons.
fn aim_order(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    if !ctx.section(Text::AimOrder) {
        return;
    }
    ui.text_disabled(ctx.t(Text::AimOrderHint));
    let mut order = settings::aim_priority();
    let available: Vec<&String> = ctx
        .view
        .enemy_types
        .iter()
        .filter(|name| !order.iter().any(|entry| entry.name == **name))
        .collect();
    if menu
        .aim_type_selected
        .as_ref()
        .is_some_and(|name| !available.contains(&name))
    {
        menu.aim_type_selected = None;
    }
    if menu
        .aim_order_selected
        .is_some_and(|row| row >= order.len())
    {
        menu.aim_order_selected = None;
    }

    let style = ui.clone_style();
    let spacing = style.item_spacing[0];
    let buttons = ui.frame_height() + spacing;
    let width = ((ui.content_region_avail()[0] - buttons - spacing) / 2.0).max(60.0);
    let height = ui.content_region_avail()[1].max(160.0);

    ui.group(|| {
        ui.text(ctx.t(Text::EnemyTypes));
        ui.child_window("##aim_types")
            .size([width, height - ui.frame_height_with_spacing()])
            .border(true)
            .build(|| {
                if available.is_empty() && order.is_empty() {
                    ui.text_disabled(ctx.t(Text::AimTypesEmpty));
                }
                for name in &available {
                    let selected = menu.aim_type_selected.as_ref() == Some(*name);
                    if ui
                        .selectable_config(format!("{name}###aim_type_{name}"))
                        .selected(selected)
                        .build()
                    {
                        menu.aim_type_selected = Some((*name).clone());
                    }
                }
            });
    });
    ui.same_line();

    let mut changed = false;
    ui.group(|| {
        // Lines the buttons up with the lists below their captions.
        ui.dummy([0.0, ui.frame_height_with_spacing() + ui.text_line_height()]);
        let add = menu.aim_type_selected.is_some();
        let picked = menu.aim_order_selected;
        let button = |id: &str, direction: Direction, enabled: bool| {
            let _disabled = ui.begin_disabled(!enabled);
            ui.arrow_button(id, direction)
        };
        if button("##aim_add", Direction::Right, add) {
            if let Some(name) = menu.aim_type_selected.take() {
                order.push(AimPriority {
                    name,
                    enabled: true,
                });
                menu.aim_order_selected = Some(order.len() - 1);
                changed = true;
            }
        }
        ctx.tooltip(Text::AimAdd);
        if button("##aim_remove", Direction::Left, picked.is_some()) {
            if let Some(row) = picked.filter(|&row| row < order.len()) {
                let entry = order.remove(row);
                menu.aim_type_selected = Some(entry.name);
                menu.aim_order_selected = None;
                changed = true;
            }
        }
        ctx.tooltip(Text::AimRemove);
        if button("##aim_up", Direction::Up, picked.is_some_and(|row| row > 0)) {
            if let Some(row) = picked.filter(|&row| row > 0 && row < order.len()) {
                order.swap(row, row - 1);
                menu.aim_order_selected = Some(row - 1);
                changed = true;
            }
        }
        ctx.tooltip(Text::AimUp);
        if button(
            "##aim_down",
            Direction::Down,
            picked.is_some_and(|row| row + 1 < order.len()),
        ) {
            if let Some(row) = picked.filter(|&row| row + 1 < order.len()) {
                order.swap(row, row + 1);
                menu.aim_order_selected = Some(row + 1);
                changed = true;
            }
        }
        ctx.tooltip(Text::AimDown);
    });
    ui.same_line();

    ui.group(|| {
        ui.text(ctx.t(Text::AimQueue));
        ui.child_window("##aim_queue")
            .size([0.0, height - ui.frame_height_with_spacing()])
            .border(true)
            .build(|| {
                for (row, entry) in order.iter_mut().enumerate() {
                    if ui.checkbox(format!("###aim_on_{row}"), &mut entry.enabled) {
                        changed = true;
                    }
                    ui.same_line();
                    let label = format!("{}. {}###aim_row_{row}", row + 1, entry.name);
                    let color = if entry.enabled {
                        ui.style_color(StyleColor::Text)
                    } else {
                        ui.style_color(StyleColor::TextDisabled)
                    };
                    let _color = ui.push_style_color(StyleColor::Text, color);
                    if ui
                        .selectable_config(label)
                        .selected(menu.aim_order_selected == Some(row))
                        .build()
                    {
                        menu.aim_order_selected = Some(row);
                    }
                }
            });
    });
    if changed {
        settings::set_aim_priority(order);
    }
}

/// The lobby size: the current one, and the optional size the mod keeps; the slider shows only while it is on.
fn lobby(ctx: &mut TabContext<'_>) {
    let ui = ctx.ui;
    let current = ctx
        .view
        .max_players
        .map_or_else(|| "-".to_owned(), |(current, _)| current.to_string());
    ui.text(format!("{}: {current}", ctx.t(Text::CurrentMaxPlayers)));
    let mut lobby = ctx.cheat.lobby;
    {
        let _disabled = ui.begin_disabled(ctx.view.is_client);
        ui.checkbox(ctx.t(Text::LimitPlayers), &mut lobby.limit_players);
    }
    ctx.tooltip(Text::LimitPlayersHint);
    if lobby.limit_players {
        let _disabled = ui.begin_disabled(ctx.view.is_client);
        let display = lobby.max_players.to_string();
        ctx.slider(
            Text::MaxPlayers,
            *MAX_PLAYERS_RANGE.start(),
            *MAX_PLAYERS_RANGE.end(),
            &mut lobby.max_players,
            &display,
        );
        // Photon may allow fewer players than asked for; the game caps the size at its limit.
        if let Some((_, limit)) = ctx
            .view
            .max_players
            .filter(|&(_, limit)| lobby.max_players > limit)
        {
            ui.text_colored(
                [1.0, 0.75, 0.2, 1.0],
                format!("{}: {limit}", ctx.t(Text::PhotonPlayerLimit)),
            );
        }
    }
    ctx.cheat.lobby = lobby;
}

/// "Miscellaneous": truck, save files, lobby size and currency.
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
            if ctx.section(Text::Saves) {
                ui.checkbox(ctx.t(Text::UnlimitedSaves), &mut ctx.cheat.saves.unlimited);
                ctx.tooltip(Text::UnlimitedSavesHint);
            }
            if ctx.section(Text::Lobby) {
                lobby(ctx);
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

/// How often the backup list is re-read from disk while its section is shown, so files added or removed by hand appear.
const BACKUP_LIST_REFRESH: Duration = Duration::from_secs(2);
/// How long a backup operation result stays on screen; longer than profile results because it shows file names.
const BACKUP_STATUS_DURATION: Duration = Duration::from_secs(6);
/// Color of warnings in the menu, such as a running client timer.
const WARNING_COLOR: [f32; 4] = [1.0, 0.8, 0.2, 1.0];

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
    /// Hides cosmetics whose development stage is not `Finalized`.
    hide_unfinished: bool,
}

impl CosmeticFilter {
    /// Whether a catalog entry is listed.
    fn matches(&self, info: &CosmeticInfo, unlocked: bool) -> bool {
        !(self.hide_unfinished && info.stage != CosmeticStage::Finalized)
            && (self.rarity == 0 || self.rarity == info.rarity + 1)
            && !(self.only_locked && unlocked)
            && (self.query.is_empty()
                || info.name.to_lowercase().contains(&self.query)
                || info.type_name.to_lowercase().contains(&self.query))
    }
}

/// Modifier keys held during a click.
#[derive(Clone, Copy, Debug, Default)]
struct Modifiers {
    ctrl: bool,
    shift: bool,
}

/// Updates a list selection after a click on row `clicked`, the way file lists do.
///
/// A plain click selects only that row, Ctrl toggles it, Shift selects the rows between the anchor and it, and Ctrl+Shift adds that range to the selection.
/// `rows` is the displayed order. Rows rejected by `selectable` are never selected, but clicking them still moves the anchor.
/// The anchor stays put during Shift clicks, so a range can be resized from the same row.
fn select_click(
    selection: &mut BTreeSet<usize>,
    anchor: &mut Option<usize>,
    rows: &[usize],
    clicked: usize,
    modifiers: Modifiers,
    selectable: impl Fn(usize) -> bool,
) {
    let position = |row: usize| rows.iter().position(|&r| r == row);
    let range = if modifiers.shift {
        anchor.and_then(position).zip(position(clicked))
    } else {
        None
    };
    if let Some((from, to)) = range {
        if !modifiers.ctrl {
            selection.clear();
        }
        let span = rows.get(from.min(to)..=from.max(to)).unwrap_or(&[]);
        selection.extend(span.iter().copied().filter(|&row| selectable(row)));
        return;
    }

    if modifiers.ctrl {
        if selectable(clicked) && !selection.remove(&clicked) {
            selection.insert(clicked);
        }
    } else {
        selection.clear();
        if selectable(clicked) {
            selection.insert(clicked);
        }
    }
    *anchor = Some(clicked);
}

/// "Cosmetics": skins, tokens, backups of the collection.
pub(super) fn cosmetics(menu: &mut Menu, ctx: &mut TabContext<'_>) {
    split(
        ctx,
        menu,
        |ctx, menu| {
            cosmetic_tokens(ctx, menu);
            cosmetic_backups(ctx, menu);
            cosmetic_collection(ctx);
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

/// Backing up the game's cosmetics save file and restoring a backup.
fn cosmetic_backups(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    if let Some(result) = take_backup_result() {
        let message = match result {
            BackupResult::Created(name) => format!("{}: {name}", ctx.t(Text::BackupCreated)),
            BackupResult::Restored { name, previous } => {
                let mut message = format!("{}: {name}", ctx.t(Text::BackupRestored));
                if let Some(previous) = previous {
                    message.push_str(&format!("\n{}: {previous}", ctx.t(Text::PreviousSavedAs)));
                }
                message
            }
            BackupResult::Failed(error) => format!("{}: {error}", ctx.t(Text::Failed)),
        };
        menu.backup_status = Some((message, Instant::now()));
        menu.backups_listed = None;
    }
    if !ctx.section(Text::Backup) {
        return;
    }
    if menu
        .backups_listed
        .is_none_or(|listed| listed.elapsed() >= BACKUP_LIST_REFRESH)
    {
        menu.backups = backup::list();
        menu.backups_listed = Some(Instant::now());
    }

    let loaded = ctx.view.cosmetics.is_some();
    if ctx.wide_button(ctx.t(Text::BackupCreate), loaded) {
        push_command(Command::BackupCosmetics);
    }
    if ctx.wide_button(ctx.t(Text::OpenBackupFolder), true) {
        if let Err(error) = backup::open_dir() {
            crate::log_warn!("failed to open the backup folder: {error}");
            menu.backup_status =
                Some((format!("{}: {error}", ctx.t(Text::Failed)), Instant::now()));
        }
    }

    let restore = ctx.t(Text::Restore);
    ctx.combo(
        "###backup",
        &mut menu.selected_backup,
        &menu.backups,
        restore,
    );
    ui.same_line();
    {
        let _disabled = ui.begin_disabled(!loaded || menu.backups.is_empty());
        if ui.button(format!("{restore}###restore_backup")) {
            if let Some(name) = menu.backups.get(menu.selected_backup) {
                push_command(Command::RestoreCosmetics(name.clone()));
            }
        }
    }
    ctx.tooltip(Text::RestoreHint);

    if let Some((text, since)) = &menu.backup_status {
        if since.elapsed() < BACKUP_STATUS_DURATION {
            ui.text_wrapped(text);
        } else {
            menu.backup_status = None;
        }
    }
}

/// Unlocking or resetting the whole collection.
fn cosmetic_collection(ctx: &mut TabContext<'_>) {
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
}

/// Cosmetic boxes in the level: spawn attempts and mode, ESP, teleporting and spawning a box.
fn cosmetic_boxes(ctx: &mut TabContext<'_>, menu: &mut Menu) {
    let ui = ctx.ui;
    if !ctx.section(Text::CosmeticBoxes) {
        return;
    }
    if let Some(limit) = ctx.view.box_limit {
        let counted = match limit.limit {
            Some(max) => format!("{}: {} / {max}", ctx.t(Text::BoxesCounted), limit.extracted),
            None => format!(
                "{}: {} ({})",
                ctx.t(Text::BoxesCounted),
                limit.extracted,
                ctx.t(Text::BoxesNoLimit)
            ),
        };
        ui.text(counted);
        ctx.tooltip(Text::BoxLimitHint);
        ui.text(format!(
            "{}: {} / {}",
            ctx.t(Text::BoxGameLimit),
            limit.game_limit,
            limit.max_limit
        ));
        ctx.tooltip(Text::BoxLimitHint);
        if limit.cooldown > 0.0 {
            ui.text_colored(
                WARNING_COLOR,
                format!("{}: {:.0} s", ctx.t(Text::BoxCooldown), limit.cooldown),
            );
            ctx.tooltip(Text::BoxCooldownHint);
        }
    }
    let mut cosmetics = ctx.cheat.cosmetics;
    ui.checkbox(
        ctx.t(Text::RemoveCosmeticLimit),
        &mut cosmetics.remove_limit,
    );
    ctx.tooltip(Text::RemoveCosmeticLimitHint);
    {
        let _disabled = ui.begin_disabled(ctx.view.is_client);
        let names: Vec<&str> = BoxSpawn::ALL
            .iter()
            .map(|mode| ctx.t(box_spawn_label(*mode)))
            .collect();
        let mut index = BoxSpawn::ALL
            .iter()
            .position(|mode| *mode == cosmetics.box_spawn)
            .unwrap_or(0);
        if ui.combo_simple_string(ctx.t(Text::BoxSpawn), &mut index, &names) {
            if let Some(&mode) = BoxSpawn::ALL.get(index) {
                cosmetics.box_spawn = mode;
            }
        }
    }
    ctx.tooltip(Text::BoxSpawnHint);
    ctx.esp_mode("###box_esp", &mut cosmetics.esp_mode);
    ctx.tooltip(Text::BoxEspHint);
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
        ctx.t(Text::HideUnfinished),
        &mut menu.cosmetic_hide_unfinished,
    );
    ctx.tooltip(Text::UnfinishedHint);

    let filter = CosmeticFilter {
        query: menu.cosmetic_search.trim().to_lowercase(),
        rarity: menu.cosmetic_rarity_filter,
        only_locked: menu.cosmetic_only_locked,
        hide_unfinished: menu.cosmetic_hide_unfinished,
    };
    let unlocked = |index: usize| cosmetics.is_unlocked(index);
    // Unlocked or vanished entries cannot be unlocked, so they leave the selection.
    let len = cosmetics.catalog.len();
    menu.selected_cosmetics
        .retain(|&index| index < len && !unlocked(index));
    let visible: Vec<usize> = cosmetics
        .catalog
        .iter()
        .enumerate()
        .filter(|(index, info)| filter.matches(info, unlocked(*index)))
        .map(|(index, _)| index)
        .collect();

    let (select_all, clear) = ctx.button_pair(
        (
            ctx.t(Text::SelectShown),
            visible.iter().any(|&index| !unlocked(index)),
        ),
        (
            ctx.t(Text::ClearSelection),
            !menu.selected_cosmetics.is_empty(),
        ),
    );
    if select_all {
        menu.selected_cosmetics
            .extend(visible.iter().copied().filter(|&index| !unlocked(index)));
    }
    if clear {
        menu.selected_cosmetics.clear();
    }

    // The list fills the column, leaving one row for the unlock button.
    let footer = ui.frame_height_with_spacing();
    let mut clicked = None;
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
                if info.stage != CosmeticStage::Finalized {
                    label.push_str(&format!(" [{}]", info.stage.label()));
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
                    .selected(menu.selected_cosmetics.contains(&index))
                    .build()
                {
                    clicked = Some(index);
                }
            }
        });
    if let Some(index) = clicked {
        // The real key state is read directly, so the selection does not depend on how hudhook tracks modifiers behind the blocked game input.
        let modifiers = Modifiers {
            ctrl: input::is_key_down(VK_CONTROL),
            shift: input::is_key_down(VK_SHIFT),
        };
        select_click(
            &mut menu.selected_cosmetics,
            &mut menu.cosmetic_anchor,
            &visible,
            index,
            modifiers,
            |index| !unlocked(index),
        );
    }

    let count = menu.selected_cosmetics.len();
    let label = format!(
        "{} ({count})###unlock_selected",
        ctx.t(Text::UnlockSelected)
    );
    if ctx.wide_button(&label, count > 0) {
        push_command(Command::UnlockCosmetics(
            menu.selected_cosmetics.iter().copied().collect(),
        ));
        menu.selected_cosmetics.clear();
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
        let hotkey = if menu.capturing == Some(HotkeyTarget::Menu) {
            ctx.t(Text::PressAnyKey).to_owned()
        } else {
            input::hotkey_name(app.menu_key)
        };
        let width = ui.calc_item_width();
        if ui.button_with_size(format!("{hotkey}###hotkey"), [width, 0.0]) {
            menu.capturing = Some(HotkeyTarget::Menu);
        }
        ui.same_line();
        ui.text(ctx.t(Text::MenuHotkey));
        ui.checkbox(ctx.t(Text::DarkenBackground), &mut app.darken_background);
        ui.checkbox(ctx.t(Text::CloseOnEscape), &mut app.close_on_escape);
        if ctx.wide_button(ctx.t(Text::ResetWindow), true) {
            let mut current = settings::app();
            current.menu_window = None;
            settings::set_app(current);
            save_app_settings();
            menu.restore_window = true;
        }
        ctx.tooltip(Text::ResetWindowHint);
    }

    if ctx.section(Text::EspColors) {
        let colors = &mut app.esp_colors;
        let sizes = &mut app.esp_text_sizes;
        // Groups with text labels get a size slider right under their color.
        let groups: [(Text, &mut [f32; 4], Option<&mut f32>); 8] = [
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
            (Text::ColorHeads, &mut colors.heads, None),
            (Text::ColorItems, &mut colors.items, Some(&mut sizes.items)),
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
        // Cosmetic boxes are colored by rarity, so they only have a text size.
        ui.text(ctx.t(Text::ColorBoxes));
        ctx.tooltip(Text::BoxEspHint);
        {
            let _id = ui.push_id("box_text_size");
            ui.indent();
            ui.slider_config(
                ctx.t(Text::LabelSize),
                *ESP_TEXT_SIZE_RANGE.start(),
                *ESP_TEXT_SIZE_RANGE.end(),
            )
            .display_format("%.0f px")
            .build(&mut sizes.boxes);
            ui.unindent();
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
        current.close_on_escape = app.close_on_escape;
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

    /// Columns a line takes, counting wide characters as two.
    fn columns(line: &str) -> usize {
        line.chars()
            .map(|c| if lang::in_base_font(c) { 1 } else { 2 })
            .sum()
    }

    #[test]
    fn hints_wrap_at_spaces_within_the_width() {
        let text = "Камера: поворачивает взгляд, а игра направляет оружие туда, куда вы смотрите; работает у всех";
        let wrapped = wrap_hint(text, 30);
        assert!(wrapped.lines().all(|line| columns(line) <= 30), "{wrapped}");
        assert!(
            wrapped
                .lines()
                .all(|line| !line.starts_with(' ') && !line.ends_with(' '))
        );
        assert_eq!(wrapped.replace('\n', " "), text);
    }

    #[test]
    fn long_words_and_breaks_are_kept() {
        assert_eq!(
            wrap_hint("a supercalifragilistic b", 10),
            "a\nsupercalifragilistic\nb"
        );
        assert_eq!(wrap_hint("one\ntwo three", 20), "one\ntwo three");
        assert_eq!(wrap_hint("short", 75), "short");
    }

    #[test]
    fn wide_characters_take_two_columns_and_break_anywhere() {
        let wrapped = wrap_hint("镜头：转动视角，游戏会把武器指向你看的地方", 10);
        assert!(wrapped.lines().all(|line| columns(line) <= 10), "{wrapped}");
        assert_eq!(
            wrapped.replace('\n', ""),
            "镜头：转动视角，游戏会把武器指向你看的地方"
        );
        // A Latin word next to wide characters stays whole.
        assert_eq!(wrap_hint("使用 Mouse4 键", 8), "使用\nMouse4\n键");
    }

    fn info(name: &str, type_name: &str, rarity: usize, stage: CosmeticStage) -> CosmeticInfo {
        CosmeticInfo {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            rarity,
            stage,
        }
    }

    #[test]
    fn cosmetic_filter_applies_every_condition() {
        let mut filter = CosmeticFilter {
            query: String::new(),
            rarity: 0,
            only_locked: false,
            hide_unfinished: false,
        };
        let hat = info("Top Hat", "Hat", 2, CosmeticStage::Finalized);
        let draft = info("Draft", "Hat", 0, CosmeticStage::Wip);
        assert!(filter.matches(&hat, true));
        assert!(filter.matches(&draft, false));
        filter.hide_unfinished = true;
        assert!(!filter.matches(&draft, false));
        assert!(filter.matches(&hat, false));

        filter.query = "hat".to_owned();
        assert!(filter.matches(&hat, false));
        let glasses = info("Glasses", "Eyewear", 2, CosmeticStage::Finalized);
        assert!(!filter.matches(&glasses, false));

        filter.rarity = 3;
        assert!(filter.matches(&hat, false));
        filter.rarity = 1;
        assert!(!filter.matches(&hat, false));

        filter.rarity = 0;
        filter.only_locked = true;
        assert!(!filter.matches(&hat, true));
        assert!(filter.matches(&hat, false));
    }

    #[test]
    fn list_selection_follows_ctrl_and_shift() {
        // Rows in display order; row 30 cannot be selected.
        let rows = [10, 20, 30, 40, 50];
        let selectable = |row: usize| row != 30;
        let plain = Modifiers::default();
        let ctrl = Modifiers {
            ctrl: true,
            shift: false,
        };
        let shift = Modifiers {
            ctrl: false,
            shift: true,
        };
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
        };
        let mut selection = BTreeSet::new();
        let mut anchor = None;
        let mut click = |row, modifiers| {
            select_click(
                &mut selection,
                &mut anchor,
                &rows,
                row,
                modifiers,
                selectable,
            );
            selection.iter().copied().collect::<Vec<_>>()
        };

        assert_eq!(click(20, plain), [20]);
        assert_eq!(click(40, plain), [40]);
        assert_eq!(click(10, ctrl), [10, 40]);
        assert_eq!(click(40, ctrl), [10]);
        // The anchor is 40 now: Shift selects 40..10 and skips the unselectable row.
        assert_eq!(click(10, shift), [10, 20, 40]);
        // The anchor stays at 40 during Shift clicks.
        assert_eq!(click(50, shift), [40, 50]);
        assert_eq!(click(20, plain), [20]);
        assert_eq!(click(50, ctrl_shift), [20, 40, 50]);
        // A plain click on an unselectable row clears the selection but becomes the anchor.
        assert_eq!(click(30, plain), Vec::<usize>::new());
        assert_eq!(click(50, shift), [40, 50]);
    }
}
