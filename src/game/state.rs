//! Data exchanged between the Unity main thread and the render thread.
//!
//! The render thread never touches managed objects. Instead:
//! - the main thread publishes a [`GameView`] snapshot and an [`EspFrame`] every frame;
//! - the UI pushes [`Command`]s, which the main thread executes on its next frame.
//!
//! Objects are referred to by opaque [`ObjectId`]s (pointer values). The main thread checks that an id still refers to a live object before using it.

use std::sync::{Arc, Mutex, PoisonError};

/// Opaque identity of a managed object, valid only for comparison on the main thread.
pub(crate) type ObjectId = usize;

/// Upgrade types recognised by the suffix of their item asset name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpgradeKind {
    Rest,
    Jump,
    Range,
    SprintSpeed,
    Stamina,
    Strength,
    Launch,
    Wings,
    Health,
    PlayersCount,
    Climb,
    HeadBattery,
}

impl UpgradeKind {
    /// All kinds, in the order of [`crate::settings::UpgradeSettings::flags_mut`].
    pub(crate) const ALL: [UpgradeKind; 12] = [
        UpgradeKind::Rest,
        UpgradeKind::Jump,
        UpgradeKind::Range,
        UpgradeKind::SprintSpeed,
        UpgradeKind::Stamina,
        UpgradeKind::Strength,
        UpgradeKind::Launch,
        UpgradeKind::Wings,
        UpgradeKind::Health,
        UpgradeKind::PlayersCount,
        UpgradeKind::Climb,
        UpgradeKind::HeadBattery,
    ];

    /// Suffix of the item asset name that identifies the kind.
    fn suffix(self) -> &'static str {
        match self {
            UpgradeKind::Rest => "Rest",
            UpgradeKind::Jump => "Jump",
            UpgradeKind::Range => "Range",
            UpgradeKind::SprintSpeed => "Speed",
            UpgradeKind::Stamina => "Energy",
            UpgradeKind::Strength => "Strength",
            UpgradeKind::Launch => "Launch",
            UpgradeKind::Wings => "Wings",
            UpgradeKind::Health => "Health",
            UpgradeKind::PlayersCount => "Count",
            UpgradeKind::Climb => "Climb",
            UpgradeKind::HeadBattery => "Battery",
        }
    }

    /// Recognises an upgrade by its item asset name.
    pub(crate) fn from_asset_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| name.ends_with(kind.suffix()))
    }

    /// Position in [`UpgradeKind::ALL`].
    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|&k| k == self).unwrap_or(0)
    }
}

/// Medkit sizes recognised by the suffix of their item asset name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HealthPackKind {
    Small,
    Medium,
    Large,
}

impl HealthPackKind {
    /// Recognises a medkit by its item asset name.
    pub(crate) fn from_asset_name(name: &str) -> Option<Self> {
        [Self::Small, Self::Medium, Self::Large]
            .into_iter()
            .find(|kind| {
                name.ends_with(match kind {
                    Self::Small => "Small",
                    Self::Medium => "Medium",
                    Self::Large => "Large",
                })
            })
    }
}

/// Cosmetic box rarities, by index in `ValuableDirector.cosmeticWorldObjectSetups`.
pub(crate) const COSMETIC_RARITIES: usize = 4;

/// ESP colors of cosmetic boxes by rarity: common, uncommon, rare, ultra rare.
pub(crate) const COSMETIC_RARITY_COLORS: [[f32; 4]; COSMETIC_RARITIES] = [
    [0.75, 0.75, 0.75, 1.0],
    [0.30, 0.91, 0.30, 1.0],
    [0.30, 0.61, 1.0, 1.0],
    [0.77, 0.30, 1.0, 1.0],
];

/// Most cosmetic tokens one [`Command::AddCosmeticTokens`] adds.
pub(crate) const MAX_TOKENS_PER_ADD: u32 = 50;

/// A cosmetic of the collection, by its index in `MetaManager.cosmeticAssets`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CosmeticInfo {
    pub(crate) name: String,
    /// Display name of the slot type (hat, glasses, ...), empty if the game has none.
    pub(crate) type_name: String,
    /// Rarity index, `0..COSMETIC_RARITIES`.
    pub(crate) rarity: usize,
    pub(crate) stage: CosmeticStage,
}

/// Development stage of a cosmetic, from `CosmeticAsset.status`.
///
/// It is a label set by the developers: the released game neither hides non-final cosmetics nor keeps them out of the cosmetic machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CosmeticStage {
    Wip,
    FirstIteration,
    NeedRevision,
    Finalized,
    /// A value this build does not know, e.g. a stage added by a game update.
    Unknown,
}

impl CosmeticStage {
    /// Every stage, in the order of the game enum.
    pub(crate) const ALL: [Self; 5] = [
        Self::Wip,
        Self::FirstIteration,
        Self::NeedRevision,
        Self::Finalized,
        Self::Unknown,
    ];

    /// Name of the stage as the game's editor overlay writes it.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Wip => "WIP",
            Self::FirstIteration => "First Iteration",
            Self::NeedRevision => "Need Revision",
            Self::Finalized => "Finalized",
            Self::Unknown => "Unknown",
        }
    }
}

/// The cosmetics collection of the local profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CosmeticsView {
    /// Every cosmetic of the game; rebuilt only when the collection changes, so the per-frame snapshot shares it.
    pub(crate) catalog: Arc<[CosmeticInfo]>,
    /// Whether each catalog entry is unlocked, by the same index.
    pub(crate) unlocked: Vec<bool>,
    /// Number of unspent tokens per rarity.
    pub(crate) tokens: [u32; COSMETIC_RARITIES],
}

impl CosmeticsView {
    /// Builds the view from the raw game lists: `unlocks` holds catalog indices, `tokens` holds rarity indices.
    ///
    /// Out-of-range values, which a damaged save could contain, are ignored.
    pub(crate) fn new(catalog: Arc<[CosmeticInfo]>, unlocks: &[i32], tokens: &[i32]) -> Self {
        let mut unlocked = vec![false; catalog.len()];
        for &index in unlocks {
            if let Some(slot) = usize::try_from(index)
                .ok()
                .and_then(|index| unlocked.get_mut(index))
            {
                *slot = true;
            }
        }
        let mut counts = [0u32; COSMETIC_RARITIES];
        for &rarity in tokens {
            if let Some(count) = usize::try_from(rarity)
                .ok()
                .and_then(|rarity| counts.get_mut(rarity))
            {
                *count = count.saturating_add(1);
            }
        }
        Self {
            catalog,
            unlocked,
            tokens: counts,
        }
    }

    /// Whether the catalog entry `index` is unlocked; `false` for unknown indices.
    #[must_use]
    pub(crate) fn is_unlocked(&self, index: usize) -> bool {
        self.unlocked.get(index).copied().unwrap_or(false)
    }
}

/// How many cosmetic boxes this game counts in the current level.
///
/// Every player checks the limit in their own game when a box is extracted, so the host's settings do not change the limit of other players.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BoxLimitView {
    /// Boxes counted so far in this level.
    pub(crate) extracted: usize,
    /// Boxes this game counts in this level, with the menu's options applied; `None` when the check is switched off.
    pub(crate) limit: Option<i32>,
    /// What the game itself allows now, which is the limit of players without the menu.
    pub(crate) game_limit: i32,
    /// The most the game ever allows, reached after enough completed levels.
    pub(crate) max_limit: i32,
    /// Seconds left of the client anti-cheat timer: a client that reaches the results screen before it runs out loses the level's boxes and is dropped from the lobby.
    pub(crate) cooldown: f32,
}

/// State of the game's free camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FreecamView {
    pub(crate) enabled: bool,
    /// Movement and look smoothing.
    pub(crate) smoothing: bool,
    /// Flight speed in meters per second, changed in game with the scroll wheel.
    pub(crate) speed: f32,
}

/// Progress of packing valuables onto the extraction platform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PackView {
    /// Nothing was packed during this level.
    #[default]
    Idle,
    /// Valuables are being measured, arranged or moved.
    Working,
    /// The last packing finished: `placed` of `total` valuables ended up on the platform.
    Done { placed: usize, total: usize },
    /// There is no active extraction point to pack onto.
    NoPoint,
}

/// A usable item lying in the level (upgrade or medkit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UsableItem<K> {
    pub(crate) id: ObjectId,
    pub(crate) kind: Option<K>,
    /// Already switched on, so it cannot be used again.
    pub(crate) used: bool,
}

/// A player in the lobby.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlayerInfo {
    pub(crate) id: ObjectId,
    pub(crate) name: String,
    pub(crate) dead: bool,
    pub(crate) disabled: bool,
}

/// The level of one upgrade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UpgradeLevel {
    /// The game's internal upgrade name, such as `Health` or `TumbleWings`.
    pub(crate) name: String,
    pub(crate) level: i32,
}

/// The upgrade levels of one player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlayerUpgrades {
    pub(crate) player: ObjectId,
    /// Every upgrade the game tracks, sorted by name.
    pub(crate) levels: Vec<UpgradeLevel>,
}

/// A level in the run rotation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LevelInfo {
    pub(crate) name: String,
    pub(crate) banned: bool,
}

/// Snapshot of the game state shown by the menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GameView {
    /// A level is being played (not a menu or lobby).
    pub(crate) in_game: bool,
    /// This client is neither the host nor in single-player.
    pub(crate) is_client: bool,
    /// `(health, max_health)` of the local player while alive.
    pub(crate) local_health: Option<(i32, i32)>,
    pub(crate) local_dead: bool,
    pub(crate) players: Vec<PlayerInfo>,
    /// Id of the local player in [`GameView::players`], once it exists.
    pub(crate) local_player: Option<ObjectId>,
    /// Upgrade levels of the players whose steam id is known.
    pub(crate) upgrade_levels: Vec<PlayerUpgrades>,
    /// Whether the local voice chat uses the dead players mixer, once the voice chat is ready.
    pub(crate) voice_dead_mixer: Option<bool>,
    pub(crate) upgrades: Vec<UsableItem<UpgradeKind>>,
    pub(crate) health_packs: Vec<UsableItem<HealthPackKind>>,
    pub(crate) enemy_names: Vec<String>,
    /// Every enemy type the level can spawn, for the aimbot target list.
    pub(crate) enemy_types: Vec<String>,
    /// `gunRange` of the ranged weapon the local player held last, in meters.
    pub(crate) gun_range: Option<f32>,
    /// Whether the game's cinematic mode is on, while a level is played.
    pub(crate) cinematic: Option<bool>,
    /// The shop item a discount would apply to, in the shop.
    pub(crate) discount: Option<DiscountView>,
    /// `(current, Photon limit)` of the lobby size, once the game manager exists.
    pub(crate) max_players: Option<(i32, i32)>,
    pub(crate) item_names: Vec<String>,
    pub(crate) valuable_names: Vec<String>,
    pub(crate) levels: Vec<LevelInfo>,
    pub(crate) levels_completed: Option<i32>,
    pub(crate) currency: Option<i32>,
    /// Whether an extraction point is currently active, while a round is running.
    pub(crate) extraction_active: Option<bool>,
    /// Progress of packing valuables onto the active extraction point.
    pub(crate) pack: PackView,
    pub(crate) truck_available: bool,
    /// The game's free camera, while its command handler exists.
    pub(crate) freecam: Option<FreecamView>,
    /// The cosmetic box limit of the current level, while a level is being played.
    pub(crate) box_limit: Option<BoxLimitView>,
    /// The cosmetics collection, once `MetaManager` has loaded it.
    pub(crate) cosmetics: Option<CosmeticsView>,
}

/// Screen-space rectangle in game pixels, origin at the top left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ScreenRect {
    pub(crate) min: [f32; 2],
    pub(crate) max: [f32; 2],
}

/// Which parts of an entity marker to draw, from [`crate::settings::EspMode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MarkerParts {
    pub(crate) text: bool,
    pub(crate) boxed: bool,
    /// Vertical health or durability bar on the right of the object.
    pub(crate) bar: bool,
}

impl From<crate::settings::EspMode> for MarkerParts {
    fn from(mode: crate::settings::EspMode) -> Self {
        Self {
            text: mode.text(),
            boxed: mode.boxed(),
            bar: mode.bar(),
        }
    }
}

/// One ESP marker.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EspMarker {
    Enemy {
        rect: ScreenRect,
        parts: MarkerParts,
        name: String,
        health: i32,
        max_health: i32,
    },
    Player {
        rect: ScreenRect,
        parts: MarkerParts,
        name: String,
        health: i32,
        max_health: i32,
        dead: bool,
    },
    Valuable {
        /// Label anchor: the object's mid point.
        pos: [f32; 2],
        /// Screen box, present when a box or a bar is enabled and the object is on screen.
        rect: Option<ScreenRect>,
        parts: MarkerParts,
        name: String,
        value: f32,
        /// Value before any damage; `value / original_value` is the durability shown by the bar.
        original_value: f32,
    },
    Extraction {
        pos: [f32; 2],
        active: bool,
        /// The active point cannot complete because "freeze extraction" is on.
        frozen: bool,
        completed: bool,
    },
    Truck {
        pos: [f32; 2],
    },
    CosmeticBox {
        /// Label anchor: the box position.
        pos: [f32; 2],
        /// Screen box, present when a box or a bar is enabled and the box is on screen.
        rect: Option<ScreenRect>,
        parts: MarkerParts,
        /// Rarity index; unknown values are drawn as common.
        rarity: i32,
        distance: f32,
        /// `(current, max)` health of the box, which breaks when it reaches zero.
        health: Option<(i32, i32)>,
    },
    /// An item lying in the level, such as a weapon or a tool.
    Item {
        /// Label anchor: the item center.
        pos: [f32; 2],
        /// Screen box, present when a box is enabled and the item is on screen.
        rect: Option<ScreenRect>,
        parts: MarkerParts,
        name: String,
        distance: f32,
    },
    /// Outline of the floor area where valuables are packed; corners behind the camera are `None`.
    PackZone {
        corners: [Option<[f32; 2]>; 4],
    },
}

/// What a radar dot stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RadarDotKind {
    Enemy,
    Player,
    Valuable,
    Item,
    /// The head of a dead player.
    Head,
}

/// A thing shown on the radar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RadarDot {
    /// Position in meters from the radar center: x to the right, y up the radar.
    pub(crate) pos: [f32; 2],
    pub(crate) kind: RadarDotKind,
    /// `-1` below the current floor, `1` above it, `0` on it.
    pub(crate) level: i8,
}

/// Everything the radar draws in one frame, already turned so that up is the view direction (or north).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RadarFrame {
    pub(crate) corner: crate::settings::RadarCorner,
    /// Side of the radar in pixels.
    pub(crate) size: f32,
    /// Distance from the center to the edge in meters.
    pub(crate) range: f32,
    /// Direction the view faces on the radar, in radians clockwise from up; `0` while the radar turns with the view.
    pub(crate) heading: f32,
    /// Floor pieces of the current floor as quads, corners in meters like [`RadarDot::pos`].
    pub(crate) floors: Vec<[[f32; 2]; 4]>,
    /// Wall pieces of the current floor, in the same form.
    pub(crate) walls: Vec<[[f32; 2]; 4]>,
    pub(crate) dots: Vec<RadarDot>,
}

/// The shop item a discount would apply to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiscountView {
    pub(crate) name: String,
    /// Price in thousands, as the game stores it.
    pub(crate) value: i32,
    /// Whether the item is in the local player's hands rather than held last.
    pub(crate) held: bool,
}

/// ESP markers of one frame, sorted from the farthest to the nearest so nearer markers are drawn on top.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EspFrame {
    /// Game screen size the coordinates refer to.
    pub(crate) screen: [f32; 2],
    pub(crate) markers: Vec<EspMarker>,
    /// Radius in game pixels of the aimbot field of view around the screen center, when it is shown and smaller than the screen.
    pub(crate) fov_circle: Option<f32>,
    /// The radar, when it is on and a level is played.
    pub(crate) radar: Option<RadarFrame>,
}

/// An action requested by the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    HealToMax,
    ApplyUpgrade(ObjectId),
    ApplyHealthPack(ObjectId),
    SpawnEnemy(usize),
    KillAllEnemies,
    TumblePlayer(ObjectId),
    KillPlayer(ObjectId),
    RevivePlayer(ObjectId),
    /// Switches the local voice chat to the dead (`true`) or alive (`false`) players mixer.
    SetVoiceChat {
        dead: bool,
    },
    ValuablesToZero,
    ValuablesToMax,
    SpawnValuable {
        index: usize,
        value: i32,
    },
    ActivateNextExtraction,
    /// Packs every valuable onto the platform of the active extraction point; host only.
    PackValuables,
    SpawnItem(usize),
    AddLevelsCompleted(i32),
    NextLevel,
    ToggleLevelBan(usize),
    TeleportToTruck,
    /// Removes the cover of unexplored rooms from the local map.
    RevealMap,
    /// Switches the game's free camera.
    SetFreecam(bool),
    /// Turns the game's cinematic mode on or off.
    SetCinematic(bool),
    /// Lowers the price of the shop item in the local player's hands, or the one held last, by the discount from the settings.
    DiscountShopItem,
    /// Puts the item in the local player's hands into the fourth inventory slot, or takes the item out of it, like the game's keys of the other slots.
    UseExtraSlot,
    /// Switches the free camera's movement smoothing.
    SetFreecamSmoothing(bool),
    UnlockAllCosmetics,
    /// Unlocks the cosmetics with these indices in `MetaManager.cosmeticAssets`; already unlocked ones are skipped.
    UnlockCosmetics(Vec<usize>),
    /// Adds unspent tokens of a rarity, spent at the cosmetic machine in the shop.
    AddCosmeticTokens {
        rarity: usize,
        count: u32,
    },
    /// Removes the most recently added unspent token.
    RemoveCosmeticToken,
    /// Copies the cosmetics save file into the backup folder.
    BackupCosmetics,
    /// Replaces the cosmetics save file with the named backup, backing up the current one first, and reloads the collection.
    RestoreCosmetics(String),
    ResetCosmetics,
    TeleportFarthestBox,
    SpawnCosmeticBox(usize),
    SetCurrency(i32),
    /// Changes an upgrade of a player by `delta` levels; host only.
    ChangeUpgrade {
        player: ObjectId,
        name: String,
        delta: i32,
    },
}

static COMMANDS: Mutex<Vec<Command>> = Mutex::new(Vec::new());
static VIEW: Mutex<Option<Arc<GameView>>> = Mutex::new(None);
static ESP: Mutex<Option<Arc<EspFrame>>> = Mutex::new(None);
static BACKUP_RESULT: Mutex<Option<BackupResult>> = Mutex::new(None);

/// Outcome of a cosmetics backup command, shown by the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BackupResult {
    /// A backup was created with this file name.
    Created(String),
    /// The named backup was restored; `previous` is the backup made from the replaced save, if there was one.
    Restored {
        name: String,
        previous: Option<String>,
    },
    /// The operation failed with this message.
    Failed(String),
}

/// Stores the outcome of a backup command, replacing an unread one.
pub(crate) fn publish_backup_result(result: BackupResult) {
    *BACKUP_RESULT.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
}

/// Takes the latest unread backup outcome.
pub(crate) fn take_backup_result() -> Option<BackupResult> {
    BACKUP_RESULT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

/// Queues a command for the main thread.
pub(crate) fn push_command(command: Command) {
    COMMANDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(command);
}

/// Takes all queued commands.
pub(crate) fn take_commands() -> Vec<Command> {
    std::mem::take(&mut *COMMANDS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Publishes a new game snapshot.
pub(crate) fn publish_view(view: GameView) {
    *VIEW.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(view));
}

/// Returns the latest game snapshot.
pub(crate) fn view() -> Arc<GameView> {
    VIEW.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

/// Publishes the ESP markers of a frame.
pub(crate) fn publish_esp(frame: EspFrame) {
    *ESP.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(frame));
}

/// Returns the latest ESP markers.
pub(crate) fn esp() -> Arc<EspFrame> {
    ESP.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosmetic(name: &str) -> CosmeticInfo {
        CosmeticInfo {
            name: name.to_owned(),
            type_name: String::new(),
            rarity: 0,
            stage: CosmeticStage::Finalized,
        }
    }

    #[test]
    fn cosmetics_view_counts_unlocks_and_tokens() {
        let catalog: Arc<[CosmeticInfo]> = vec![cosmetic("a"), cosmetic("b"), cosmetic("c")].into();
        let view = CosmeticsView::new(catalog, &[2, 0, 7, -1], &[1, 1, 3, 4, -2]);
        assert_eq!(view.unlocked, vec![true, false, true]);
        assert!(view.is_unlocked(2) && !view.is_unlocked(1) && !view.is_unlocked(99));
        assert_eq!(view.tokens, [0, 2, 0, 1]);
    }

    #[test]
    fn upgrade_kinds_match_asset_names() {
        assert_eq!(
            UpgradeKind::from_asset_name("Item Upgrade Player Energy"),
            Some(UpgradeKind::Stamina)
        );
        assert_eq!(
            UpgradeKind::from_asset_name("Item Upgrade Map Player Count"),
            Some(UpgradeKind::PlayersCount)
        );
        assert_eq!(
            UpgradeKind::from_asset_name("Item Upgrade Death Head Battery"),
            Some(UpgradeKind::HeadBattery)
        );
        assert_eq!(UpgradeKind::from_asset_name("Item Something"), None);
        assert_eq!(UpgradeKind::HeadBattery.index(), 11);
    }

    #[test]
    fn health_pack_kinds_match_asset_names() {
        assert_eq!(
            HealthPackKind::from_asset_name("Item Health Pack Large"),
            Some(HealthPackKind::Large)
        );
        assert_eq!(HealthPackKind::from_asset_name("Item Health Pack"), None);
    }

    #[test]
    fn commands_are_taken_once() {
        push_command(Command::NextLevel);
        assert_eq!(take_commands(), vec![Command::NextLevel]);
        assert!(take_commands().is_empty());
    }
}
