//! Main-thread game logic: status, object pools, menu commands, camera tweaks, ESP collection, chams and the gun laser.
//!
//! Everything here runs on the Unity main thread from hooks. Shared state lives in small mutex-guarded statics that store object ids (pointer values) rather than pointers, and no lock is ever held across a call into managed code, because managed code may re-enter other hooks.

use std::ffi::CStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::binding::call_thunk;
use super::classes::{
    CosmeticAsset, CosmeticBoxDebug, CosmeticStatus, CosmeticTokenUi, CosmeticTypeAsset,
    CosmeticWorldObject, CosmeticWorldObjectSetup, DebugCommandHandler, Enemy, EnemyDirector,
    EnemyParent, EnemyRigidbody, EnemySetup, EnemySlowMouth, EnemyState, ExtractionPoint,
    ExtractionState, GameDirector, GameManager, GameState, Item, ItemAttributes, ItemGun,
    ItemHealthPack, ItemManager, ItemToggle, ItemUpgrade, Level, LevelGenerator, LevelValuables,
    Map, MapModule, MenuManager, MenuState, MetaManager, PhysGrabObject,
    PhysGrabObjectImpactDetector, PlayerAvatar, PlayerHealth, PlayerHealthGrab, PlayerTumble,
    PlayerVoiceChat, PrefabRef, PunManager, RecordingDirector, RoundDirector, RunManager, SemiFunc,
    SpectateCamera, StatsManager, TruckSafetySpawnPoint, ValuableDirector, ValuableObject, read,
    read_static, write,
};
use super::pack;
use super::state::{
    self, BackupResult, BoxLimitView, COSMETIC_RARITIES, COSMETIC_RARITY_COLORS, Command,
    CosmeticInfo, CosmeticStage, CosmeticsView, EspFrame, EspMarker, FreecamView, GameView,
    HealthPackKind, LevelInfo, MAX_TOKENS_PER_ADD, MarkerParts, ObjectId, PlayerInfo,
    PlayerUpgrades, ScreenRect, UpgradeKind, UpgradeLevel, UsableItem,
};
use super::unity::{
    self, Application, Behaviour, Bounds, CallError, CallResult, Camera, Collider, Color,
    CommandBuffer, Component, GameObject, LineRenderer, Material, MeshRenderer, Object,
    PhotonNetwork, Physics, Quaternion, RaycastHit, RaycastHitClass, Renderer, Screen, Shader,
    SkinnedMeshRenderer, Transform, Vector3, require,
};
use crate::backup;
use crate::mono::{self, MonoBool, ObjPtr};
use crate::settings::{self, BoxSpawn, CheatSettings};

/// Whether the local client is neither host nor single-player; updated every frame.
static IS_CLIENT: AtomicBool = AtomicBool::new(false);
/// Whether a level is being played; updated every frame.
static IN_GAME: AtomicBool = AtomicBool::new(false);

/// Returns `true` if the local client is not the host.
pub(crate) fn is_client() -> bool {
    IS_CLIENT.load(Ordering::Relaxed)
}

/// Returns `true` while a level is being played.
pub(crate) fn in_game() -> bool {
    IN_GAME.load(Ordering::Relaxed)
}

/// Locks a mutex, ignoring poisoning (the mod aborts on panic anyway).
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Logs an error once until a different one occurs, so a persistent failure does not flood the log every frame.
pub(crate) fn report(context: &str, error: CallError) {
    static LAST: Mutex<Option<String>> = Mutex::new(None);
    let message = format!("{context}: {error}");
    let mut last = lock(&LAST);
    if last.as_deref() != Some(message.as_str()) {
        crate::log_warn!("{message}");
        *last = Some(message);
    }
}

/// Copies the elements of a managed `List<T>` of objects.
///
/// # Safety
///
/// `list` must be null or a live list whose elements are objects of the type wrapped by `T`.
unsafe fn list<T: Copy>(list: ObjPtr) -> Vec<T> {
    // SAFETY: forwarded from the caller; the elements are copied before any managed code runs.
    unsafe { mono::list_slice::<T>(list) }.to_vec()
}

/// Copies the elements of a managed array.
///
/// # Safety
///
/// `array` must be null or a live array whose elements have the layout of `T`.
unsafe fn array<T: Copy>(array: ObjPtr) -> Vec<T> {
    // SAFETY: forwarded from the caller.
    unsafe { mono::array_slice::<T>(array) }.to_vec()
}

/// Reads a managed string field into a Rust string.
///
/// # Safety
///
/// `field` must point into a live object and hold null or a string.
unsafe fn string_field(field: *mut ObjPtr) -> Option<String> {
    // SAFETY: forwarded from the caller.
    unsafe { mono::read_string(read(field)) }
}

fn flag(value: MonoBool) -> bool {
    value != 0
}

fn local_avatar() -> Option<PlayerAvatar> {
    // SAFETY: the static field address was resolved at startup.
    unsafe { read_static(PlayerAvatar::instance()) }.non_null()
}

/// Returns the players listed by the game director.
fn players() -> Vec<PlayerAvatar> {
    // SAFETY: the static field address was resolved at startup; fields are read from a non-null director.
    unsafe {
        read_static(GameDirector::instance())
            .non_null()
            .map(|director| list::<PlayerAvatar>(read(director.player_list())))
            .unwrap_or_default()
    }
}

/// Finds a listed player by id, so a stale id from the UI is never dereferenced.
fn player_by_id(id: ObjectId) -> Option<PlayerAvatar> {
    players()
        .into_iter()
        .find(|player| player.0 as usize == id && !player.0.is_null())
}

fn is_in_game() -> bool {
    // SAFETY: static fields were resolved at startup; instance fields are read from non-null objects.
    unsafe {
        let (Some(run), Some(director), Some(_)) = (
            read_static(RunManager::instance()).non_null(),
            read_static(GameDirector::instance()).non_null(),
            local_avatar(),
        ) else {
            return false;
        };
        let current = read(run.level_current());
        current != read(run.level_lobby_menu())
            && current != read(run.level_main_menu())
            && read(director.current_state()) == GameState::main()
    }
}

/// ESP is hidden while a game menu (pause, settings, chat pop-ups) is open.
///
/// `MenuManager.currentMenuPage` keeps a reference to the last page even after Unity destroys it, so the manager's own state machine (`currentMenuState`) is used instead: the game switches it to `Closed` once no live page remains.
fn should_draw_esp() -> bool {
    // SAFETY: the static field address was resolved at startup; the field is read from a non-null manager.
    in_game()
        && unsafe { read_static(MenuManager::instance()) }
            .non_null()
            .is_some_and(|menu| unsafe { read(menu.current_menu_state()) } == MenuState::closed())
}

/// Items found in the level during the current and the previous Update loop.
struct FrameItems {
    upgrades_next: Vec<ObjectId>,
    upgrades: Vec<ObjectId>,
    packs_next: Vec<ObjectId>,
    packs: Vec<ObjectId>,
}

static FRAME_ITEMS: Mutex<FrameItems> = Mutex::new(FrameItems {
    upgrades_next: Vec::new(),
    upgrades: Vec::new(),
    packs_next: Vec::new(),
    packs: Vec::new(),
});

/// Called before the scripts' Update loop.
pub(crate) fn on_update_begin() {
    let mut items = lock(&FRAME_ITEMS);
    items.upgrades_next.clear();
    items.packs_next.clear();
}

/// Called after the scripts' Update loop: items whose `Update` ran this frame become the current lists.
pub(crate) fn on_update_end() {
    let mut items = lock(&FRAME_ITEMS);
    let items = &mut *items;
    std::mem::swap(&mut items.upgrades, &mut items.upgrades_next);
    std::mem::swap(&mut items.packs, &mut items.packs_next);
}

/// Records an upgrade lying in the level and uses it if automatic use is enabled for its type.
pub(crate) fn on_upgrade_update(upgrade: ItemUpgrade) {
    if upgrade.0.is_null() {
        return;
    }
    lock(&FRAME_ITEMS).upgrades_next.push(upgrade.0 as ObjectId);

    let upgrades = settings::cheat().upgrades;
    if !upgrades.auto_use {
        return;
    }
    let kind = upgrade_kind(upgrade);
    if kind.is_some_and(|kind| upgrades.is_auto(kind.index())) {
        // SAFETY: `upgrade` is the live object whose Update is running.
        let (toggle, view) = unsafe { (read(upgrade.item_toggle()), read(upgrade.photon_view())) };
        if let Err(error) = use_item(toggle, view) {
            report("auto-use upgrade", error);
        }
    }
}

/// Records a medkit lying in the level, outside the shop.
pub(crate) fn on_health_pack_update(pack: ItemHealthPack) {
    if pack.0.is_null() {
        return;
    }
    // SAFETY: the static field address was resolved at startup; the flag is read from a non-null manager.
    let in_shop = unsafe { read_static(RunManager::instance()) }
        .non_null()
        .is_some_and(|run| flag(unsafe { read(run.level_is_shop()) }));
    if !in_shop {
        lock(&FRAME_ITEMS).packs_next.push(pack.0 as ObjectId);
    }
}

fn upgrade_kind(upgrade: ItemUpgrade) -> Option<UpgradeKind> {
    // SAFETY: `upgrade` is live; the attributes field holds null or a live object.
    let attributes = unsafe { read(upgrade.item_attributes()) }.non_null()?;
    // SAFETY: `attributes` is live.
    let name = unsafe { string_field(attributes.item_asset_name()) }?;
    UpgradeKind::from_asset_name(&name)
}

fn health_pack_kind(pack: ItemHealthPack) -> Option<HealthPackKind> {
    // SAFETY: `pack` is live; the attributes field holds null or a live object.
    let attributes = unsafe { read(pack.item_attributes()) }.non_null()?;
    // SAFETY: `attributes` is live.
    let name = unsafe { string_field(attributes.item_asset_name()) }?;
    HealthPackKind::from_asset_name(&name)
}

/// Switches an item on as the local player, after giving its toggle the item's photon view.
fn use_item(toggle: ItemToggle, view: unity::PhotonView) -> CallResult<()> {
    let toggle = ItemToggle(require(toggle.0, "ItemToggle")?);
    let player = SemiFunc::local_view_id()?;
    // SAFETY: `toggle` is live; the photon view field takes a reference to the item's view, as the game does.
    unsafe { write(toggle.photon_view(), view) };
    // SAFETY: main thread; `ToggleItem` is `void (ItemToggle, bool, int)`.
    unsafe {
        call_thunk!(
            ItemToggle::toggle_item(),
            "ItemToggle.ToggleItem",
            fn(ItemToggle, MonoBool, i32) -> (),
            (toggle, 1, player)
        )
    }
}

/// Spawnable objects collected from the game, with names for the UI.
struct Pools {
    enemies: Vec<(String, ObjectId)>,
    /// Every enemy type the level can spawn, as `EnemyParent.enemyName`, for the aimbot target list.
    enemy_types: Vec<String>,
    items: Vec<(String, ObjectId)>,
    valuables: Vec<(String, ObjectId)>,
    valuables_level: ObjectId,
    levels: Vec<LevelBan>,
}

/// A level of the run rotation and whether it may be chosen.
struct LevelBan {
    name: String,
    index: usize,
    allowed: bool,
}

static POOLS: Mutex<Pools> = Mutex::new(Pools {
    enemies: Vec::new(),
    enemy_types: Vec::new(),
    items: Vec::new(),
    valuables: Vec::new(),
    valuables_level: 0,
    levels: Vec::new(),
});

/// Fills the pools that are still empty and adds the valuables of a newly generated level.
fn update_pools() {
    let (need_enemies, need_types, need_items, need_levels, valuables_level) = {
        let pools = lock(&POOLS);
        (
            pools.enemies.is_empty(),
            pools.enemy_types.is_empty(),
            pools.items.is_empty(),
            pools.levels.is_empty(),
            pools.valuables_level,
        )
    };

    if need_enemies {
        let enemies = parse_enemies();
        if !enemies.is_empty() {
            lock(&POOLS).enemies = enemies;
        }
    }
    if need_types {
        let types = parse_enemy_types();
        if !types.is_empty() {
            lock(&POOLS).enemy_types = types;
        }
    }
    if need_items {
        let items = parse_items();
        if !items.is_empty() {
            lock(&POOLS).items = items;
        }
    }
    if need_levels {
        let levels = parse_levels();
        if !levels.is_empty() {
            lock(&POOLS).levels = levels;
        }
    }

    // SAFETY: the static field address was resolved at startup; the level is read from a non-null generator.
    let level = unsafe { read_static(LevelGenerator::instance()) }
        .non_null()
        .map_or(
            std::ptr::null_mut(),
            |generator| unsafe { read(generator.level()) }.0,
        );
    if !level.is_null() && level as ObjectId != valuables_level {
        let found = parse_valuables(Level(level));
        let mut pools = lock(&POOLS);
        pools.valuables_level = level as ObjectId;
        for (name, id) in found {
            if !pools
                .valuables
                .iter()
                .any(|(existing, _)| *existing == name)
            {
                pools.valuables.push((name, id));
            }
        }
        pools.valuables.sort_by(|a, b| a.0.cmp(&b.0));
    }
}

fn parse_enemies() -> Vec<(String, ObjectId)> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(EnemyDirector::instance()) }).non_null() else {
        return Vec::new();
    };
    // SAFETY: `director` is live; the lists hold EnemySetup objects.
    let setups: Vec<EnemySetup> = unsafe {
        [
            director.enemies_difficulty1(),
            director.enemies_difficulty2(),
            director.enemies_difficulty3(),
        ]
        .into_iter()
        .flat_map(|field| list::<EnemySetup>(read(field)))
        .collect()
    };

    let mut enemies: Vec<(String, ObjectId)> = Vec::new();
    for setup in setups.into_iter().filter(|s| !s.0.is_null()) {
        let setup_name = Object::name_of(setup.0).ok().flatten().unwrap_or_default();
        // Groups of small enemies are skipped, as the original menu did.
        if setup_name.contains("Bang") || setup_name.contains("Gnome") {
            continue;
        }
        // SAFETY: `setup` is live; its spawn list holds PrefabRef objects.
        for prefab in unsafe { list::<PrefabRef>(read(setup.spawn_objects())) } {
            if prefab.0.is_null() {
                continue;
            }
            // SAFETY: `prefab` is live.
            let Some(name) = (unsafe { string_field(prefab.prefab_name()) }) else {
                continue;
            };
            let name = name.strip_prefix("Enemy - ").unwrap_or(&name).to_owned();
            if !enemies.iter().any(|(existing, _)| *existing == name) {
                // SAFETY: `setup` is live; pinning keeps it valid while the pool references it.
                unsafe { mono::pin(setup.0) };
                enemies.push((name, setup.0 as ObjectId));
            }
        }
    }
    enemies.sort_by(|a, b| a.0.cmp(&b.0));
    enemies
}

/// Names of every enemy type in the enemy director's spawn groups, read from `EnemyParent.enemyName` of their prefabs, sorted.
///
/// Unlike [`parse_enemies`], groups of small enemies are kept: they can be aimed at like any other.
fn parse_enemy_types() -> Vec<String> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(EnemyDirector::instance()) }).non_null() else {
        return Vec::new();
    };
    // SAFETY: `director` is live; the lists hold EnemySetup objects.
    let setups: Vec<EnemySetup> = unsafe {
        [
            director.enemies_difficulty1(),
            director.enemies_difficulty2(),
            director.enemies_difficulty3(),
        ]
        .into_iter()
        .flat_map(|field| list::<EnemySetup>(read(field)))
        .collect()
    };
    let mut names = std::collections::BTreeSet::new();
    for setup in setups.into_iter().filter(|s| !s.0.is_null()) {
        // SAFETY: `setup` is live; its spawn list holds PrefabRef objects.
        for prefab in unsafe { list::<PrefabRef>(read(setup.spawn_objects())) } {
            let name = (|| -> CallResult<Option<String>> {
                let object = prefab.prefab()?;
                let Some(parent) =
                    EnemyParent(object.component(EnemyParent::type_object())?).non_null()
                else {
                    return Ok(None);
                };
                // SAFETY: `parent` is a live component of the prefab.
                Ok(unsafe { string_field(parent.enemy_name()) })
            })();
            match name {
                Ok(Some(name)) if !name.is_empty() => {
                    names.insert(name);
                }
                Ok(_) => {}
                Err(error) => report("enemy types", error),
            }
        }
    }
    names.into_iter().collect()
}

fn parse_items() -> Vec<(String, ObjectId)> {
    // SAFETY: the static field address was resolved at startup.
    let Some(stats) = (unsafe { read_static(StatsManager::instance()) }).non_null() else {
        return Vec::new();
    };
    // SAFETY: `stats` is live; the dictionary maps item names to Item objects.
    let pairs = unsafe { mono::dictionary_pairs(read(stats.item_dictionary())) };
    let mut items: Vec<(String, ObjectId)> = pairs
        .into_iter()
        .filter(|(_, item)| !item.is_null())
        .filter_map(|(key, item)| {
            // SAFETY: keys are live strings.
            let name = unsafe { mono::read_string(key) }?;
            let name = name.strip_prefix("Item ").unwrap_or(&name).to_owned();
            // SAFETY: `item` is live; pinning keeps it valid while the pool references it.
            unsafe { mono::pin(item) };
            Some((name, item as ObjectId))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items
}

fn parse_valuables(level: Level) -> Vec<(String, ObjectId)> {
    // SAFETY: `level` is live; presets hold LevelValuables, whose groups hold PrefabRef objects.
    let prefabs: Vec<PrefabRef> = unsafe {
        list::<LevelValuables>(read(level.valuable_presets()))
            .into_iter()
            .filter(|preset| !preset.0.is_null())
            .flat_map(|preset| {
                [
                    preset.tiny(),
                    preset.small(),
                    preset.medium(),
                    preset.big(),
                    preset.wide(),
                    preset.tall(),
                    preset.very_tall(),
                ]
                .into_iter()
                .flat_map(|field| list::<PrefabRef>(read(field)))
                .collect::<Vec<_>>()
            })
            .collect()
    };
    prefabs
        .into_iter()
        .filter(|prefab| !prefab.0.is_null())
        .filter_map(|prefab| {
            // SAFETY: `prefab` is live.
            let name = unsafe { string_field(prefab.prefab_name()) }?;
            let name = name.strip_prefix("Valuable ").unwrap_or(&name).to_owned();
            // SAFETY: `prefab` is live; pinning keeps it valid while the pool references it.
            unsafe { mono::pin(prefab.0) };
            Some((name, prefab.0 as ObjectId))
        })
        .collect()
}

fn parse_levels() -> Vec<LevelBan> {
    // SAFETY: the static field address was resolved at startup.
    let Some(run) = (unsafe { read_static(RunManager::instance()) }).non_null() else {
        return Vec::new();
    };
    // SAFETY: `run` is live; the list holds Level objects. Null entries are skipped but keep their index.
    let mut levels: Vec<LevelBan> = unsafe { list::<Level>(read(run.levels())) }
        .into_iter()
        .enumerate()
        .filter(|(_, level)| !level.0.is_null())
        .map(|(index, level)| LevelBan {
            // SAFETY: `level` is live.
            name: unsafe { string_field(level.narrative_name()) }.unwrap_or_default(),
            index,
            allowed: true,
        })
        .collect();
    levels.sort_by(|a, b| a.name.cmp(&b.name));
    levels
}

fn pool_entry(select: impl FnOnce(&Pools) -> Option<ObjectId>) -> Option<ObjPtr> {
    select(&lock(&POOLS)).map(|id| id as ObjPtr)
}

/// Picks the next run level when some levels are banned. Returns `None` to let the game choose.
pub(crate) fn pick_run_level(run: RunManager) -> Option<Level> {
    let allowed: Vec<usize> = {
        let pools = lock(&POOLS);
        if pools.levels.iter().all(|level| level.allowed) {
            return None;
        }
        pools
            .levels
            .iter()
            .filter(|level| level.allowed)
            .map(|level| level.index)
            .collect()
    };
    // SAFETY: `run` is the live manager whose SetRunLevel is running; its list holds Level objects.
    let (levels, previous) = unsafe {
        (
            list::<Level>(read(run.levels())),
            read(run.previous_run_level()),
        )
    };
    let candidates: Vec<Level> = allowed
        .iter()
        .filter_map(|&index| levels.get(index).copied())
        .filter(|level| !level.0.is_null())
        .collect();
    // The previous level is avoided while there is any alternative.
    let fresh: Vec<Level> = candidates
        .iter()
        .copied()
        .filter(|level| *level != previous)
        .collect();
    let pool = if fresh.is_empty() {
        &candidates
    } else {
        &fresh
    };
    let index = usize::try_from(next_random() % pool.len().max(1) as u64).unwrap_or(0);
    pool.get(index).copied()
}

/// xorshift64* generator seeded from the clock; enough for picking a level.
pub(crate) fn next_random() -> u64 {
    static STATE: AtomicU64 = AtomicU64::new(0);
    let mut x = STATE.load(Ordering::Relaxed);
    if x == 0 {
        x = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64)
            | 1;
    }
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    STATE.store(x, Ordering::Relaxed);
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

/// Main tick, called from the `PostLateUpdate` player loop step.
pub(crate) fn on_post_late_update() {
    let host = match SemiFunc::is_host() {
        Ok(host) => host,
        Err(error) => {
            report("SemiFunc.IsMasterClientOrSingleplayer", error);
            return;
        }
    };
    IS_CLIENT.store(!host, Ordering::Relaxed);
    IN_GAME.store(is_in_game(), Ordering::Relaxed);

    let mut cheat = settings::cheat();
    if !host && cheat != cheat.without_host_only() {
        cheat = cheat.without_host_only();
        settings::set_cheat(cheat);
    }

    update_pools();
    for command in state::take_commands() {
        if let Err(error) = execute(&command, host) {
            report(&format!("{command:?}"), error);
        }
    }
    if host && in_game() {
        if let Err(error) = pack::tick() {
            report("packing", error);
        }
    } else {
        pack::cancel();
    }
    if in_game() {
        if let Err(error) = super::aimbot::tick(&cheat) {
            report("aimbot", error);
        }
        if matches!(SemiFunc::is_shop(), Ok(true)) {
            if let Err(error) = super::discount::tick() {
                report("discount", error);
            }
        } else {
            super::discount::reset();
        }
    } else {
        super::discount::reset();
        super::aimbot::reset();
        super::radar::reset();
        super::enemy_health::reset();
    }
    if let Err(error) = super::inventory::tick(
        cheat.items.extra_slot,
        settings::app().extra_slot_key,
        in_game(),
    ) {
        report("fourth inventory slot", error);
    }
    state::publish_view(build_view());

    if let Err(error) = apply_box_spawn(cheat.cosmetics.box_spawn) {
        report("cosmetic box spawn", error);
    }
    if let Err(error) = guard_freecam() {
        report("freecam", error);
    }
    if let Err(error) = apply_no_aggro(&cheat) {
        report("no aggro", error);
    }
    if host {
        if let Err(error) = apply_max_players(&cheat) {
            report("max players", error);
        }
    }
    if let Err(error) = apply_camera(&cheat) {
        report("camera", error);
    }
    let frame = collect_esp(&cheat).unwrap_or_else(|error| {
        report("ESP", error);
        EspFrame::default()
    });
    trace_status(Status {
        in_game: in_game(),
        host,
        esp_enabled: esp_enabled(&cheat),
        esp_allowed: should_draw_esp(),
        markers: !frame.markers.is_empty(),
    });
    state::publish_esp(frame);
}

/// Flags of the main tick that matter for diagnostics.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Status {
    in_game: bool,
    host: bool,
    esp_enabled: bool,
    esp_allowed: bool,
    markers: bool,
}

impl Status {
    fn bits(self) -> u8 {
        u8::from(self.in_game)
            | u8::from(self.host) << 1
            | u8::from(self.esp_enabled) << 2
            | u8::from(self.esp_allowed) << 3
            | u8::from(self.markers) << 4
    }
}

/// Logs the main tick status whenever it changes, so the log shows whether the player loop runs and why ESP may be empty.
fn trace_status(status: Status) {
    /// Bit 7 marks that a status was logged at least once.
    const SEEN: u8 = 0x80;
    static LAST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let bits = status.bits() | SEEN;
    if LAST.swap(bits, Ordering::Relaxed) != bits {
        crate::log_info!(
            "status: in_game={}, host={}, esp_enabled={}, esp_allowed={}, esp_markers={}",
            status.in_game,
            status.host,
            status.esp_enabled,
            status.esp_allowed,
            status.markers
        );
    }
}

fn esp_enabled(cheat: &CheatSettings) -> bool {
    cheat.enemies.esp_mode.markers()
        || cheat.players.esp_mode.markers()
        || cheat.valuables.esp_mode.markers()
        || cheat.extraction.esp
        || cheat.extraction.show_pack_zone
        || cheat.aimbot.enabled && cheat.aimbot.show_fov
        || cheat.truck.esp
        || cheat.cosmetics.esp_mode.markers()
        || cheat.items.esp_mode.markers()
        || cheat.radar.enabled
}

fn execute(command: &Command, host: bool) -> CallResult<()> {
    let host_in_game = host && in_game();
    match *command {
        Command::HealToMax => heal_local_player(),
        Command::ApplyUpgrade(id) => {
            let known = lock(&FRAME_ITEMS).upgrades.contains(&id);
            if known {
                let upgrade = ItemUpgrade(id as ObjPtr);
                // SAFETY: the id was collected from a live upgrade during this frame's Update loop.
                let (toggle, view) =
                    unsafe { (read(upgrade.item_toggle()), read(upgrade.photon_view())) };
                use_item(toggle, view)?;
            }
            Ok(())
        }
        Command::ApplyHealthPack(id) => {
            let known = lock(&FRAME_ITEMS).packs.contains(&id);
            if known {
                let pack = ItemHealthPack(id as ObjPtr);
                // SAFETY: the id was collected from a live medkit during this frame's Update loop.
                let (toggle, view) =
                    unsafe { (read(pack.item_toggle()), read(pack.photon_view())) };
                use_item(toggle, view)?;
            }
            Ok(())
        }
        Command::SpawnEnemy(index) if host_in_game => {
            match pool_entry(|pools| pools.enemies.get(index).map(|e| e.1)) {
                Some(setup) => spawn_enemy(EnemySetup(setup)),
                None => Ok(()),
            }
        }
        Command::KillAllEnemies if host_in_game => kill_all_enemies(),
        Command::TumblePlayer(id) => {
            if let Some(player) = player_by_id(id) {
                // SAFETY: `player` is in the live player list.
                let (disabled, tumble) =
                    unsafe { (flag(read(player.is_disabled())), read(player.tumble())) };
                if !disabled {
                    let tumble = PlayerTumble(require(tumble.0, "PlayerTumble")?);
                    // SAFETY: main thread; `TumbleRequest` is `void (PlayerTumble, bool, bool)`.
                    unsafe {
                        call_thunk!(
                            PlayerTumble::tumble_request(),
                            "PlayerTumble.TumbleRequest",
                            fn(PlayerTumble, MonoBool, MonoBool) -> (),
                            (tumble, 1, 0)
                        )
                    }?;
                }
            }
            Ok(())
        }
        Command::KillPlayer(id) if host_in_game => {
            if let Some(player) = player_by_id(id) {
                // SAFETY: `player` is in the live player list.
                if !flag(unsafe { read(player.dead_set()) }) {
                    let mut enemy_index: i32 = -1;
                    // SAFETY: main thread; `PlayerDeath(int)` receives a pointer to its int argument.
                    unsafe {
                        PlayerAvatar::player_death()
                            .invoke(player.0, &mut [(&raw mut enemy_index).cast()])
                    }
                    .map_err(|_| CallError::Exception("PlayerAvatar.PlayerDeath"))?;
                }
            }
            Ok(())
        }
        Command::RevivePlayer(id) if host_in_game => {
            if let Some(player) = player_by_id(id) {
                // SAFETY: `player` is in the live player list.
                if flag(unsafe { read(player.dead_set()) }) {
                    let mut by_truck: MonoBool = 0;
                    // SAFETY: main thread; `Revive(bool)` receives a pointer to its bool argument.
                    unsafe {
                        PlayerAvatar::revive().invoke(player.0, &mut [(&raw mut by_truck).cast()])
                    }
                    .map_err(|_| CallError::Exception("PlayerAvatar.Revive"))?;
                }
            }
            Ok(())
        }
        Command::SetVoiceChat { dead } => set_voice_chat(dead),
        Command::ValuablesToZero if host_in_game => heal_all_valuables(-999_999.0),
        Command::ValuablesToMax if host_in_game => heal_all_valuables(999_999.0),
        Command::SpawnValuable { index, value } if host_in_game => {
            match pool_entry(|pools| pools.valuables.get(index).map(|v| v.1)) {
                Some(prefab) => spawn_valuable(PrefabRef(prefab), value),
                None => Ok(()),
            }
        }
        Command::ActivateNextExtraction => activate_next_extraction(),
        Command::PackValuables if host_in_game => pack::start(),
        Command::SpawnItem(index) if host_in_game => {
            match pool_entry(|pools| pools.items.get(index).map(|i| i.1)) {
                // SAFETY: pooled items are pinned and live.
                Some(item) => spawn_prefab(unsafe { read(Item(item).prefab()) }).map(drop),
                None => Ok(()),
            }
        }
        Command::AddLevelsCompleted(delta) if host_in_game => {
            // SAFETY: the static field address was resolved at startup; the counter is written on a non-null manager.
            if let Some(run) = unsafe { read_static(RunManager::instance()) }.non_null() {
                unsafe {
                    let value = read(run.levels_completed())
                        .saturating_add(delta)
                        .clamp(0, 100);
                    write(run.levels_completed(), value);
                }
            }
            Ok(())
        }
        Command::NextLevel if host_in_game => {
            // SAFETY: the static field address was resolved at startup.
            let run = RunManager(require(
                unsafe { read_static(RunManager::instance()) }.0,
                "RunManager",
            )?);
            // SAFETY: main thread; `ChangeLevel` is `void (RunManager, bool completed, bool failed, int type)`.
            unsafe {
                call_thunk!(
                    RunManager::change_level(),
                    "RunManager.ChangeLevel",
                    fn(RunManager, MonoBool, MonoBool, i32) -> (),
                    (run, 1, 0, 0)
                )
            }
        }
        Command::ToggleLevelBan(index) if host => {
            let mut pools = lock(&POOLS);
            let allowed_count = pools.levels.iter().filter(|level| level.allowed).count();
            if let Some(level) = pools.levels.get_mut(index) {
                // At least one level must stay in the rotation.
                if !level.allowed || allowed_count > 1 {
                    level.allowed = !level.allowed;
                }
            }
            Ok(())
        }
        Command::TeleportToTruck => teleport_to_truck(),
        Command::RevealMap if in_game() => reveal_map(),
        Command::SetCinematic(active) if in_game() => set_cinematic(active),
        Command::DiscountShopItem if host && in_game() => {
            // The top 24 bits fit an f32 exactly, giving a uniform value in [0, 1).
            let unit = (next_random() >> 40) as f32 / (1u64 << 24) as f32;
            super::discount::apply(super::discount::fraction(settings::cheat().items, unit))
        }
        Command::UseExtraSlot => super::inventory::use_slot(),
        Command::SetFreecam(enabled) => set_freecam(enabled),
        Command::SetFreecamSmoothing(enabled) => set_freecam_smoothing(enabled),
        Command::UnlockAllCosmetics => {
            // SAFETY: the static field address was resolved at startup.
            let meta = MetaManager(require(
                unsafe { read_static(MetaManager::instance()) }.0,
                "MetaManager",
            )?);
            // SAFETY: main thread; `CosmeticUnlockAll` is `bool (MetaManager)`.
            unsafe {
                call_thunk!(
                    MetaManager::cosmetic_unlock_all(),
                    "MetaManager.CosmeticUnlockAll",
                    fn(MetaManager) -> MonoBool,
                    (meta)
                )
            }
            .map(drop)
        }
        Command::ResetCosmetics => {
            // SAFETY: the static field address was resolved at startup.
            let meta = MetaManager(require(
                unsafe { read_static(MetaManager::instance()) }.0,
                "MetaManager",
            )?);
            // SAFETY: main thread; `Reset` is `void (MetaManager)`.
            unsafe {
                call_thunk!(
                    MetaManager::reset(),
                    "MetaManager.Reset",
                    fn(MetaManager) -> (),
                    (meta)
                )
            }
        }
        Command::UnlockCosmetics(ref indices) => unlock_cosmetics(indices),
        Command::AddCosmeticTokens { rarity, count } => add_cosmetic_tokens(rarity, count),
        Command::RemoveCosmeticToken => remove_cosmetic_token(),
        Command::BackupCosmetics => {
            state::publish_backup_result(backup_cosmetics().unwrap_or_else(BackupResult::Failed));
            Ok(())
        }
        Command::RestoreCosmetics(ref name) => {
            state::publish_backup_result(
                restore_cosmetics(name).unwrap_or_else(BackupResult::Failed),
            );
            Ok(())
        }
        Command::TeleportFarthestBox if host_in_game => teleport_farthest_box(),
        Command::SpawnCosmeticBox(rarity) if host_in_game => spawn_cosmetic_box(rarity),
        Command::ChangeUpgrade {
            player,
            ref name,
            delta,
        } if host_in_game => match player_by_id(player) {
            Some(player) => change_upgrade(player, name, delta),
            None => Ok(()),
        },
        Command::SetCurrency(value) if host_in_game => {
            // SAFETY: the static field address was resolved at startup.
            let pun = PunManager(require(
                unsafe { read_static(PunManager::instance()) }.0,
                "PunManager",
            )?);
            let stat = require(mono::new_string("currency"), "stat name")?;
            // SAFETY: main thread; `SetRunStatSet` is `int (PunManager, string, int)`.
            unsafe {
                call_thunk!(
                    PunManager::set_run_stat_set(),
                    "PunManager.SetRunStatSet",
                    fn(PunManager, ObjPtr, i32) -> i32,
                    (pun, stat, value)
                )
            }
            .map(drop)
        }
        // Host-only commands are ignored on clients, mirroring the disabled buttons.
        _ => Ok(()),
    }
}

/// Upgrade levels of every player, read from the `StatsManager.playerUpgrade*` dictionaries of steam id to level; the names are the field names without that prefix, sorted.
///
/// The game also lists these dictionaries in `dictionaryOfDictionaries`, but that is a `SortedDictionary`, a tree that [`mono::dictionary_pairs`] cannot walk, so the fields are read directly.
fn upgrade_levels() -> Vec<PlayerUpgrades> {
    // SAFETY: the static field address was resolved at startup.
    let Some(stats) = (unsafe { read_static(StatsManager::instance()) }).non_null() else {
        return Vec::new();
    };
    let fields = [
        ("CrouchRest", stats.player_upgrade_crouch_rest()),
        (
            "DeathHeadBattery",
            stats.player_upgrade_death_head_battery(),
        ),
        ("ExtraJump", stats.player_upgrade_extra_jump()),
        ("Health", stats.player_upgrade_health()),
        ("Launch", stats.player_upgrade_launch()),
        ("MapPlayerCount", stats.player_upgrade_map_player_count()),
        ("Range", stats.player_upgrade_range()),
        ("Speed", stats.player_upgrade_speed()),
        ("Stamina", stats.player_upgrade_stamina()),
        ("Strength", stats.player_upgrade_strength()),
        ("Throw", stats.player_upgrade_throw()),
        ("TumbleClimb", stats.player_upgrade_tumble_climb()),
        ("TumbleWings", stats.player_upgrade_tumble_wings()),
    ];
    let upgrades: Vec<(String, Vec<(String, i32)>)> = fields
        .into_iter()
        .map(|(name, field)| {
            // SAFETY: `stats` is live; each field holds null or a live Dictionary<string, int>, copied before any managed call.
            let levels = unsafe { mono::dictionary_value_pairs::<i32>(read(field)) }
                .into_iter()
                // SAFETY: the keys are null or live strings.
                .filter_map(|(steam, level)| Some((unsafe { mono::read_string(steam) }?, level)))
                .collect();
            (name.to_owned(), levels)
        })
        .collect();

    players()
        .into_iter()
        .filter(|player| !player.0.is_null())
        .filter_map(|player| {
            // SAFETY: `player` is in the live player list; the field holds null or a string.
            let steam = unsafe { mono::read_string(read(player.steam_id())) }
                .filter(|id| !id.is_empty())?;
            let levels = upgrades
                .iter()
                .map(|(name, table)| UpgradeLevel {
                    name: name.clone(),
                    level: table
                        .iter()
                        .find(|(id, _)| *id == steam)
                        .map_or(0, |(_, level)| *level),
                })
                .collect();
            Some(PlayerUpgrades {
                player: player.0 as ObjectId,
                levels,
            })
        })
        .collect()
}

/// Changes an upgrade of `player` by `delta` levels through the game's tester command, which applies the effect at once (health, stamina, strength and so on); host only.
///
/// In multiplayer the RPC goes to everyone, so every client updates its copy of the stats; the game accepts it only from the host.
fn change_upgrade(player: PlayerAvatar, name: &str, delta: i32) -> CallResult<()> {
    // SAFETY: `player` is in the live player list; the field holds null or a string.
    let steam = unsafe { mono::read_string(read(player.steam_id())) }
        .filter(|id| !id.is_empty())
        .ok_or(CallError::Null("PlayerAvatar.steamID"))?;
    // SAFETY: the static field address was resolved at startup.
    let pun = PunManager(require(
        unsafe { read_static(PunManager::instance()) }.0,
        "PunManager",
    )?);
    let steam = require(mono::new_string(&steam), "steam id")?;
    let name = require(mono::new_string(name), "upgrade name")?;
    if SemiFunc::multiplayer()? {
        // SAFETY: main thread; the items are live strings and a boxed Int32.
        let parameters = unsafe {
            let delta = mono::box_value(unity::int32_class(), &delta);
            mono::new_object_array(&[steam, name, require(delta, "boxed delta")?])
        };
        // SAFETY: `pun` is live; the field holds its PhotonView.
        let view = unsafe { read(pun.photon_view()) };
        return view.send_rpc(
            "TesterUpgradeCommandRPC",
            unity::RPC_TARGET_ALL,
            require(parameters, "RPC parameters")?,
        );
    }
    // In single-player the RPC method is called directly, with an empty message info, as the game itself does.
    // SAFETY: main thread; allocating a value type class yields a boxed, zeroed PhotonMessageInfo.
    let info = require(
        unsafe { mono::alloc_object(unity::photon_message_info_class()) },
        "PhotonMessageInfo",
    )?;
    // SAFETY: main thread; `TesterUpgradeCommandRPC` is `void (PunManager, string, string, int, PhotonMessageInfo)` and takes the struct boxed in the thunk.
    unsafe {
        call_thunk!(
            PunManager::tester_upgrade_command_rpc(),
            "PunManager.TesterUpgradeCommandRPC",
            fn(PunManager, ObjPtr, ObjPtr, i32, ObjPtr) -> (),
            (pun, steam, name, delta, info)
        )
    }
}

fn heal_local_player() -> CallResult<()> {
    let Some(avatar) = local_avatar() else {
        return Ok(());
    };
    // SAFETY: `avatar` is live.
    let health = PlayerHealth(require(
        unsafe { read(avatar.player_health()) }.0,
        "PlayerHealth",
    )?);
    // SAFETY: main thread; `HealOther` is `void (PlayerHealth, int, bool)`.
    unsafe {
        call_thunk!(
            PlayerHealth::heal_other(),
            "PlayerHealth.HealOther",
            fn(PlayerHealth, i32, MonoBool) -> (),
            (health, 99_999, 1)
        )
    }
}

/// Position in front of the camera where spawned objects appear.
fn spawn_position(distance: f32) -> CallResult<Vector3> {
    let camera = SemiFunc::camera()?;
    let transform = Component::transform_of(camera.0)?;
    Ok(transform.position()? + transform.forward()? * distance - transform.up()?)
}

/// Spawns a prefab in front of the camera: over the network as master client, locally in single-player.
fn spawn_prefab(prefab: PrefabRef) -> CallResult<ObjPtr> {
    let prefab = PrefabRef(require(prefab.0, "PrefabRef")?);
    let mut spawned = std::ptr::null_mut();
    if SemiFunc::master_client()? {
        // SAFETY: `prefab` is live.
        let path = unsafe { read(prefab.resource_path()) };
        spawned =
            PhotonNetwork::instantiate_room(path, spawn_position(1.0)?, Quaternion::IDENTITY)?;
    }
    if !SemiFunc::multiplayer()? {
        spawned = Object::instantiate_at(
            prefab.prefab()?.0,
            spawn_position(2.0)?,
            Quaternion::IDENTITY,
        )?;
    }
    Ok(spawned)
}

fn spawn_valuable(prefab: PrefabRef, value: i32) -> CallResult<()> {
    let spawned = spawn_prefab(prefab)?;
    if !spawned.is_null() && value > 0 {
        let valuable = GameObject(spawned).component(ValuableObject::type_object())?;
        if let Some(valuable) = ValuableObject(valuable).non_null() {
            // SAFETY: `valuable` is a live component of the spawned object.
            unsafe { write(valuable.dollar_value_override(), value) };
        }
    }
    Ok(())
}

fn spawn_cosmetic_box(rarity: usize) -> CallResult<()> {
    if rarity >= COSMETIC_RARITIES {
        return Ok(());
    }
    // SAFETY: the static field address was resolved at startup.
    let director = ValuableDirector(require(
        unsafe { read_static(ValuableDirector::instance()) }.0,
        "ValuableDirector",
    )?);
    // SAFETY: `director` is live; the list holds CosmeticWorldObjectSetup objects.
    let setups =
        unsafe { list::<CosmeticWorldObjectSetup>(read(director.cosmetic_world_object_setups())) };
    let Some(setup) = setups.get(rarity).and_then(|s| s.non_null()) else {
        return Ok(());
    };
    // SAFETY: `setup` is live.
    spawn_prefab(unsafe { read(setup.prefab()) }).map(drop)
}

fn spawn_enemy(setup: EnemySetup) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let generator = LevelGenerator(require(
        unsafe { read_static(LevelGenerator::instance()) }.0,
        "LevelGenerator",
    )?);
    // SAFETY: `generator` is live; the list holds LevelPoint components.
    let points = unsafe { list::<ObjPtr>(read(generator.level_path_points())) };
    let Some(&point) = points.first() else {
        return Ok(());
    };
    let position = Component::transform_of(point)?.position()?;
    let position = unity::boxed_vector3(position);
    // SAFETY: main thread; `EnemySpawn` is `void (LevelGenerator, EnemySetup, Vector3)`.
    unsafe {
        call_thunk!(
            LevelGenerator::enemy_spawn(),
            "LevelGenerator.EnemySpawn",
            fn(LevelGenerator, EnemySetup, *const mono::Boxed<Vector3>) -> (),
            (generator, setup, position.as_ptr())
        )
    }
}

fn kill_all_enemies() -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(EnemyDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `director` is live; the list holds EnemyParent objects.
    let parents = unsafe { list::<EnemyParent>(read(director.enemies_spawned())) };
    for parent in parents.into_iter().filter(|p| !p.0.is_null()) {
        // SAFETY: `parent` is live; the enemy field holds null or a live Enemy.
        let (spawned, enemy) = unsafe { (flag(read(parent.spawned())), read(parent.enemy())) };
        // SAFETY: checked for null before reading.
        let despawning = enemy
            .non_null()
            .is_some_and(|e| unsafe { read(e.current_state()) } == EnemyState::despawn());
        if spawned && !despawning {
            // SAFETY: main thread; `Despawn` takes no arguments.
            unsafe { EnemyParent::despawn().invoke(parent.0, &mut []) }
                .map_err(|_| CallError::Exception("EnemyParent.Despawn"))?;
        }
    }
    Ok(())
}

fn set_voice_chat(dead: bool) -> CallResult<()> {
    let Some(avatar) = local_avatar() else {
        return Ok(());
    };
    // SAFETY: `avatar` is live; the chat field holds null or a live object.
    let (fetched, chat) = unsafe {
        (
            flag(read(avatar.voice_chat_fetched())),
            read(avatar.voice_chat()),
        )
    };
    let Some(chat) = chat.non_null().filter(|_| fetched) else {
        return Ok(());
    };
    // SAFETY: `chat` is live.
    if flag(unsafe { read(chat.in_lobby_mixer()) }) != dead {
        // SAFETY: main thread; `ToggleMixer` is `void (PlayerVoiceChat, bool, bool)`.
        unsafe {
            call_thunk!(
                PlayerVoiceChat::toggle_mixer(),
                "PlayerVoiceChat.ToggleMixer",
                fn(PlayerVoiceChat, MonoBool, MonoBool) -> (),
                (chat, MonoBool::from(dead), 0)
            )
        }?;
    }
    Ok(())
}

/// Changes the value of every valuable by healing (positive) or damaging (negative) it.
fn heal_all_valuables(amount: f32) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(ValuableDirector::instance()) }).non_null() else {
        return Ok(());
    };
    let multiplayer = SemiFunc::multiplayer()?;
    // SAFETY: `director` is live; the list holds ValuableObject components.
    for valuable in unsafe { list::<ValuableObject>(read(director.valuable_list())) } {
        let Some(valuable) = valuable.non_null() else {
            continue;
        };
        // SAFETY: `valuable` is live; nested fields hold null or live objects.
        let detector = unsafe {
            read(valuable.phys_grab_object())
                .non_null()
                .map(|grab| read(grab.impact_detector()))
        };
        if let Some(detector) = detector.and_then(PhysGrabObjectImpactDetector::non_null) {
            heal_object(detector, amount, multiplayer)?;
        }
    }
    Ok(())
}

fn heal_object(
    detector: PhysGrabObjectImpactDetector,
    amount: f32,
    multiplayer: bool,
) -> CallResult<()> {
    if multiplayer {
        // SAFETY: main thread; the boxes use the managed classes of their values.
        let parameters = unsafe {
            let amount = mono::box_value(unity::single_class(), &amount);
            let point = mono::box_value(unity::vector3_class(), &Vector3::ZERO);
            mono::new_object_array(&[amount, point])
        };
        // SAFETY: `detector` is live.
        let view = unsafe { read(detector.photon_view()) };
        view.send_rpc(
            "HealRPC",
            unity::RPC_TARGET_ALL,
            require(parameters, "RPC parameters")?,
        )
    } else {
        let point = unity::boxed_vector3(Vector3::ZERO);
        // SAFETY: main thread; `HealLogic` is `void (PhysGrabObjectImpactDetector, float, Vector3)`.
        unsafe {
            call_thunk!(
                PhysGrabObjectImpactDetector::heal_logic(),
                "PhysGrabObjectImpactDetector.HealLogic",
                fn(PhysGrabObjectImpactDetector, f32, *const mono::Boxed<Vector3>) -> (),
                (detector, amount, point.as_ptr())
            )
        }
    }
}

fn activate_next_extraction() -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(RoundDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `director` is live; the list holds GameObjects.
    for object in unsafe { list::<GameObject>(read(director.extraction_point_list())) } {
        if object.0.is_null() {
            continue;
        }
        let Some(point) =
            ExtractionPoint(object.component(ExtractionPoint::type_object())?).non_null()
        else {
            continue;
        };
        // SAFETY: `point` is a live component.
        let (state, locked) =
            unsafe { (read(point.current_state()), flag(read(point.is_locked()))) };
        if state == ExtractionState::idle() && !locked {
            // SAFETY: main thread; `OnClick` is `void (ExtractionPoint)`.
            return unsafe {
                call_thunk!(
                    ExtractionPoint::on_click(),
                    "ExtractionPoint.OnClick",
                    fn(ExtractionPoint) -> (),
                    (point)
                )
            };
        }
    }
    Ok(())
}

fn alive_local_avatar() -> Option<PlayerAvatar> {
    // SAFETY: the avatar is live.
    local_avatar().filter(|avatar| !flag(unsafe { read(avatar.dead_set()) }))
}

/// Bad luck count that makes the box spawn roll certain: each point adds 25 to a chance rolled against 100.
const CERTAIN_BOX_BAD_LUCK: i32 = 4;

/// Whether [`apply_box_spawn`] switched the current director to spawning every rarity, so only then is it switched back.
static ALL_RARITIES_SET: AtomicBool = AtomicBool::new(false);

/// Applies the cosmetic box spawn mode; host only, since only the host generates the level.
///
/// The game reads both values once, while it generates a level, so the mode must be chosen before entering the level.
/// - "at least one": the run's bad luck counter, which normally grows by one for every level without a box, is kept at [`CERTAIN_BOX_BAD_LUCK`], so the first roll always succeeds; the game resets it after a box spawns, and later rolls of the same level use the normal chance.
/// - "all rarities": the director's debug mode spawns one box of each rarity instead of rolling. It is set only in regular levels, because that mode skips the game's own check for the lobby and the shop.
fn apply_box_spawn(mode: BoxSpawn) -> CallResult<()> {
    if mode == BoxSpawn::AtLeastOne {
        // SAFETY: the static field address was resolved at startup.
        if let Some(run) = unsafe { read_static(RunManager::instance()) }.non_null() {
            // SAFETY: `run` is live.
            unsafe {
                let counter = run.cosmetic_world_object_bad_luck_count();
                if read(counter) < CERTAIN_BOX_BAD_LUCK {
                    write(counter, CERTAIN_BOX_BAD_LUCK);
                }
            }
        }
    }

    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(ValuableDirector::instance()) }).non_null() else {
        ALL_RARITIES_SET.store(false, Ordering::Relaxed);
        return Ok(());
    };
    let all = mode == BoxSpawn::AllRarities && SemiFunc::is_level()?;
    let value = if all {
        ALL_RARITIES_SET.store(true, Ordering::Relaxed);
        CosmeticBoxDebug::all()
    } else if ALL_RARITIES_SET.swap(false, Ordering::Relaxed) {
        CosmeticBoxDebug::normal()
    } else {
        return Ok(());
    };
    // SAFETY: `director` is live; the field is an enum stored as `int`.
    unsafe { write(director.cosmetic_world_object_debug(), value) };
    Ok(())
}

/// Reads the cosmetic box limit of the current level, mirroring the check in `CosmeticWorldObject.ExtractRPC`.
///
/// The game counts a box while fewer than `loops + 1` have been counted, where `loops` is `levelsCompleted / cosmeticWorldObjectsLevelLoop` clamped to `cosmeticWorldObjectsLevelLoopsMax`, and skips the check when the director spawns every rarity.
/// The values are computed here rather than through `CosmeticWorldObjectLevelLoopsClampedGet`, which the "max box attempts" hook replaces.
fn box_limit_view(remove_limit: bool) -> Option<BoxLimitView> {
    if !in_game() {
        return None;
    }
    // SAFETY: the static field addresses were resolved at startup.
    let (valuables, run, round) = unsafe {
        (
            read_static(ValuableDirector::instance()).non_null()?,
            read_static(RunManager::instance()).non_null()?,
            read_static(RoundDirector::instance()).non_null()?,
        )
    };
    // SAFETY: the three objects are live; the extracted list holds enum values stored as `int`.
    let (step, max_loops, levels, debug, cooldown, extracted) = unsafe {
        (
            read(valuables.cosmetic_world_objects_level_loop()),
            read(valuables.cosmetic_world_objects_level_loops_max()),
            read(run.levels_completed()),
            read(valuables.cosmetic_world_object_debug()),
            read(run.cosmetic_world_object_cooldown()),
            mono::list_slice::<i32>(read(round.cosmetic_world_objects_extracted())).len(),
        )
    };
    let max_loops = max_loops.max(0);
    let game_loops = levels.checked_div(step).unwrap_or(0).clamp(0, max_loops);
    let loops = if remove_limit { max_loops } else { game_loops };
    Some(BoxLimitView {
        extracted,
        limit: (debug != CosmeticBoxDebug::all()).then_some(loops + 1),
        game_limit: game_loops + 1,
        max_limit: max_loops + 1,
        cooldown: cooldown.max(0.0),
    })
}

/// Level the freecam was switched on in, as an object id; `0` while it is off.
static FREECAM_LEVEL: AtomicUsize = AtomicUsize::new(0);

/// Returns the chat command handler that runs the freecam, if it exists.
fn command_handler() -> Option<DebugCommandHandler> {
    // SAFETY: the static field address was resolved at startup.
    unsafe { read_static(DebugCommandHandler::instance()) }.non_null()
}

/// Returns the current level, as an object id; `0` without a run.
fn current_level() -> ObjectId {
    // SAFETY: the static field address was resolved at startup; the run manager is live.
    unsafe { read_static(RunManager::instance()) }
        .non_null()
        .map_or(0, |run| unsafe { read(run.level_current()) }.0 as ObjectId)
}

/// Whether the game's freecam is on.
fn freecam_active() -> bool {
    // SAFETY: the handler is live.
    command_handler().is_some_and(|handler| flag(unsafe { read(handler.debug_free_cam()) }))
}

/// Switches the game's freecam, the developers' `/freecam` command.
///
/// The game moves it in `DebugCommandHandler.Update`: movement keys fly, jump and crouch go up and down, sprint doubles the speed, the scroll wheel changes the speed and the map key teleports the player to the camera.
/// Switching on starts at the current camera position, as the command does.
fn set_freecam(enabled: bool) -> CallResult<()> {
    let handler = DebugCommandHandler(require(
        command_handler().map_or(std::ptr::null_mut(), |h| h.0),
        "DebugCommandHandler",
    )?);
    if enabled {
        let camera = SemiFunc::camera()?
            .non_null()
            .ok_or(CallError::Null("Camera"))?;
        let position = Component::transform_of(camera.0)?.position()?;
        // SAFETY: `handler` is live; the fields are plain values.
        unsafe {
            write(handler.freecam_position(), position);
            write(handler.freecam_smoothed_position(), position);
            write(handler.freecam_velocity(), Vector3::default());
        }
        FREECAM_LEVEL.store(current_level(), Ordering::Relaxed);
    } else {
        FREECAM_LEVEL.store(0, Ordering::Relaxed);
    }
    // SAFETY: `handler` is live.
    unsafe { write(handler.debug_free_cam(), MonoBool::from(enabled)) };
    Ok(())
}

/// Switches the freecam's movement and look smoothing.
fn set_freecam_smoothing(enabled: bool) -> CallResult<()> {
    let handler = DebugCommandHandler(require(
        command_handler().map_or(std::ptr::null_mut(), |h| h.0),
        "DebugCommandHandler",
    )?);
    // SAFETY: `handler` is live; clearing the velocity mirrors the game's `/fcsmooth` command.
    unsafe {
        write(handler.freecam_smoothing(), MonoBool::from(enabled));
        if !enabled {
            write(handler.freecam_velocity(), Vector3::default());
        }
    }
    Ok(())
}

/// Switches the freecam off once the level changes: its position belongs to the previous level and would leave the camera in the void.
fn guard_freecam() -> CallResult<()> {
    let level = FREECAM_LEVEL.load(Ordering::Relaxed);
    if level == 0 || !freecam_active() {
        FREECAM_LEVEL.store(0, Ordering::Relaxed);
        return Ok(());
    }
    if current_level() != level {
        crate::log_info!("freecam switched off: the level changed");
        set_freecam(false)?;
    }
    Ok(())
}

/// Freecam state for the menu; `None` while the game has no command handler.
fn freecam_view() -> Option<FreecamView> {
    let handler = command_handler()?;
    // SAFETY: `handler` is live.
    unsafe {
        Some(FreecamView {
            enabled: flag(read(handler.debug_free_cam())),
            smoothing: flag(read(handler.freecam_smoothing())),
            speed: read(handler.freecam_speed()),
        })
    }
}

/// Removes the covers of unexplored modules from the local map, as walking into each module would.
///
/// Only the map graphic changes: `RoomVolume.Explored` stays unset, so entering a module still counts as scouting.
/// Covers hidden earlier are destroyed but stay in the list; `Hide` returns early for them because their `animating` flag is already set.
fn reveal_map() -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(map) = (unsafe { read_static(Map::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `map` is live; the list holds null or MapModule components.
    for module in unsafe { list::<MapModule>(read(map.map_modules())) } {
        let Some(module) = module.non_null() else {
            continue;
        };
        // SAFETY: main thread; `Hide` is `void (MapModule)`.
        unsafe {
            call_thunk!(
                MapModule::hide(),
                "MapModule.Hide",
                fn(MapModule) -> (),
                (module)
            )
        }?;
    }
    Ok(())
}

fn teleport_to_truck() -> CallResult<()> {
    let Some(avatar) = alive_local_avatar() else {
        return Ok(());
    };
    // SAFETY: the static field address was resolved at startup.
    let truck = require(
        unsafe { read_static(TruckSafetySpawnPoint::instance()) }.0,
        "TruckSafetySpawnPoint",
    )?;
    let target = Component::transform_of(truck)?.position()?;
    // SAFETY: `avatar` is live.
    unsafe { read(avatar.player_transform()) }.set_world_position(target)
}

fn teleport_farthest_box() -> CallResult<()> {
    let Some(avatar) = alive_local_avatar() else {
        return Ok(());
    };
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(RoundDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `avatar` is live.
    let player_pos = unsafe { read(avatar.player_transform()) }.position()?;
    let mut farthest: Option<(f32, Transform)> = None;
    // SAFETY: `director` is live; the list holds CosmeticWorldObject components.
    for item in unsafe { list::<CosmeticWorldObject>(read(director.cosmetic_world_objects())) } {
        if item.0.is_null() {
            continue;
        }
        let transform = Component::transform_of(item.0)?;
        let distance = player_pos.distance(transform.position()?);
        if farthest.is_none_or(|(best, _)| distance > best) {
            farthest = Some((distance, transform));
        }
    }
    if let Some((_, transform)) = farthest {
        transform.set_world_position(spawn_position(2.0)?)?;
    }
    Ok(())
}

fn build_view() -> GameView {
    let mut view = GameView {
        in_game: in_game(),
        is_client: is_client(),
        ..GameView::default()
    };

    if let Some(avatar) = local_avatar() {
        view.local_player = Some(avatar.0 as ObjectId);
        // SAFETY: `avatar` is live; nested fields hold null or live objects.
        unsafe {
            view.local_dead = flag(read(avatar.dead_set())) || flag(read(avatar.is_disabled()));
            if let Some(health) = read(avatar.player_health()).non_null() {
                if !view.local_dead {
                    view.local_health = Some((read(health.health()), read(health.max_health())));
                }
            }
            let chat = read(avatar.voice_chat());
            if flag(read(avatar.voice_chat_fetched())) && !chat.0.is_null() {
                view.voice_dead_mixer = Some(flag(read(chat.in_lobby_mixer())));
            }
        }
    }

    view.players = players()
        .into_iter()
        .filter(|player| !player.0.is_null())
        .map(|player| PlayerInfo {
            id: player.0 as ObjectId,
            name: SemiFunc::player_name(player)
                .ok()
                .flatten()
                .unwrap_or_default(),
            // SAFETY: `player` is in the live player list.
            dead: flag(unsafe { read(player.dead_set()) }),
            // SAFETY: same as above.
            disabled: flag(unsafe { read(player.is_disabled()) }),
        })
        .collect();
    view.upgrade_levels = upgrade_levels();

    let (upgrades, packs) = {
        let items = lock(&FRAME_ITEMS);
        (items.upgrades.clone(), items.packs.clone())
    };
    view.upgrades = upgrades
        .into_iter()
        .map(|id| ItemUpgrade(id as ObjPtr))
        .filter_map(|upgrade| {
            // SAFETY: the id was collected from a live upgrade during this frame's Update loop.
            let toggle = unsafe { read(upgrade.item_toggle()) }.non_null()?;
            Some(UsableItem {
                id: upgrade.0 as ObjectId,
                kind: upgrade_kind(upgrade),
                // SAFETY: `toggle` is live.
                used: flag(unsafe { read(toggle.toggle_state()) }),
            })
        })
        .collect();
    view.health_packs = packs
        .into_iter()
        .map(|id| ItemHealthPack(id as ObjPtr))
        .filter_map(|pack| {
            // SAFETY: the id was collected from a live medkit during this frame's Update loop.
            let toggle = unsafe { read(pack.item_toggle()) }.non_null()?;
            Some(UsableItem {
                id: pack.0 as ObjectId,
                kind: health_pack_kind(pack),
                // SAFETY: `toggle` is live.
                used: flag(unsafe { read(toggle.toggle_state()) }),
            })
        })
        .collect();

    {
        let pools = lock(&POOLS);
        view.enemy_names = pools.enemies.iter().map(|e| e.0.clone()).collect();
        view.enemy_types.clone_from(&pools.enemy_types);
        view.item_names = pools.items.iter().map(|i| i.0.clone()).collect();
        view.valuable_names = pools.valuables.iter().map(|v| v.0.clone()).collect();
        view.levels = pools
            .levels
            .iter()
            .map(|level| LevelInfo {
                name: level.name.clone(),
                banned: !level.allowed,
            })
            .collect();
    }

    // SAFETY: static field addresses were resolved at startup; fields are read from non-null objects.
    unsafe {
        view.levels_completed = read_static(RunManager::instance())
            .non_null()
            .map(|run| read(run.levels_completed()));
        view.extraction_active = read_static(RoundDirector::instance())
            .non_null()
            .map(|director| flag(read(director.extraction_point_active())));
        view.truck_available = !read_static(TruckSafetySpawnPoint::instance()).0.is_null();
        view.pack = pack::view();
        view.gun_range = super::aimbot::last_gun_range();
        view.cinematic = in_game().then(|| !read_static(RecordingDirector::instance()).0.is_null());
        view.discount = super::discount::view();
        view.max_players = read_static(GameManager::instance())
            .non_null()
            .map(|manager| {
                (
                    read(manager.max_players()),
                    read(manager.max_players_photon()),
                )
            });
        if let Some(stats) = read_static(StatsManager::instance()).non_null() {
            view.currency = call_thunk!(
                StatsManager::get_run_stat_currency(),
                "StatsManager.GetRunStatCurrency",
                fn(StatsManager) -> i32,
                (stats)
            )
            .ok();
        }
    }
    view.cosmetics = cosmetics_view();
    view.freecam = freecam_view();
    view.box_limit = box_limit_view(settings::cheat().cosmetics.remove_limit);
    view
}

/// Turns the game's cinematic mode on or off, as its `/cinematic` command does.
///
/// While `RecordingDirector` exists the game hides its HUD, the flashlight and the camera animation and lights the player; it ends the mode itself in the lobby menu. The menu overlay of the mod is drawn separately and stays.
fn set_cinematic(active: bool) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let director = GameDirector(require(
        unsafe { read_static(GameDirector::instance()) }.0,
        "GameDirector",
    )?);
    // SAFETY: main thread; `CommandRecordingDirectorSet` is `RecordingDirector (GameDirector, bool)`.
    unsafe {
        call_thunk!(
            GameDirector::command_recording_director_set(),
            "GameDirector.CommandRecordingDirectorSet",
            fn(GameDirector, MonoBool) -> ObjPtr,
            (director, MonoBool::from(active))
        )
    }
    .map(drop)
}

/// Keeps the lobby size at the "max players" setting; runs every frame for the host or in single-player, which includes the main menu.
///
/// `GameManager.SetMaxPlayers` stores the size for the next lobby and, in a lobby the player hosts, resizes the Photon room and the Steam lobby. It is called only when the size differs, aimed at the size the game can reach (its Photon limit, which it lowers itself when the server refuses a room), so it never repeats every frame.
fn apply_max_players(cheat: &CheatSettings) -> CallResult<()> {
    if !cheat.lobby.limit_players {
        return Ok(());
    }
    // SAFETY: the static field address was resolved at startup.
    let Some(manager) = (unsafe { read_static(GameManager::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `manager` is live.
    let (current, limit) = unsafe {
        (
            read(manager.max_players()),
            read(manager.max_players_photon()),
        )
    };
    let target = cheat.lobby.max_players.min(limit.max(1));
    if current == target {
        return Ok(());
    }
    crate::log_info!("max players: {current} -> {target}");
    // SAFETY: main thread; `SetMaxPlayers` is `void (GameManager, int)`.
    unsafe {
        call_thunk!(
            GameManager::set_max_players(),
            "GameManager.SetMaxPlayers",
            fn(GameManager, i32) -> (),
            (manager, target)
        )
    }
}

/// Whether [`apply_no_aggro`] added the local player to the current `EnemyDirector.debugNoVision`, so turning the option off removes only its own entry.
static NO_AGGRO_ADDED: AtomicBool = AtomicBool::new(false);

/// Keeps the local player in or out of `EnemyDirector.debugNoVision` according to the "no aggro" option.
///
/// The game consults this tester list (filled by the `/noaggro` debug command) in enemy vision, chase start and several enemy-specific attacks, but not in hearing, so noise still draws enemies to investigate.
/// Vision runs only on the master client, so the entry has an effect only for the host. Every level creates a new director with an empty list, so the entry is added again on each level.
fn apply_no_aggro(cheat: &CheatSettings) -> CallResult<()> {
    let enabled = cheat.enemies.no_aggro;
    if !enabled && !NO_AGGRO_ADDED.load(Ordering::Relaxed) {
        return Ok(());
    }
    // SAFETY: main thread; the static fields hold null or live objects.
    let (director, player) = unsafe {
        (
            read_static(EnemyDirector::instance()),
            read_static(PlayerAvatar::instance()),
        )
    };
    let (Some(director), Some(player)) = (director.non_null(), player.non_null()) else {
        return Ok(());
    };
    // SAFETY: both objects are live.
    let (list, steam_id) = unsafe { (read(director.debug_no_vision()), read(player.steam_id())) };
    let list = require(list, "EnemyDirector.debugNoVision")?;
    // The id is assigned asynchronously after the player spawns; until then (null or empty) there is nothing to add.
    // SAFETY: `steam_id` is null or a live string.
    let Some(id) = (unsafe { mono::read_string(steam_id) }).filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    // SAFETY: `list` is a live List<string> of null or live strings, read before any managed call can modify it.
    let listed = unsafe { mono::list_slice::<ObjPtr>(list) }
        .iter()
        .any(|&entry| unsafe { mono::read_string(entry) }.as_deref() == Some(id.as_str()));
    if enabled == listed {
        if !enabled {
            NO_AGGRO_ADDED.store(false, Ordering::Relaxed);
        }
        return Ok(());
    }

    let (name, label) = if enabled {
        (c"Add", "List<string>.Add")
    } else {
        (c"Remove", "List<string>.Remove")
    };
    let method = collection_method(list, name, 1, label)?;
    // SAFETY: main thread; both methods take one string, passed as the object pointer.
    unsafe { method.invoke(list, &mut [steam_id.cast()]) }
        .map_err(|_| CallError::Exception(label))?;
    NO_AGGRO_ADDED.store(enabled, Ordering::Relaxed);
    Ok(())
}

/// Finds a method with `params` parameters on the runtime class of `collection`.
///
/// Constructed generics such as `List<string>` cannot be looked up by name, so the class is taken from a live instance. `label` names the method in errors.
pub(crate) fn collection_method(
    collection: ObjPtr,
    name: &'static CStr,
    params: i32,
    label: &'static str,
) -> CallResult<mono::Method> {
    // SAFETY: callers pass a live managed object.
    let class =
        unsafe { mono::object_class(collection, c"List`1") }.ok_or(CallError::Null(label))?;
    class
        .method(name, mono::MethodQuery::Params(params))
        .map_err(|error| {
            crate::log_warn!("{error}");
            CallError::Unavailable(label)
        })
}

/// The cosmetics catalog with the `MetaManager` and asset count it was built from.
struct CosmeticCatalog {
    meta: ObjectId,
    count: usize,
    entries: Arc<[CosmeticInfo]>,
}

static COSMETIC_CATALOG: Mutex<Option<CosmeticCatalog>> = Mutex::new(None);

/// Returns the live `MetaManager`.
fn meta_manager() -> CallResult<MetaManager> {
    // SAFETY: the static field address was resolved at startup.
    let meta = unsafe { read_static(MetaManager::instance()) };
    Ok(MetaManager(require(meta.0, "MetaManager")?))
}

/// Reads the cosmetics collection of the local profile; `None` until `MetaManager` exists.
fn cosmetics_view() -> Option<CosmeticsView> {
    // SAFETY: the static field address was resolved at startup.
    let meta = unsafe { read_static(MetaManager::instance()) }.non_null()?;
    // SAFETY: `meta` is live; the lists hold null or live assets, and ints.
    let (assets, unlocks, tokens) = unsafe {
        (
            list::<CosmeticAsset>(read(meta.cosmetic_assets())),
            list::<i32>(read(meta.cosmetic_unlocks())),
            list::<i32>(read(meta.cosmetic_tokens())),
        )
    };
    let catalog = cosmetic_catalog(meta, &assets);
    Some(CosmeticsView::new(catalog, &unlocks, &tokens))
}

/// Returns the cached catalog, rebuilding it when the collection changes.
///
/// The asset list is fixed once `MetaManager` has loaded, so names are read once instead of every frame.
fn cosmetic_catalog(meta: MetaManager, assets: &[CosmeticAsset]) -> Arc<[CosmeticInfo]> {
    let id = meta.0 as ObjectId;
    if let Some(catalog) = lock(&COSMETIC_CATALOG)
        .as_ref()
        .filter(|catalog| catalog.meta == id && catalog.count == assets.len())
    {
        return Arc::clone(&catalog.entries);
    }

    // SAFETY: `meta` is live; the list holds null or live type assets.
    let types: Vec<(i32, String)> =
        unsafe { list::<CosmeticTypeAsset>(read(meta.cosmetic_type_assets())) }
            .into_iter()
            .filter_map(|asset| asset.non_null())
            // SAFETY: `asset` is live; its name is null or a live string.
            .map(|asset| unsafe {
                (
                    read(asset.cosmetic_type()),
                    mono::read_string(read(asset.type_name())).unwrap_or_default(),
                )
            })
            .collect();
    let stages = [
        (CosmeticStatus::wip(), CosmeticStage::Wip),
        (
            CosmeticStatus::first_iteration(),
            CosmeticStage::FirstIteration,
        ),
        (CosmeticStatus::need_revision(), CosmeticStage::NeedRevision),
        (CosmeticStatus::finalized(), CosmeticStage::Finalized),
    ];
    let entries: Arc<[CosmeticInfo]> = assets
        .iter()
        .enumerate()
        .map(|(index, asset)| {
            let Some(asset) = asset.non_null() else {
                return CosmeticInfo {
                    name: format!("#{index}"),
                    type_name: String::new(),
                    rarity: 0,
                    stage: CosmeticStage::Unknown,
                };
            };
            // SAFETY: `asset` is live; its name is null or a live string.
            let (name, kind, rarity, status) = unsafe {
                (
                    mono::read_string(read(asset.asset_name())).unwrap_or_default(),
                    read(asset.cosmetic_type()),
                    read(asset.rarity()),
                    read(asset.status()),
                )
            };
            CosmeticInfo {
                name: if name.is_empty() {
                    format!("#{index}")
                } else {
                    name
                },
                type_name: types
                    .iter()
                    .find(|(type_id, _)| *type_id == kind)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_default(),
                rarity: usize::try_from(rarity).unwrap_or(0),
                stage: stages
                    .iter()
                    .find(|(value, _)| *value == status)
                    .map_or(CosmeticStage::Unknown, |(_, stage)| *stage),
            }
        })
        .collect();
    log_catalog(&entries);
    *lock(&COSMETIC_CATALOG) = Some(CosmeticCatalog {
        meta: id,
        count: assets.len(),
        entries: Arc::clone(&entries),
    });
    entries
}

/// Logs how many cosmetics the catalog has per development stage, e.g. `cosmetics catalog: 120 total, Finalized 118, WIP 2`.
fn log_catalog(entries: &[CosmeticInfo]) {
    let stages: Vec<String> = CosmeticStage::ALL
        .iter()
        .filter_map(|&stage| {
            let count = entries.iter().filter(|info| info.stage == stage).count();
            (count > 0).then(|| format!("{} {count}", stage.label()))
        })
        .collect();
    crate::log_info!(
        "cosmetics catalog: {} total, {}",
        entries.len(),
        stages.join(", ")
    );
}

/// Unlocks the cosmetics with these indices in `MetaManager.cosmeticAssets`, skipping missing and already unlocked ones.
///
/// Indices are added to `cosmeticUnlocks` directly and the collection is saved once, while `CosmeticUnlock` would save after every cosmetic.
fn unlock_cosmetics(indices: &[usize]) -> CallResult<()> {
    let meta = meta_manager()?;
    // SAFETY: `meta` is live.
    let unlocks = require(
        unsafe { read(meta.cosmetic_unlocks()) },
        "MetaManager.cosmeticUnlocks",
    )?;
    // SAFETY: `meta` is live; the lists hold null or live assets, and ints. Both are copied before any managed call.
    let (assets, mut unlocked) = unsafe {
        (
            list::<CosmeticAsset>(read(meta.cosmetic_assets())),
            list::<i32>(unlocks),
        )
    };
    let add = collection_method(unlocks, c"Add", 1, "List<int>.Add")?;
    let mut added = 0usize;
    for &index in indices {
        let Ok(mut value) = i32::try_from(index) else {
            continue;
        };
        let exists = assets.get(index).is_some_and(|asset| !asset.0.is_null());
        if !exists || unlocked.contains(&value) {
            continue;
        }
        // SAFETY: main thread; `Add(int)` receives a pointer to its int argument.
        unsafe { add.invoke(unlocks, &mut [(&raw mut value).cast()]) }
            .map_err(|_| CallError::Exception("List<int>.Add"))?;
        unlocked.push(value);
        added += 1;
    }
    if added > 0 {
        save_meta(meta)?;
        crate::log_info!("unlocked {added} cosmetics");
    }
    Ok(())
}

/// Adds unspent tokens of `rarity` to `MetaManager.cosmeticTokens`.
///
/// The list is changed directly and saved once: `CosmeticTokenAdd` saves after every token and throws while the HUD token row does not exist, e.g. in the main menu.
fn add_cosmetic_tokens(rarity: usize, count: u32) -> CallResult<()> {
    if rarity >= COSMETIC_RARITIES {
        return Ok(());
    }
    let Ok(mut rarity) = i32::try_from(rarity) else {
        return Ok(());
    };
    let meta = meta_manager()?;
    // SAFETY: `meta` is live.
    let tokens = require(
        unsafe { read(meta.cosmetic_tokens()) },
        "MetaManager.cosmeticTokens",
    )?;
    let add = collection_method(tokens, c"Add", 1, "List<int>.Add")?;
    for _ in 0..count.min(MAX_TOKENS_PER_ADD) {
        // SAFETY: main thread; `Add(int)` receives a pointer to its int argument.
        unsafe { add.invoke(tokens, &mut [(&raw mut rarity).cast()]) }
            .map_err(|_| CallError::Exception("List<int>.Add"))?;
    }
    save_cosmetic_tokens(meta)
}

/// Removes the most recently added unspent token, the one the cosmetic machine would spend next.
fn remove_cosmetic_token() -> CallResult<()> {
    let meta = meta_manager()?;
    // SAFETY: `meta` is live.
    let tokens = require(
        unsafe { read(meta.cosmetic_tokens()) },
        "MetaManager.cosmeticTokens",
    )?;
    // SAFETY: `tokens` is a live List<int>.
    let len = unsafe { mono::list_slice::<i32>(tokens) }.len();
    let Some(Ok(mut last)) = len.checked_sub(1).map(i32::try_from) else {
        return Ok(());
    };
    let remove_at = collection_method(tokens, c"RemoveAt", 1, "List<int>.RemoveAt")?;
    // SAFETY: main thread; `RemoveAt(int)` receives a pointer to its int argument, a valid index.
    unsafe { remove_at.invoke(tokens, &mut [(&raw mut last).cast()]) }
        .map_err(|_| CallError::Exception("List<int>.RemoveAt"))?;
    save_cosmetic_tokens(meta)
}

/// Saves the collection and redraws the HUD token row if it exists.
fn save_cosmetic_tokens(meta: MetaManager) -> CallResult<()> {
    save_meta(meta)?;
    refresh_token_row()
}

/// Writes the in-memory collection to the save file.
fn save_meta(meta: MetaManager) -> CallResult<()> {
    // SAFETY: main thread; `Save` is `void (MetaManager)`.
    unsafe {
        call_thunk!(
            MetaManager::save(),
            "MetaManager.Save",
            fn(MetaManager) -> (),
            (meta)
        )
    }
}

/// Redraws the HUD token row if it exists.
fn refresh_token_row() -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    if let Some(row) = unsafe { read_static(CosmeticTokenUi::instance()) }.non_null() {
        // SAFETY: main thread; `Setup` is `void (CosmeticTokenUI)`.
        unsafe {
            call_thunk!(
                CosmeticTokenUi::setup(),
                "CosmeticTokenUI.Setup",
                fn(CosmeticTokenUi) -> (),
                (row)
            )
        }?;
    }
    Ok(())
}

/// Path of the cosmetics save file: `<persistentDataPath>/<MetaManager.savePath>.es3`.
fn cosmetics_save_path(meta: MetaManager) -> CallResult<PathBuf> {
    let dir = Application::persistent_data_path()?
        .ok_or(CallError::Null("Application.persistentDataPath"))?;
    // SAFETY: `meta` is live; the field holds null or a live string.
    let name = unsafe { mono::read_string(read(meta.save_path())) }
        .ok_or(CallError::Null("MetaManager.savePath"))?;
    Ok(PathBuf::from(dir).join(format!("{name}.es3")))
}

/// Copies the cosmetics save file into the backup folder, saving the collection first so the file is current.
fn backup_cosmetics() -> Result<BackupResult, String> {
    let meta = meta_manager().map_err(|e| e.to_string())?;
    save_meta(meta).map_err(|e| e.to_string())?;
    let save = cosmetics_save_path(meta).map_err(|e| e.to_string())?;
    let name = backup::create(&save).map_err(|e| e.to_string())?;
    crate::log_info!("cosmetics backup created: {name}");
    Ok(BackupResult::Created(name))
}

/// Replaces the cosmetics save file with the backup `name` and reloads the collection from it.
///
/// The current state is saved and backed up first. The reload matters: otherwise the next save would overwrite the restored file with the collection still held in memory.
fn restore_cosmetics(name: &str) -> Result<BackupResult, String> {
    let meta = meta_manager().map_err(|e| e.to_string())?;
    save_meta(meta).map_err(|e| e.to_string())?;
    let save = cosmetics_save_path(meta).map_err(|e| e.to_string())?;
    let previous = backup::restore(&save, name).map_err(|e| e.to_string())?;
    // SAFETY: main thread; `Load` is `void (MetaManager)`.
    unsafe {
        call_thunk!(
            MetaManager::load(),
            "MetaManager.Load",
            fn(MetaManager) -> (),
            (meta)
        )
    }
    .map_err(|e| e.to_string())?;
    crate::log_info!("cosmetics backup restored: {name}");

    // The collection is already restored; failing to redraw the HUD or the player is only logged.
    if let Err(error) = refresh_token_row() {
        crate::log_warn!("after restoring cosmetics: {error}");
    }
    // SAFETY: main thread; `CosmeticPlayerUpdateLocal` is `bool (MetaManager, bool, bool)`. Both flags set re-dress the local player and sync the look to other players, as equipping does.
    let updated = unsafe {
        call_thunk!(
            MetaManager::cosmetic_player_update_local(),
            "MetaManager.CosmeticPlayerUpdateLocal",
            fn(MetaManager, MonoBool, MonoBool) -> MonoBool,
            (meta, 1, 1)
        )
    };
    if let Err(error) = updated {
        crate::log_warn!("after restoring cosmetics: {error}");
    }
    Ok(BackupResult::Restored {
        name: name.to_owned(),
        previous,
    })
}

/// Camera values changed for the current frame, restored before presenting.
#[derive(Clone, Copy)]
struct CameraRestore {
    camera: usize,
    far_clip: Option<f32>,
    fov: f32,
    third_person: bool,
}

static CAMERA_RESTORE: Mutex<Option<CameraRestore>> = Mutex::new(None);

/// Applies vision settings to the main camera for the current frame.
fn apply_camera(cheat: &CheatSettings) -> CallResult<()> {
    let Some(avatar) = local_avatar().filter(|_| in_game()) else {
        return Ok(());
    };
    let Some(camera) = SemiFunc::camera()?.non_null() else {
        return Ok(());
    };

    let mut restore = CameraRestore {
        camera: camera.0 as usize,
        far_clip: None,
        fov: camera.fov()?,
        third_person: false,
    };
    if cheat.vision.improve {
        let far = camera.far_clip()?;
        restore.far_clip = Some(far);
        if far < 32.0 {
            camera.set_far_clip(32.0)?;
        }
    }
    // The setting is clamped to 60..=140, so the conversion is exact.
    let fov = cheat.vision.fov as f32;
    if restore.fov < fov {
        camera.set_fov(fov)?;
    }
    // SAFETY: the static field address was resolved at startup.
    let spectating = !unsafe { read_static(SpectateCamera::instance()) }
        .0
        .is_null();
    // The freecam places the camera itself, so the third person offset would move it away from where it flies.
    if cheat.vision.third_person && !spectating && !freecam_active() {
        set_third_person(avatar, camera)?;
        restore.third_person = true;
    }
    *lock(&CAMERA_RESTORE) = Some(restore);
    Ok(())
}

/// Moves the camera behind the player, pulling it closer when a wall is in the way.
fn set_third_person(avatar: PlayerAvatar, camera: Camera) -> CallResult<()> {
    static PLAYER_TAG: OnceLock<usize> = OnceLock::new();
    static VISION_MASK: OnceLock<i32> = OnceLock::new();

    // SAFETY: `avatar` is live; nested fields hold null or live objects.
    let (pivot, map_open) = unsafe {
        let map = read(avatar.map_tool_controller());
        (
            read(avatar.spectate_point()),
            map.non_null().is_some_and(|m| flag(read(m.active()))),
        )
    };

    let mut distance: f32 = 3.0;
    if map_open {
        distance = 1.0;
    } else {
        let mask = match VISION_MASK.get() {
            Some(&mask) => mask,
            None => *VISION_MASK.get_or_init(|| SemiFunc::vision_obstruct_mask().unwrap_or(-1)),
        };
        let tag = *PLAYER_TAG.get_or_init(|| {
            let tag = mono::new_string("Player");
            // SAFETY: main thread; the string is kept alive for the process lifetime.
            unsafe { mono::pin(tag) };
            tag as usize
        }) as ObjPtr;

        let hits = Physics::sphere_cast(pivot.position()?, 0.1, -pivot.forward()?, 3.0, mask)?;
        // SAFETY: the array holds RaycastHit structs and is only read before the next managed call.
        for hit in unsafe { array::<RaycastHit>(hits) } {
            let transform = RaycastHitClass::transform_of(hit)?;
            let ignored = !Component::component_of(transform.0, PlayerHealthGrab::type_object())?
                .is_null()
                || Component::game_object_of(transform.0)?.has_tag(tag)?
                || !Component::component_of(transform.0, PlayerTumble::type_object())?.is_null()
                || !Component::component_of(transform.0, EnemyRigidbody::type_object())?.is_null();
            if !ignored {
                distance = distance.min(hit.distance.clamp(1.0, 3.0));
            }
        }
    }
    Component::transform_of(camera.0)?.set_local(Vector3::new(0.0, 0.0, -distance))
}

/// Restores camera values before the frame is presented, so game logic never sees them.
pub(crate) fn on_present_after_draw() {
    let Some(restore) = lock(&CAMERA_RESTORE).take() else {
        return;
    };
    let camera = Camera(restore.camera as ObjPtr);
    let result = (|| {
        // The camera may have been replaced during the frame; only the same live camera is touched.
        if SemiFunc::camera()?.0 != camera.0 {
            return Ok(());
        }
        if let Some(far) = restore.far_clip {
            camera.set_far_clip(far)?;
        }
        camera.set_fov(restore.fov)?;
        if restore.third_person {
            Component::transform_of(camera.0)?.set_local(Vector3::ZERO)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        report("camera restore", error);
    }
}

/// Projects world positions into game screen coordinates with the origin at the top left.
struct Projector {
    camera: Camera,
    camera_pos: Vector3,
    screen: [f32; 2],
    scale: [f32; 2],
}

impl Projector {
    fn new(camera: Camera) -> CallResult<Self> {
        let (width, height) = Screen::size()?;
        let (pixel_width, pixel_height) = (camera.pixel_width()?, camera.pixel_height()?);
        // Screen sizes are small positive integers, so the conversions are exact.
        let screen = [width as f32, height as f32];
        let scale = [
            screen[0] / (pixel_width.max(1) as f32),
            screen[1] / (pixel_height.max(1) as f32),
        ];
        Ok(Self {
            camera,
            camera_pos: Component::transform_of(camera.0)?.position()?,
            screen,
            scale,
        })
    }

    fn to_screen(&self, world: Vector3) -> CallResult<(f32, f32, f32)> {
        let p = self.camera.world_to_screen(world)?;
        Ok((
            p.x * self.scale[0],
            self.screen[1] - p.y * self.scale[1],
            p.z,
        ))
    }

    /// Projects a point that must be in front of the camera and on screen.
    fn point(&self, world: Vector3) -> CallResult<Option<[f32; 2]>> {
        let (x, y, z) = self.to_screen(world)?;
        let visible =
            z > 0.0 && (0.0..=self.screen[0]).contains(&x) && (0.0..=self.screen[1]).contains(&y);
        Ok(visible.then_some([x, y]))
    }

    /// Projects a box and returns its screen rectangle if it overlaps the screen.
    fn rect(&self, bounds: &Bounds) -> CallResult<Option<ScreenRect>> {
        let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN; 2]);
        let mut any = false;
        for corner in bounds.corners() {
            let (x, y, z) = self.to_screen(corner)?;
            if z <= 0.0 {
                continue;
            }
            any = true;
            min = [min[0].min(x), min[1].min(y)];
            max = [max[0].max(x), max[1].max(y)];
        }
        if !any {
            return Ok(None);
        }
        // Very flat boxes get a minimum height so the label and health bar stay readable.
        if max[1] - min[1] < 15.0 {
            max[1] = min[1] + 15.0;
        }
        let overlaps =
            min[0] < self.screen[0] && max[0] > 0.0 && min[1] < self.screen[1] && max[1] > 0.0;
        Ok(overlaps.then_some(ScreenRect { min, max }))
    }
}

fn collect_esp(cheat: &CheatSettings) -> CallResult<EspFrame> {
    if !esp_enabled(cheat) || !should_draw_esp() {
        return Ok(EspFrame::default());
    }
    // SAFETY: the static field address was resolved at startup; the camera is read from a non-null director.
    let camera = unsafe { read_static(GameDirector::instance()) }
        .non_null()
        .map(|director| unsafe { read(director.main_camera()) });
    let Some(camera) = camera.and_then(Camera::non_null) else {
        return Ok(EspFrame::default());
    };
    let projector = Projector::new(camera)?;

    let mut markers: Vec<(f32, EspMarker)> = Vec::new();
    if cheat.enemies.esp_mode.markers() {
        collect_enemies(&projector, cheat.enemies.esp_mode.into(), &mut markers)?;
    }
    if cheat.valuables.esp_mode.markers() {
        collect_valuables(
            &projector,
            cheat.valuables.esp_mode.into(),
            cheat.valuables.esp_distance,
            &mut markers,
        )?;
    }
    // The shop has an extraction point and a truck of its own, which are of no use there.
    let shop = SemiFunc::is_shop()?;
    if cheat.extraction.esp && !shop {
        collect_extraction_points(&projector, cheat.extraction.freeze, &mut markers)?;
    }
    if cheat.truck.esp && !shop {
        collect_truck(&projector, &mut markers)?;
    }
    if cheat.extraction.show_pack_zone && !shop {
        collect_pack_zone(&projector, &mut markers)?;
    }
    if cheat.players.esp_mode.markers() {
        collect_players(&projector, cheat.players.esp_mode.into(), &mut markers)?;
    }
    if cheat.cosmetics.esp_mode.markers() {
        collect_cosmetic_boxes(&projector, cheat.cosmetics.esp_mode.into(), &mut markers)?;
    }
    if cheat.items.esp_mode.markers() {
        collect_items(
            &projector,
            cheat.items.esp_mode.into(),
            cheat.items.esp_distance,
            &mut markers,
        )?;
    }

    let fov_circle = if cheat.aimbot.enabled && cheat.aimbot.show_fov {
        // The setting is clamped to 2..=180, so the conversion is exact.
        super::aimbot::fov_radius(cheat.aimbot.fov as f32, camera.fov()?, projector.screen[1])
    } else {
        None
    };

    markers.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(EspFrame {
        screen: projector.screen,
        markers: markers.into_iter().map(|(_, marker)| marker).collect(),
        fov_circle,
        radar: super::radar::frame(cheat).unwrap_or_else(|error| {
            report("radar", error);
            None
        }),
    })
}

fn collect_enemies(
    projector: &Projector,
    parts: MarkerParts,
    out: &mut Vec<(f32, EspMarker)>,
) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(EnemyDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `director` is live; the list holds EnemyParent objects.
    for parent in unsafe { list::<EnemyParent>(read(director.enemies_spawned())) } {
        let Some(parent) = parent.non_null() else {
            continue;
        };
        // SAFETY: `parent` is live.
        let (spawned, enemy) = unsafe { (flag(read(parent.spawned())), read(parent.enemy())) };
        let Some(enemy) = enemy.non_null().filter(|_| spawned) else {
            continue;
        };
        keep_marker(
            "ESP enemy",
            enemy_marker(projector, parent, enemy, parts),
            out,
        );
    }
    Ok(())
}

/// Adds a marker, or reports the failure of a single object without dropping the rest of the frame.
fn keep_marker(
    context: &str,
    marker: CallResult<Option<(f32, EspMarker)>>,
    out: &mut Vec<(f32, EspMarker)>,
) {
    match marker {
        Ok(Some(marker)) => out.push(marker),
        Ok(None) => {}
        Err(error) => report(context, error),
    }
}

fn enemy_marker(
    projector: &Projector,
    parent: EnemyParent,
    enemy: Enemy,
    parts: MarkerParts,
) -> CallResult<Option<(f32, EspMarker)>> {
    let distance = projector
        .camera_pos
        .distance(Component::transform_of(enemy.0)?.position()?);
    if distance < 2.0 {
        return Ok(None);
    }
    // SAFETY: `parent` is live.
    let name = unsafe { string_field(parent.enemy_name()) }.unwrap_or_default();
    // The Spewer attached to a player's face would cover the whole screen.
    if name == "Spewer" {
        let mouth = EnemySlowMouth(Component::component_of(
            enemy.0,
            EnemySlowMouth::type_object(),
        )?);
        // SAFETY: checked for null before reading.
        if mouth
            .non_null()
            .is_some_and(|m| unsafe { read(m.attached_timer()) } > 0.0)
        {
            return Ok(None);
        }
    }

    // SAFETY: `enemy` is live; nested fields hold null or live objects.
    let rigidbody = unsafe { read(enemy.rigidbody()) };
    let bounds = match rigidbody.non_null() {
        Some(rigidbody) => {
            // SAFETY: `rigidbody` is live.
            let grab = unsafe { read(rigidbody.phys_grab_object()) };
            let grab = super::classes::PhysGrabObject(require(grab.0, "PhysGrabObject")?);
            // SAFETY: `grab` is live.
            unsafe { Bounds::from_size(read(grab.center_point()), read(grab.bounding_box())) }
        }
        None => {
            let model = Component::transform_of(enemy.0)?.child(1)?.child(0)?;
            Collider::bounds_of(Component::component_of(model.0, Collider::type_object())?)?
        }
    };
    let Some(rect) = projector.rect(&bounds)? else {
        return Ok(None);
    };
    // SAFETY: `enemy` is live.
    let health = unsafe { read(enemy.health()) };
    let (current, max) = health
        .non_null()
        .map_or((0, 0), super::enemy_health::current);
    Ok(Some((
        distance,
        EspMarker::Enemy {
            rect,
            parts,
            name,
            health: current,
            max_health: max,
        },
    )))
}

fn collect_valuables(
    projector: &Projector,
    parts: MarkerParts,
    max_distance: i32,
    out: &mut Vec<(f32, EspMarker)>,
) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(ValuableDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // The setting is clamped to 5..=500, so the conversion is exact.
    let max_distance = max_distance as f32;
    // SAFETY: `director` is live; the list holds ValuableObject components.
    for valuable in unsafe { list::<ValuableObject>(read(director.valuable_list())) } {
        let Some(valuable) = valuable.non_null() else {
            continue;
        };
        keep_marker(
            "ESP valuable",
            valuable_marker(projector, valuable, parts, max_distance),
            out,
        );
    }
    Ok(())
}

fn valuable_marker(
    projector: &Projector,
    valuable: ValuableObject,
    parts: MarkerParts,
    max_distance: f32,
) -> CallResult<Option<(f32, EspMarker)>> {
    let Some(distance) = valuable_distance(projector.camera_pos, valuable, max_distance)? else {
        return Ok(None);
    };
    // SAFETY: `valuable` is live; the grab object field holds null or a live object.
    let Some(grab) = (unsafe { read(valuable.phys_grab_object()) }).non_null() else {
        return Ok(None);
    };
    // SAFETY: `grab` is live.
    let (mid, center, size) = unsafe {
        (
            read(grab.mid_point()),
            read(grab.center_point()),
            read(grab.bounding_box()),
        )
    };
    let rect = if parts.boxed || parts.bar {
        projector.rect(&Bounds::from_size(center, size))?
    } else {
        None
    };
    let pos = projector.point(mid)?;
    // A box or bar is shown while it overlaps the screen; a label alone needs its anchor on screen.
    let Some(pos) = pos
        .or_else(|| rect.map(|r| [(r.min[0] + r.max[0]) / 2.0, r.min[1]]))
        .filter(|_| rect.is_some() || parts.text && pos.is_some())
    else {
        return Ok(None);
    };
    let raw_name = Object::name_of(valuable.0)?.unwrap_or_default();
    let name = raw_name.strip_suffix("(Clone)").unwrap_or(&raw_name);
    let name = name
        .strip_prefix("Valuable ")
        .unwrap_or(name)
        .trim()
        .to_owned();
    // SAFETY: `valuable` is live.
    let (value, original_value) = unsafe {
        (
            read(valuable.dollar_value_current()),
            read(valuable.dollar_value_original()),
        )
    };
    Ok(Some((
        distance,
        EspMarker::Valuable {
            pos,
            rect,
            parts,
            name,
            value,
            original_value,
        },
    )))
}

/// Returns the distance to a valuable if it is enabled and within the ESP distance of the camera (and not right next to it).
fn valuable_distance(
    camera_pos: Vector3,
    valuable: ValuableObject,
    max_distance: f32,
) -> CallResult<Option<f32>> {
    if !Behaviour::is_enabled(valuable.0)? {
        return Ok(None);
    }
    let distance = camera_pos.distance(Component::transform_of(valuable.0)?.position()?);
    Ok((2.0..=max_distance).contains(&distance).then_some(distance))
}

/// Collects extraction point markers; `freeze` marks the active point as frozen while "freeze extraction" is on.
fn collect_extraction_points(
    projector: &Projector,
    freeze: bool,
    out: &mut Vec<(f32, EspMarker)>,
) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(RoundDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `director` is live.
    let current = unsafe { read(director.extraction_point_current()) };
    // SAFETY: `director` is live; the list holds GameObjects.
    for object in unsafe { list::<GameObject>(read(director.extraction_point_list())) } {
        if object.0.is_null() {
            continue;
        }
        let marker = (|| {
            let Some(point) =
                ExtractionPoint(object.component(ExtractionPoint::type_object())?).non_null()
            else {
                return Ok(None);
            };
            let world = object.transform()?.position()?;
            let distance = projector.camera_pos.distance(world);
            if distance < 1.0 {
                return Ok(None);
            }
            let Some(pos) = projector.point(world)? else {
                return Ok(None);
            };
            let active = point == current;
            Ok(Some((
                distance,
                EspMarker::Extraction {
                    pos,
                    active,
                    frozen: active && freeze,
                    // SAFETY: `point` is a live component.
                    completed: unsafe { read(point.current_state()) }
                        == ExtractionState::complete(),
                },
            )))
        })();
        keep_marker("ESP extraction point", marker, out);
    }
    Ok(())
}

/// Collects the outline of the packing zone of the active extraction point; drawn first, under every other marker.
fn collect_pack_zone(projector: &Projector, out: &mut Vec<(f32, EspMarker)>) -> CallResult<()> {
    let Some(frame) = pack::extraction_zone()? else {
        return Ok(());
    };
    let mut corners = [None; 4];
    for (slot, corner) in corners.iter_mut().zip(frame.corners()) {
        *slot = projector.point(corner)?;
    }
    out.push((f32::INFINITY, EspMarker::PackZone { corners }));
    Ok(())
}

fn collect_truck(projector: &Projector, out: &mut Vec<(f32, EspMarker)>) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(truck) = (unsafe { read_static(TruckSafetySpawnPoint::instance()) }).non_null() else {
        return Ok(());
    };
    let world = Component::transform_of(truck.0)?.position()?;
    let distance = projector.camera_pos.distance(world);
    if distance >= 1.0 {
        if let Some(pos) = projector.point(world)? {
            out.push((distance, EspMarker::Truck { pos }));
        }
    }
    Ok(())
}

fn collect_cosmetic_boxes(
    projector: &Projector,
    parts: MarkerParts,
    out: &mut Vec<(f32, EspMarker)>,
) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(RoundDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `director` is live; the list holds CosmeticWorldObject components.
    for item in unsafe { list::<CosmeticWorldObject>(read(director.cosmetic_world_objects())) } {
        let Some(item) = item.non_null() else {
            continue;
        };
        keep_marker(
            "ESP cosmetic box",
            cosmetic_box_marker(projector, item, parts),
            out,
        );
    }
    Ok(())
}

/// Builds the marker of one cosmetic box: a label at its position, and a screen box from its grab bounds when a box or bar is shown.
fn cosmetic_box_marker(
    projector: &Projector,
    item: CosmeticWorldObject,
    parts: MarkerParts,
) -> CallResult<Option<(f32, EspMarker)>> {
    let world = Component::transform_of(item.0)?.position()?;
    let distance = projector.camera_pos.distance(world);
    if distance < 1.0 {
        return Ok(None);
    }
    // SAFETY: `item` is live; the grab object and health fields hold null or live objects.
    let (rarity, grab, health) = unsafe {
        (
            read(item.rarity()),
            read(item.phys_grab_object()).non_null(),
            read(item.not_valuable_object()).non_null(),
        )
    };
    let rect = match grab.filter(|_| parts.boxed || parts.bar) {
        // SAFETY: `grab` is live.
        Some(grab) => projector.rect(&unsafe {
            Bounds::from_size(read(grab.center_point()), read(grab.bounding_box()))
        })?,
        None => None,
    };
    let pos = projector.point(world)?;
    // As for valuables: a box or bar is shown while it overlaps the screen, a label alone needs its anchor on screen.
    let Some(pos) = pos
        .or_else(|| rect.map(|r| [(r.min[0] + r.max[0]) / 2.0, r.min[1]]))
        .filter(|_| rect.is_some() || parts.text && pos.is_some())
    else {
        return Ok(None);
    };
    // SAFETY: `health` is live.
    let health =
        health.map(|health| unsafe { (read(health.health_current()), read(health.health_max())) });
    Ok(Some((
        distance,
        EspMarker::CosmeticBox {
            pos,
            rect,
            parts,
            rarity,
            distance,
            health,
        },
    )))
}

/// An item lying in the level: its attributes and its physics object.
#[derive(Clone, Copy)]
pub(crate) struct LevelItem {
    pub(crate) attributes: ItemAttributes,
    pub(crate) grab: PhysGrabObject,
}

/// Items of the run that are in the level: shop stock and items that are not active (stored in an inventory slot, for example) are left out.
pub(crate) fn level_items() -> CallResult<Vec<LevelItem>> {
    // SAFETY: the static field address was resolved at startup.
    let Some(manager) = (unsafe { read_static(ItemManager::instance()) }).non_null() else {
        return Ok(Vec::new());
    };
    let mut items = Vec::new();
    // SAFETY: `manager` is live; the list holds ItemAttributes components, copied before any managed call.
    for attributes in unsafe { list::<ItemAttributes>(read(manager.spawned_items())) } {
        let Some(attributes) = attributes.non_null() else {
            continue;
        };
        // SAFETY: `attributes` is live; the grab object field holds null or a live object.
        let (shop, grab) = unsafe {
            (
                flag(read(attributes.shop_item())),
                read(attributes.phys_grab_object()),
            )
        };
        let Some(grab) = grab.non_null().filter(|_| !shop) else {
            continue;
        };
        // A destroyed item can stay in the list for a while and throws here; it is skipped so one stale entry does not drop every item.
        let active =
            Component::game_object_of(attributes.0).and_then(|object| object.active_in_hierarchy());
        if !matches!(active, Ok(true)) {
            continue;
        }
        items.push(LevelItem { attributes, grab });
    }
    Ok(items)
}

/// The display name of an item, as `Item.itemName`.
pub(crate) fn item_name(attributes: ItemAttributes) -> String {
    // SAFETY: `attributes` is live; the item field holds null or a live Item whose name is null or a string.
    unsafe { read(attributes.item()) }
        .non_null()
        .and_then(|item| unsafe { string_field(item.item_name()) })
        .unwrap_or_default()
}

fn collect_items(
    projector: &Projector,
    parts: MarkerParts,
    max_distance: i32,
    out: &mut Vec<(f32, EspMarker)>,
) -> CallResult<()> {
    // The setting is clamped to 5..=500, so the conversion is exact.
    let max_distance = max_distance as f32;
    for item in level_items()? {
        keep_marker(
            "ESP item",
            item_marker(projector, item, parts, max_distance),
            out,
        );
    }
    Ok(())
}

/// Builds the marker of one item: a label at its center, and a screen box from its grab bounds when a box is shown.
fn item_marker(
    projector: &Projector,
    item: LevelItem,
    parts: MarkerParts,
    max_distance: f32,
) -> CallResult<Option<(f32, EspMarker)>> {
    // SAFETY: `item.grab` is live.
    let (mid, center, size) = unsafe {
        (
            read(item.grab.mid_point()),
            read(item.grab.center_point()),
            read(item.grab.bounding_box()),
        )
    };
    let distance = projector.camera_pos.distance(mid);
    if !(1.0..=max_distance).contains(&distance) {
        return Ok(None);
    }
    let rect = if parts.boxed {
        projector.rect(&Bounds::from_size(center, size))?
    } else {
        None
    };
    let pos = projector.point(mid)?;
    let Some(pos) = pos
        .or_else(|| rect.map(|r| [(r.min[0] + r.max[0]) / 2.0, r.min[1]]))
        .filter(|_| rect.is_some() || parts.text && pos.is_some())
    else {
        return Ok(None);
    };
    Ok(Some((
        distance,
        EspMarker::Item {
            pos,
            rect,
            parts,
            name: item_name(item.attributes),
            distance,
        },
    )))
}

fn collect_players(
    projector: &Projector,
    parts: MarkerParts,
    out: &mut Vec<(f32, EspMarker)>,
) -> CallResult<()> {
    for player in players() {
        let Some(player) = player.non_null() else {
            continue;
        };
        // SAFETY: `player` is in the live player list.
        if flag(unsafe { read(player.is_local()) }) {
            continue;
        }
        keep_marker("ESP player", player_marker(projector, player, parts), out);
    }
    Ok(())
}

fn player_marker(
    projector: &Projector,
    player: PlayerAvatar,
    parts: MarkerParts,
) -> CallResult<Option<(f32, EspMarker)>> {
    let distance = projector
        .camera_pos
        .distance(Component::transform_of(player.0)?.position()?);
    if distance < 1.0 {
        return Ok(None);
    }
    let name = SemiFunc::player_name(player)?.unwrap_or_default();

    // SAFETY: `player` is live; nested fields hold null or live objects.
    let (dead, disabled) = unsafe {
        (
            flag(read(player.dead_set())),
            flag(read(player.is_disabled())),
        )
    };
    if dead {
        // SAFETY: `player` is live.
        let Some(head) = (unsafe { read(player.player_death_head()) }).non_null() else {
            return Ok(None);
        };
        if !Behaviour::is_enabled(head.0)? {
            return Ok(None);
        }
        // SAFETY: `head` is live; the array holds Collider components.
        let colliders = unsafe { array::<ObjPtr>(read(head.colliders())) };
        let mut bounds: Option<Bounds> = None;
        for collider in colliders.into_iter().filter(|c| !c.is_null()) {
            let b = Collider::bounds_of(collider)?;
            match bounds.as_mut() {
                Some(total) => total.encapsulate(b),
                None => bounds = Some(b),
            }
        }
        let Some(bounds) = bounds.filter(|b| b.extents != Vector3::ZERO) else {
            return Ok(None);
        };
        return Ok(projector.rect(&bounds)?.map(|rect| {
            (
                distance,
                EspMarker::Player {
                    rect,
                    parts,
                    name,
                    health: 0,
                    max_health: 0,
                    dead: true,
                },
            )
        }));
    }
    if disabled {
        return Ok(None);
    }

    // SAFETY: `player` is live.
    let visuals = unsafe { read(player.player_avatar_visuals()) };
    let visuals = super::classes::PlayerAvatarVisuals(require(visuals.0, "PlayerAvatarVisuals")?);
    // SAFETY: `visuals` is live.
    let (head, legs) = unsafe {
        (
            read(visuals.head_side_transform()),
            read(visuals.leg_twist_transform()),
        )
    };
    let mut bounds =
        Collider::bounds_of(Component::component_of(head.0, Collider::type_object())?)?;
    let head_extents = bounds.extents;
    let leg_colliders =
        Component::components_in_children_of(legs.0, Collider::type_object(), false)?;
    // SAFETY: the array holds Collider components and is read before the next managed call.
    for collider in unsafe { array::<ObjPtr>(leg_colliders) }
        .into_iter()
        .filter(|c| !c.is_null())
    {
        bounds.encapsulate(Collider::bounds_of(collider)?);
    }
    if bounds.extents == Vector3::ZERO {
        return Ok(None);
    }
    // The head collider is narrower than the body, so the box is widened around the full height.
    bounds.extents = Vector3::new(
        head_extents.x * 1.5,
        bounds.extents.y * 1.2,
        head_extents.z * 1.5,
    );
    let Some(rect) = projector.rect(&bounds)? else {
        return Ok(None);
    };
    // SAFETY: `player` is live.
    let health = unsafe { read(player.player_health()) };
    // SAFETY: checked for null before reading.
    let (current, max) = health.non_null().map_or((0, 0), |h| unsafe {
        (read(h.health()), read(h.max_health()))
    });
    Ok(Some((
        distance,
        EspMarker::Player {
            rect,
            parts,
            name,
            health: current,
            max_health: max,
            dead: false,
        },
    )))
}

/// Materials and the command buffer used for x-ray highlighting.
#[derive(Clone, Copy)]
struct Chams {
    buffer: CommandBuffer,
    enemies: Material,
    players: Material,
    heads: Material,
    valuables: Material,
    items: Material,
    /// Cosmetic boxes, one material per rarity in [`COSMETIC_RARITY_COLORS`].
    boxes: [Material; COSMETIC_RARITIES],
}

/// Object ids of the [`Chams`] resources: the buffer, then the materials in field order.
static CHAMS: OnceLock<Option<[usize; 6 + COSMETIC_RARITIES]>> = OnceLock::new();
/// Camera that the command buffer was attached to.
static CHAMS_CAMERA: AtomicUsize = AtomicUsize::new(0);

/// Built-in shader that renders a flat color and exposes depth test, culling and blending as properties.
const CHAMS_SHADER: &str = "Hidden/Internal-Colored";
/// `CompareFunction.Always`: draw through walls.
const Z_TEST_ALWAYS: i32 = 8;
/// `BlendMode.SrcAlpha`.
const BLEND_SRC_ALPHA: i32 = 5;
/// `BlendMode.OneMinusSrcAlpha`.
const BLEND_ONE_MINUS_SRC_ALPHA: i32 = 10;

fn chams() -> Option<Chams> {
    let ids = CHAMS.get_or_init(|| match create_chams() {
        Ok(chams) => {
            let [common, uncommon, rare, ultra] = chams.boxes;
            Some(
                [
                    chams.buffer.0,
                    chams.enemies.0,
                    chams.players.0,
                    chams.heads.0,
                    chams.valuables.0,
                    chams.items.0,
                    common.0,
                    uncommon.0,
                    rare.0,
                    ultra.0,
                ]
                .map(|object| object as usize),
            )
        }
        Err(error) => {
            report("x-ray setup", error);
            None
        }
    });
    ids.map(
        |[
            buffer,
            enemies,
            players,
            heads,
            valuables,
            items,
            common,
            uncommon,
            rare,
            ultra,
        ]| Chams {
            buffer: CommandBuffer(buffer as ObjPtr),
            enemies: Material(enemies as ObjPtr),
            players: Material(players as ObjPtr),
            heads: Material(heads as ObjPtr),
            valuables: Material(valuables as ObjPtr),
            items: Material(items as ObjPtr),
            boxes: [common, uncommon, rare, ultra].map(|id| Material(id as ObjPtr)),
        },
    )
}

fn create_chams() -> CallResult<Chams> {
    let shader = Shader::find_by_name(CHAMS_SHADER)?;
    let material = || -> CallResult<Material> {
        let material = Material::create(shader)?;
        material.set_int_property("_ZTest", Z_TEST_ALWAYS)?;
        material.set_int_property("_ZWrite", 0)?;
        material.set_int_property("_Cull", 0)?;
        // Alpha blending makes the alpha channel of the ESP colors work as transparency.
        material.set_int_property("_SrcBlend", BLEND_SRC_ALPHA)?;
        material.set_int_property("_DstBlend", BLEND_ONE_MINUS_SRC_ALPHA)?;
        Ok(material)
    };
    let chams = Chams {
        buffer: CommandBuffer::create()?,
        enemies: material()?,
        players: material()?,
        heads: material()?,
        valuables: material()?,
        items: material()?,
        boxes: [material()?, material()?, material()?, material()?],
    };
    // Rarity colors are fixed, so the box materials are colored once.
    for (material, color) in chams.boxes.iter().zip(COSMETIC_RARITY_COLORS) {
        material.set_main_color(Color::from(color))?;
    }
    Ok(chams)
}

/// Records x-ray highlighting for the main camera before it renders.
pub(crate) fn on_pre_render(camera: Camera) {
    let cheat = settings::cheat();
    let enemies = cheat.enemies.esp_mode.xray();
    let players = cheat.players.esp_mode.xray();
    let valuables = cheat.valuables.esp_mode.xray();
    let boxes = cheat.cosmetics.esp_mode.xray();
    let items = cheat.items.esp_mode.xray();
    let wanted = enemies || players || valuables || boxes || items;
    // Resources are created lazily, the first time highlighting is wanted.
    if !wanted && CHAMS.get().is_none() {
        return;
    }
    let result = (|| {
        // SAFETY: the static field address was resolved at startup; the camera is read from a non-null director.
        let main = unsafe { read_static(GameDirector::instance()) }
            .non_null()
            .map(|director| unsafe { read(director.main_camera()) });
        if camera.0.is_null() || main != Some(camera) || !is_in_game() {
            return Ok(());
        }
        let Some(chams) = chams() else {
            return Ok(());
        };
        // The buffer stays attached, so it is cleared every frame even when highlighting is off.
        chams.buffer.clear_all()?;
        if CHAMS_CAMERA.swap(camera.0 as usize, Ordering::Relaxed) != camera.0 as usize {
            camera.add_buffer(unity::CameraEvent::after_everything(), chams.buffer)?;
        }
        if !wanted {
            return Ok(());
        }
        // Colors follow the ESP colors from the settings, so they are refreshed every frame.
        let colors = settings::app().esp_colors;
        if valuables {
            chams
                .valuables
                .set_main_color(Color::from(colors.valuables))?;
            // The setting is clamped to 5..=500, so the conversion is exact.
            let max_distance = cheat.valuables.esp_distance as f32;
            let camera_pos = Component::transform_of(camera.0)?.position()?;
            draw_valuable_chams(&chams, camera_pos, max_distance)?;
        }
        if enemies {
            chams.enemies.set_main_color(Color::from(colors.enemies))?;
            draw_enemy_chams(&chams)?;
        }
        if players {
            chams.players.set_main_color(Color::from(colors.players))?;
            chams.heads.set_main_color(Color::from(colors.heads))?;
            draw_player_chams(&chams)?;
        }
        if boxes {
            draw_box_chams(&chams)?;
        }
        if items {
            chams.items.set_main_color(Color::from(colors.items))?;
            // The setting is clamped to 5..=500, so the conversion is exact.
            let max_distance = cheat.items.esp_distance as f32;
            let camera_pos = Component::transform_of(camera.0)?.position()?;
            draw_item_chams(&chams, camera_pos, max_distance)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        report("x-ray", error);
    }
}

/// Records every renderer of `types` under `root` with `material`; without `include_inactive`, disabled renderers are skipped.
fn draw_renderers(
    chams: &Chams,
    root: ObjPtr,
    types: &[ObjPtr],
    include_inactive: bool,
    material: Material,
) -> CallResult<()> {
    for &ty in types {
        let renderers = Component::components_in_children_of(root, ty, include_inactive)?;
        // SAFETY: the array holds renderer components and is copied before the next managed call.
        for renderer in unsafe { array::<ObjPtr>(renderers) } {
            if !renderer.is_null() && (include_inactive || Renderer::is_enabled(renderer)?) {
                chams.buffer.draw(renderer, material)?;
            }
        }
    }
    Ok(())
}

fn draw_valuable_chams(chams: &Chams, camera_pos: Vector3, max_distance: f32) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(ValuableDirector::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `director` is live; the list holds ValuableObject components.
    for valuable in unsafe { list::<ValuableObject>(read(director.valuable_list())) } {
        let Some(valuable) = valuable.non_null() else {
            continue;
        };
        let result = (|| {
            if valuable_distance(camera_pos, valuable, max_distance)?.is_none() {
                return Ok(());
            }
            // The first child holds the model; inactive parts are included, as in the original menu.
            let model = Component::transform_of(valuable.0)?.child(0)?;
            draw_renderers(
                chams,
                model.0,
                &[MeshRenderer::type_object()],
                true,
                chams.valuables,
            )
        })();
        if let Err(error) = result {
            report("x-ray valuable", error);
        }
    }
    Ok(())
}

/// Records every visible renderer of each item in the level within `max_distance` of the camera.
fn draw_item_chams(chams: &Chams, camera_pos: Vector3, max_distance: f32) -> CallResult<()> {
    let types = [
        MeshRenderer::type_object(),
        SkinnedMeshRenderer::type_object(),
    ];
    for item in level_items()? {
        // SAFETY: `item.grab` is live.
        let mid = unsafe { read(item.grab.mid_point()) };
        if camera_pos.distance(mid) > max_distance {
            continue;
        }
        if let Err(error) = draw_renderers(chams, item.grab.0, &types, false, chams.items) {
            report("x-ray item", error);
        }
    }
    Ok(())
}

/// Records every visible renderer of each cosmetic box with the material of its rarity; unknown rarities use the common one.
fn draw_box_chams(chams: &Chams) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(RoundDirector::instance()) }).non_null() else {
        return Ok(());
    };
    let types = [
        MeshRenderer::type_object(),
        SkinnedMeshRenderer::type_object(),
    ];
    // SAFETY: `director` is live; the list holds CosmeticWorldObject components.
    for item in unsafe { list::<CosmeticWorldObject>(read(director.cosmetic_world_objects())) } {
        let Some(item) = item.non_null() else {
            continue;
        };
        // SAFETY: `item` is live.
        let rarity = usize::try_from(unsafe { read(item.rarity()) }).unwrap_or(0);
        let material = chams.boxes.get(rarity).copied().unwrap_or(chams.boxes[0]);
        if let Err(error) = draw_renderers(chams, item.0, &types, false, material) {
            report("x-ray cosmetic box", error);
        }
    }
    Ok(())
}

fn draw_enemy_chams(chams: &Chams) -> CallResult<()> {
    // SAFETY: the static field address was resolved at startup.
    let Some(director) = (unsafe { read_static(EnemyDirector::instance()) }).non_null() else {
        return Ok(());
    };
    let types = [
        MeshRenderer::type_object(),
        SkinnedMeshRenderer::type_object(),
    ];
    // SAFETY: `director` is live; the list holds EnemyParent objects.
    for parent in unsafe { list::<EnemyParent>(read(director.enemies_spawned())) } {
        let Some(parent) = parent.non_null() else {
            continue;
        };
        // SAFETY: `parent` is live; the enemy field holds null or a live Enemy.
        let (spawned, enemy) = unsafe { (flag(read(parent.spawned())), read(parent.enemy())) };
        if !spawned || enemy.0.is_null() {
            continue;
        }
        // The whole enemy hierarchy hangs under its parent object; hidden parts are skipped.
        if let Err(error) = draw_renderers(chams, parent.0, &types, false, chams.enemies) {
            report("x-ray enemy", error);
        }
    }
    Ok(())
}

fn draw_player_chams(chams: &Chams) -> CallResult<()> {
    for player in players() {
        let Some(player) = player.non_null() else {
            continue;
        };
        if let Err(error) = draw_one_player_chams(chams, player) {
            report("x-ray player", error);
        }
    }
    Ok(())
}

fn draw_one_player_chams(chams: &Chams, player: PlayerAvatar) -> CallResult<()> {
    // SAFETY: `player` is in the live player list; nested fields hold null or live objects.
    let (local, dead, disabled) = unsafe {
        (
            flag(read(player.is_local())),
            flag(read(player.dead_set())),
            flag(read(player.is_disabled())),
        )
    };
    if local {
        return Ok(());
    }
    if dead {
        // SAFETY: `player` is live.
        let Some(head) = (unsafe { read(player.player_death_head()) }).non_null() else {
            return Ok(());
        };
        if Behaviour::is_enabled(head.0)? {
            // SAFETY: `head` is live; the list holds MeshRenderer components.
            for renderer in unsafe { list::<ObjPtr>(read(head.mesh_renderers())) } {
                chams.buffer.draw(renderer, chams.heads)?;
            }
        }
    } else if !disabled {
        // SAFETY: `player` is live.
        let Some(health) = (unsafe { read(player.player_health()) }).non_null() else {
            return Ok(());
        };
        // SAFETY: `health` is live; the list holds MeshRenderer components.
        for renderer in unsafe { list::<ObjPtr>(read(health.renderers())) } {
            if !renderer.is_null() && Renderer::is_enabled(renderer)? {
                chams.buffer.draw(renderer, chams.players)?;
            }
        }
    }
    Ok(())
}

/// Shows a red laser from the muzzle of a gun held by the local player.
pub(crate) fn update_gun_laser(gun: ItemGun) {
    if gun.0.is_null() {
        return;
    }
    let result = (|| {
        let enabled = settings::cheat().items.laser;
        let line = LineRenderer(Component::component_of(gun.0, LineRenderer::type_object())?);
        // SAFETY: `gun` is the live object whose Update is running.
        let held = unsafe { read(gun.phys_grab_object()) }
            .non_null()
            .is_some_and(|grab| flag(unsafe { read(grab.grabbed_local()) }));
        if !(held && enabled) {
            if !line.0.is_null() {
                Renderer::set_enabled_of(line.0, false)?;
            }
            return Ok(());
        }
        let line = match line.non_null() {
            Some(line) => line,
            None => create_laser(gun)?,
        };
        // SAFETY: `gun` is live.
        let (muzzle, range) = unsafe { (read(gun.gun_muzzle()), read(gun.gun_range())) };
        let start = muzzle.position()?;
        Renderer::set_enabled_of(line.0, true)?;
        line.set_point(0, start)?;
        line.set_point(1, start + muzzle.forward()? * range)
    })();
    if let Err(error) = result {
        report("gun laser", error);
    }
}

fn create_laser(gun: ItemGun) -> CallResult<LineRenderer> {
    let object = Component::game_object_of(gun.0)?;
    let line = LineRenderer(require(
        object.add(LineRenderer::type_object())?,
        "LineRenderer",
    )?);
    line.set_width(0.02)?;
    Renderer::set_sorting_order_of(line.0, 1)?;
    let material = Material::create(Shader::find_by_name("Sprites/Default")?)?;
    material.set_main_color(Color::from([1.0, 0.0, 0.0, 1.0]))?;
    Renderer::set_material_of(line.0, material)?;
    line.set_count(2)?;
    Ok(line)
}
