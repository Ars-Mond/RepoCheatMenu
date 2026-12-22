//! The fourth inventory slot: a copy of the game's third HUD slot that registers with the local inventory as slot index 3 and is used with its own hotkey.
//!
//! The game sizes the inventory by its HUD: `InventoryUI` lays out the slots it finds among its children, each `InventorySpot` registers with `Inventory` under its index, and `ItemEquippable.RequestEquip` asks the host to put an item into a slot by index.
//! The host checks the index against the slots of its own inventory, so the slot works in single player and for the host, and for a guest only if the host has the slot too.
//! The game keeps the items of its own slots across levels; the item of this slot is remembered here by its instance name and asked back into the slot once it spawns in the next level.

use std::ffi::CStr;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::binding::call_thunk;
use super::classes::{
    BatteryVisualLogic, InputGlyphText, InputManager, Inventory, InventorySpot, InventoryUi,
    ItemAttributes, ItemEquippable, MenuManager, MenuState, RunManager, SemiFunc, read,
    read_static, write,
};
use super::unity::{
    CallError, CallResult, Component, GameObject, Object, PhotonView, Transform, Vector2, Vector3,
    require,
};
use super::world;
use crate::input;
use crate::mono::{self, ObjPtr, WeakHandle};

/// Index of the added slot; the game's own slots are 0, 1 and 2.
const INDEX: i32 = 3;
/// Index of the game's slot that the added one is copied from.
const SOURCE_INDEX: i32 = 2;
/// Tag of the key of the source slot in the templates of its key texts, which the game replaces with the key's name.
const SOURCE_KEY_TAG: &str = "[inventory3]";
/// How long the carried item is asked for once a level is played.
const RESTORE_TIMEOUT: Duration = Duration::from_secs(15);
/// Pause between requests for the carried item, which gives a request time to reach the host and come back.
const RESTORE_RETRY: Duration = Duration::from_millis(500);

/// The slot of the current HUD and the item it carries over to the next level; used only on the main thread.
struct State {
    /// The added slot; weak, so a slot destroyed with its level is never kept alive.
    spot: Option<WeakHandle>,
    /// The hotkey whose name the key label of the slot shows.
    labelled: Option<i32>,
    /// The HUD where adding the slot failed, so it is not tried again every frame.
    failed: Option<WeakHandle>,
    carry: Carry,
}

static STATE: Mutex<State> = Mutex::new(State {
    spot: None,
    labelled: None,
    failed: None,
    carry: Carry::NEW,
});

/// Locks [`STATE`]; the lock is never held across a call into managed code.
fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Carries the item of the slot over to the next level, as the game does for its own slots.
#[derive(Debug)]
struct Carry {
    /// `ItemAttributes.instanceName` of the item last seen in the slot; kept across levels until the item is taken out.
    name: Option<String>,
    /// Id of the item in the slot in the current level, `0` while the slot is empty.
    item: usize,
    restore: Restore,
}

/// Progress of asking the carried item back into the slot of a new level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Restore {
    /// Nothing to ask for.
    Idle,
    /// Waits until the level is played, by when the item has spawned.
    Waiting,
    /// Asks for the item until `until`, the next time at `next`.
    Asking { until: Instant, next: Instant },
}

impl Carry {
    const NEW: Self = Self {
        name: None,
        item: 0,
        restore: Restore::Idle,
    };

    /// Forgets the item, when the slot is turned off or a run ends.
    fn clear(&mut self) {
        *self = Self::NEW;
    }

    /// Starts a level with a new, empty slot. The carried item is asked for once the level is played, unless it cannot spawn there (`restorable` is false in the shop), in which case it is kept for the next level.
    fn level_started(&mut self, restorable: bool) {
        self.item = 0;
        self.restore = if restorable && self.name.is_some() {
            Restore::Waiting
        } else {
            Restore::Idle
        };
    }

    /// Whether `item` is not the item last seen in the slot, so its name has to be read.
    fn is_new(&self, item: usize) -> bool {
        item != self.item
    }

    /// Takes in what the slot holds now: the id of its item with, for an item not seen before, its name. Returns the name of the item to ask into the slot now.
    ///
    /// Nothing changes while no level is played (`playing` is false), because the slot of a level being unloaded may already look empty.
    fn observe(
        &mut self,
        slot: Option<(usize, Option<String>)>,
        playing: bool,
        now: Instant,
    ) -> Option<String> {
        if !playing {
            return None;
        }
        match slot {
            Some((item, name)) => {
                if self.is_new(item) {
                    self.item = item;
                    self.name = name;
                }
                self.restore = Restore::Idle;
                None
            }
            // The item was taken out, or dropped when the player died.
            None if self.item != 0 => {
                self.clear();
                None
            }
            None => match self.restore {
                Restore::Idle => None,
                Restore::Waiting => {
                    self.restore = Restore::Asking {
                        until: now + RESTORE_TIMEOUT,
                        next: now + RESTORE_RETRY,
                    };
                    self.name.clone()
                }
                // The item has not come back, for example because it is gone; it stays where it spawned.
                Restore::Asking { until, .. } if now >= until => {
                    self.clear();
                    None
                }
                Restore::Asking { until, next } if now >= next => {
                    self.restore = Restore::Asking {
                        until,
                        next: now + RESTORE_RETRY,
                    };
                    self.name.clone()
                }
                Restore::Asking { .. } => None,
            },
        }
    }
}

/// Adds the slot, keeps its key label and carried item up to date, or removes it; called every frame on the main thread.
///
/// The slot is added once the game's three slots of the current HUD have registered with the inventory, which they never do in menus and the arena.
/// With `enabled` off, the slot stays until it is empty, so its item is never lost; `playing` tells whether a level is played.
///
/// # Errors
///
/// Fails if a game or engine method throws.
pub(crate) fn tick(enabled: bool, hotkey: i32, playing: bool) -> CallResult<()> {
    if !enabled || in_menu_level() {
        state().carry.clear();
        if !enabled && state().spot.is_none() {
            return Ok(());
        }
    }
    let Some(ui) = live_ui() else {
        return Ok(());
    };
    // SAFETY: `ui` is live and its array holds its slots; the slice is used before any managed call.
    let spots = unsafe { mono::array_slice::<InventorySpot>(read(ui.inventory_spots())) };
    let Some(spot) = ours_among(spots) else {
        if !enabled {
            // The slot went with the HUD of an earlier level.
            forget_slot(&mut state());
        } else if let &[first, second, third] = spots {
            add_when_ready(ui, [first, second, third], hotkey)?;
        }
        return Ok(());
    };
    if state().labelled != Some(hotkey) {
        // SAFETY: the array holds the live slots of `ui`; read before any managed call.
        let source = spots
            .iter()
            .copied()
            .find(|slot| unsafe { read(slot.inventory_spot_index()) } == SOURCE_INDEX);
        if let Some(source) = source {
            set_key_label(spot, source, hotkey)?;
        }
        state().labelled = Some(hotkey);
    }
    let item = current_item(spot)?;
    if !enabled {
        if item.is_null() {
            remove(ui, spot)?;
        }
        return Ok(());
    }
    let seen = if item.is_null() {
        None
    } else {
        // Object ids are pointer values; the item stays alive while the slot refers to it.
        let id = item as usize;
        let is_new = state().carry.is_new(id);
        Some((id, if is_new { instance_name(item)? } else { None }))
    };
    let ask = state().carry.observe(seen, playing, Instant::now());
    match ask {
        Some(name) => put_back(&name),
        None => Ok(()),
    }
}

/// Puts the item in the local player's hands into the slot, or takes the item of the slot out, as the game's keys do for the other slots.
///
/// Like those keys, it does nothing while a game menu is open or movement input is off, for example while the chat is open.
///
/// # Errors
///
/// Fails if `InventorySpot.HandleInput` throws.
pub(crate) fn use_slot() -> CallResult<()> {
    let Some(spot) = current_spot() else {
        return Ok(());
    };
    if !keys_allowed() {
        return Ok(());
    }
    // SAFETY: main thread; `HandleInput` is `void (InventorySpot)`. It checks the arena, the player's input lock and its own cooldown.
    unsafe {
        call_thunk!(
            InventorySpot::handle_input(),
            "InventorySpot.HandleInput",
            fn(InventorySpot) -> (),
            (spot)
        )
    }
}

/// Whether the game takes gameplay keys now: no game menu is open and movement input is on, which the chat turns off while typing.
fn keys_allowed() -> bool {
    // SAFETY: the static field addresses were resolved at startup.
    let (menu, input) = unsafe {
        (
            read_static(MenuManager::instance()),
            read_static(InputManager::instance()),
        )
    };
    // SAFETY: fields are read from non-null, live managers.
    let menu_closed = menu
        .non_null()
        .is_none_or(|menu| unsafe { read(menu.current_menu_state()) } == MenuState::closed());
    // SAFETY: as above.
    let movement_on = input
        .non_null()
        .is_none_or(|input| unsafe { read(input.disable_movement_timer()) } <= 0.0);
    menu_closed && movement_on
}

/// Whether the main menu or the lobby menu is loaded, where a run has ended or not begun yet.
fn in_menu_level() -> bool {
    // SAFETY: the static field address was resolved at startup; the fields are read from a non-null manager.
    unsafe { read_static(RunManager::instance()) }
        .non_null()
        .is_some_and(|run| unsafe {
            let current = read(run.level_current());
            current == read(run.level_main_menu()) || current == read(run.level_lobby_menu())
        })
}

/// The HUD row of slots of the current level, unless it went with its level.
fn live_ui() -> Option<InventoryUi> {
    // SAFETY: the static field address was resolved at startup.
    let ui = unsafe { read_static(InventoryUi::instance()) };
    // SAFETY: the static holds null or a live `InventoryUI`.
    unsafe { Object::is_alive(ui.0) }.then_some(ui)
}

/// The slot added last, while it exists as a managed object.
fn our_spot() -> Option<InventorySpot> {
    let state = state();
    // SAFETY: main thread.
    let object = state
        .spot
        .as_ref()
        .map_or(std::ptr::null_mut(), |handle| unsafe { handle.target() });
    InventorySpot(object).non_null()
}

/// The slot, if it is one of `spots` and not destroyed.
fn ours_among(spots: &[InventorySpot]) -> Option<InventorySpot> {
    // SAFETY: the target of a weak handle is a live managed object.
    our_spot().filter(|spot| spots.contains(spot) && unsafe { Object::is_alive(spot.0) })
}

/// The slot, while it belongs to the HUD of the current level.
fn current_spot() -> Option<InventorySpot> {
    let ui = live_ui()?;
    // SAFETY: `ui` is live and its array holds its slots; the slice is used before any managed call.
    ours_among(unsafe { mono::array_slice::<InventorySpot>(read(ui.inventory_spots())) })
}

/// Adds the slot to `ui` once its three slots have registered with the inventory, unless adding it already failed for this HUD.
fn add_when_ready(ui: InventoryUi, spots: [InventorySpot; 3], hotkey: i32) -> CallResult<()> {
    // SAFETY: main thread.
    if state()
        .failed
        .as_ref()
        .is_some_and(|failed| unsafe { failed.target() } == ui.0)
    {
        return Ok(());
    }
    // SAFETY: the static field address was resolved at startup.
    let Some(inventory) = (unsafe { read_static(Inventory::instance()) }).non_null() else {
        return Ok(());
    };
    // The game's slots register from `LateStart`, once they have started, and only with the inventory of their own level.
    // SAFETY: `inventory` is live; its list holds null or registered slots, compared before any managed call.
    let list = unsafe { read(inventory.inventory_spots()) };
    if unsafe { mono::list_slice::<InventorySpot>(list) } != spots {
        return Ok(());
    }
    let restorable = !SemiFunc::is_shop()?;
    let [_, _, source] = spots;
    match add(ui, source, list, hotkey) {
        Ok(spot) => {
            let mut state = state();
            // SAFETY: main thread; `spot` is live.
            state.spot = unsafe { WeakHandle::new(spot.0) };
            state.labelled = Some(hotkey);
            state.carry.level_started(restorable);
            drop(state);
            crate::log_info!("inventory: fourth slot added");
            Ok(())
        }
        Err(error) => {
            // SAFETY: main thread; `ui` is live.
            state().failed = unsafe { WeakHandle::new(ui.0) };
            Err(error)
        }
    }
}

/// Copies `source`, the game's third slot, into slot [`INDEX`] of `ui`, lays the row out for four slots around the same center and registers the copy with the inventory `list`.
fn add(
    ui: InventoryUi,
    source: InventorySpot,
    list: ObjPtr,
    hotkey: i32,
) -> CallResult<InventorySpot> {
    let layout = Layout::read(ui);
    let spot = copy_slot(source, layout.center)?;
    let finished = set_key_label(spot, source, hotkey)
        .and_then(|()| layout.apply(ui))
        .and_then(|()| list_call(list, c"Add", "List<InventorySpot>.Add", spot));
    if let Err(error) = finished {
        // A half-made slot would cover the third one.
        if let Err(cleanup) = discard(spot).and_then(|()| layout.apply(ui)) {
            crate::log_warn!("inventory: removing a broken slot failed: {cleanup}");
        }
        return Err(error);
    }
    Ok(spot)
}

/// Copies `source` into a new slot [`INDEX`] next to it, shown at `center` until the row is laid out.
///
/// The copy is made under an inactive holder, where its components do not wake up, and is set up before it moves next to `source`.
/// Otherwise a scene `PhotonView` on the slot would register the scene id of the source's view a second time, and Photon destroys the object that had the id first.
fn copy_slot(source: InventorySpot, center: f32) -> CallResult<InventorySpot> {
    let parent = Component::transform_of(source.0)?.parent()?;
    let holder = GameObject::create()?;
    let copied = holder.set_active(false).and_then(|()| {
        let copy = Object::instantiate_under(source.0, holder.transform()?)?;
        let spot = InventorySpot(require(copy, "InventorySpot copy")?);
        prepare(spot, source, center)?;
        Component::transform_of(spot.0)?.reparent(parent)?;
        Ok(spot)
    });
    // The holder is empty once the copy has moved out, and takes a failed copy with it.
    if let Err(error) = Object::destroy_later(holder.0) {
        crate::log_warn!("inventory: destroying the slot holder failed: {error}");
    }
    copied
}

/// Makes the inactive copy `spot` of `source` slot [`INDEX`], shown at `center`, puts its battery bars back in the state of a slot that has not started, and keeps its `PhotonView`, if it has one, off the network.
fn prepare(spot: InventorySpot, source: InventorySpot, center: f32) -> CallResult<()> {
    // SAFETY: both slots are live.
    let (show, hide, scale) = unsafe {
        (
            read(source.show_position()),
            read(source.hide_position()),
            read(source.original_scale()),
        )
    };
    // `SemiUI.Start` of the source has made its hidden position absolute, and `Start` of the copy adds the shown position to it once more, so the copy gets the offset.
    let shown = Vector2 {
        x: center,
        y: show.y,
    };
    let offset = Vector2 {
        x: hide.x - show.x,
        y: hide.y - show.y,
    };
    // SAFETY: `spot` is live.
    unsafe {
        write(spot.inventory_spot_index(), INDEX);
        write(spot.show_position(), shown);
        write(spot.hide_position(), offset);
    }
    let transform = Component::transform_of(spot.0)?;
    // Until `Start` moves it to its hidden position, the copy stands where it is shown, as the game's slots do before they start; `Start` takes the shown position from there when it is zero.
    transform.set_local(Vector3::new(shown.x, shown.y, 0.0))?;
    // `Start` takes the size the slot springs back to from its transform, which may be in the middle of a spring of the source.
    transform.set_local_scale(scale)?;
    reset_battery_bars(spot, source)?;
    let view = PhotonView(Component::component_of(spot.0, PhotonView::type_object())?);
    if let Some(view) = view.non_null() {
        // SAFETY: `view` is live and has not woken up, so it has not taken the scene id yet.
        unsafe { write(view.scene_view_id(), 0) };
    }
    Ok(())
}

/// Puts the battery bars of the inactive copy `spot` of `source` back in the state of a slot that has not started.
///
/// `InventorySpot.Start` looks the bars up among the active children only, and the source hides them while it holds no item with a battery.
/// Without them `Start` throws, and so does every later `Update` of the slot, before it lays the slot out, which leaves the slot in the middle of the row.
/// `BatteryVisualLogic.Awake` takes the size and place the bars grow to from their transform, which the source has already shrunk to nothing, so the copy gets the values the source took when it woke up.
/// The bars that `BatteryVisualLogic.BatteryBarsSet` made in the source are copied as plain children that the copy does not know, so it would show them next to its own; they are destroyed.
fn reset_battery_bars(spot: InventorySpot, source: InventorySpot) -> CallResult<()> {
    let (Some(ours), Some(theirs)) = (battery_bars_of(spot)?, battery_bars_of(source)?) else {
        return Ok(());
    };
    // SAFETY: `theirs` is live.
    let (scale, place) = unsafe {
        (
            read(theirs.target_scale_original()),
            read(theirs.target_position_original()),
        )
    };
    let transform = Component::transform_of(ours.0)?;
    transform.set_local(place)?;
    transform.set_local_scale(Vector3::new(scale, scale, scale))?;
    Component::game_object_of(ours.0)?.set_active(true)?;
    // SAFETY: both components are live and the list holds the live bars of the source; all is read before any managed call.
    let (made, from, to) = unsafe {
        (
            mono::list_slice::<ObjPtr>(read(theirs.bars())).to_vec(),
            read(theirs.battery_bar_container()),
            read(ours.battery_bar_container()),
        )
    };
    // The copy has the children of the source in the same order.
    for index in 0..from.child_count()? {
        let bar = Component::game_object_of(from.child(index)?.0)?;
        if made.contains(&bar.0) {
            let copied = Component::game_object_of(to.child(index)?.0)?;
            // Destroying waits for the end of the frame, and the copy wakes up before that.
            copied.set_active(false)?;
            Object::destroy_later(copied.0)?;
        }
    }
    Ok(())
}

/// The battery bars of `spot`, also while they are hidden.
fn battery_bars_of(spot: InventorySpot) -> CallResult<Option<BatteryVisualLogic>> {
    let found =
        Component::components_in_children_of(spot.0, BatteryVisualLogic::type_object(), true)?;
    // SAFETY: the array holds live components, read before any managed call.
    Ok(unsafe { mono::array_slice::<BatteryVisualLogic>(found) }
        .first()
        .copied())
}

/// Takes `spot` out of the HUD at once, so the next layout does not find it, and destroys it at the end of the frame.
fn discard(spot: InventorySpot) -> CallResult<()> {
    Component::transform_of(spot.0)?.reparent(Transform(std::ptr::null_mut()))?;
    Object::destroy_later(Component::game_object_of(spot.0)?.0)
}

/// Removes the empty slot from the inventory and the HUD and lays the row out for the game's three slots again.
fn remove(ui: InventoryUi, spot: InventorySpot) -> CallResult<()> {
    let layout = Layout::read(ui);
    // SAFETY: the static field address was resolved at startup.
    if let Some(inventory) = (unsafe { read_static(Inventory::instance()) }).non_null() {
        // SAFETY: `inventory` is live; its list holds null or registered slots, searched before any managed call.
        let list = unsafe { read(inventory.inventory_spots()) };
        if unsafe { mono::list_slice::<InventorySpot>(list) }.contains(&spot) {
            list_call(list, c"Remove", "List<InventorySpot>.Remove", spot)?;
        }
    }
    discard(spot)?;
    layout.apply(ui)?;
    forget_slot(&mut state());
    crate::log_info!("inventory: fourth slot removed");
    Ok(())
}

/// Lets go of the slot, which is removed or went with its HUD.
fn forget_slot(state: &mut State) {
    state.spot = None;
    state.labelled = None;
}

/// Calls the method `name` of the managed `List<InventorySpot>` `list` with `spot`; `label` names it in errors.
fn list_call(
    list: ObjPtr,
    name: &'static CStr,
    label: &'static str,
    spot: InventorySpot,
) -> CallResult<()> {
    let method = world::collection_method(list, name, 1, label)?;
    // SAFETY: main thread; the list methods used here take one slot, passed as the object pointer.
    unsafe { method.invoke(list, &mut [spot.0.cast()]) }
        .map(|_| ())
        .map_err(|_| CallError::Exception(label))
}

/// Shows the name of `hotkey` in the texts of `spot` wherever `source`, the game's third slot it was copied from, shows the key of that slot.
///
/// The texts of the copy keep the order of the source's texts, and the source keeps its templates with [`SOURCE_KEY_TAG`], so the label can change any number of times.
fn set_key_label(spot: InventorySpot, source: InventorySpot, hotkey: i32) -> CallResult<()> {
    let name = key_label(hotkey);
    for (text, original) in glyph_texts(spot)?.into_iter().zip(glyph_texts(source)?) {
        // SAFETY: `original` is live; the field holds null or a string.
        let template = unsafe { mono::read_string(read(original.template())) };
        let Some(template) = template.filter(|template| template.contains(SOURCE_KEY_TAG)) else {
            continue;
        };
        // The game shows the rest of the template, tags of other keys included, as before.
        let template = require(
            mono::new_string(&template.replace(SOURCE_KEY_TAG, &name)),
            "key label",
        )?;
        // SAFETY: main thread; `SetTemplate` is `void (InputGlyphText, string)`.
        unsafe {
            call_thunk!(
                InputGlyphText::set_template(),
                "InputGlyphText.SetTemplate",
                fn(InputGlyphText, ObjPtr) -> (),
                (text, template)
            )
        }?;
    }
    Ok(())
}

/// The key texts of `spot`, inactive ones included, in hierarchy order.
fn glyph_texts(spot: InventorySpot) -> CallResult<Vec<InputGlyphText>> {
    let texts = Component::components_in_children_of(spot.0, InputGlyphText::type_object(), true)?;
    // SAFETY: the array holds live components, copied before any managed call.
    Ok(unsafe { mono::array_slice::<InputGlyphText>(texts) }.to_vec())
}

/// The text the slot shows for `hotkey`: its name in capitals, like the game's key names, or `-` without a key.
fn key_label(hotkey: i32) -> String {
    if hotkey == 0 {
        "-".to_owned()
    } else {
        input::hotkey_name(hotkey).to_uppercase()
    }
}

/// The `ItemEquippable` in `spot`, or null.
fn current_item(spot: InventorySpot) -> CallResult<ObjPtr> {
    // SAFETY: main thread; `get_CurrentItem` is `ItemEquippable (InventorySpot)`.
    unsafe {
        call_thunk!(
            InventorySpot::get_current_item(),
            "InventorySpot.get_CurrentItem",
            fn(InventorySpot) -> ObjPtr,
            (spot)
        )
    }
}

/// `ItemAttributes.instanceName` of the item whose `ItemEquippable` is `item`: the name under which the game remembers the item across levels.
fn instance_name(item: ObjPtr) -> CallResult<Option<String>> {
    let attributes = ItemAttributes(Component::component_of(
        item,
        ItemAttributes::type_object(),
    )?);
    // SAFETY: `attributes` is live; the field holds null or a string.
    let name = attributes
        .non_null()
        .and_then(|attributes| unsafe { mono::read_string(read(attributes.instance_name())) });
    Ok(name.filter(|name| !name.is_empty()))
}

/// Asks for the item named `name` to go into the slot, once it lies in the level.
fn put_back(name: &str) -> CallResult<()> {
    for item in world::level_items()? {
        // SAFETY: `item.attributes` is live; the field holds null or a string.
        let found = unsafe { mono::read_string(read(item.attributes.instance_name())) };
        if found.as_deref() != Some(name) {
            continue;
        }
        let equippable = ItemEquippable(Component::component_of(
            item.attributes.0,
            ItemEquippable::type_object(),
        )?);
        let Some(equippable) = equippable.non_null() else {
            return Ok(());
        };
        // In multiplayer the game names the player by the view id of its avatar; single player ignores it.
        let player = if SemiFunc::multiplayer()? {
            SemiFunc::local_view_id()?
        } else {
            -1
        };
        // SAFETY: main thread; `RequestEquip` is `void (ItemEquippable, int, int)`.
        return unsafe {
            call_thunk!(
                ItemEquippable::request_equip(),
                "ItemEquippable.RequestEquip",
                fn(ItemEquippable, i32, i32) -> (),
                (equippable, INDEX, player)
            )
        };
    }
    Ok(())
}

/// The values that `InventoryUI.LayoutSetup` derives from the slots, saved before it runs again.
///
/// `LayoutSetup` reads positions that already include the layout offsets and label sizes that may already be shrunk to fit, and it adds to the center instead of resetting it.
/// So the values of the game's own layout are written back after each call, which keeps the row where the game put it.
struct Layout {
    center: f32,
    positions: Vec<f32>,
    binding_sizes: Vec<f32>,
    no_item_sizes: Vec<f32>,
}

impl Layout {
    /// Saves the values of `ui`.
    fn read(ui: InventoryUi) -> Self {
        // SAFETY: `ui` is live and the fields hold null or float arrays, copied before any managed call.
        unsafe {
            Self {
                center: read(ui.slot_center_x()),
                positions: mono::array_slice::<f32>(read(ui.slot_positions_x())).to_vec(),
                binding_sizes: mono::array_slice::<f32>(read(ui.binding_font_sizes())).to_vec(),
                no_item_sizes: mono::array_slice::<f32>(read(ui.no_item_font_sizes())).to_vec(),
            }
        }
    }

    /// Lays out the slots that `ui` finds among its children with the saved values.
    ///
    /// A slot past the saved ones, the added slot, has its own position at the center and gets the label sizes of the last saved slot, which it was copied from.
    fn apply(&self, ui: InventoryUi) -> CallResult<()> {
        // SAFETY: main thread; `LayoutSetup` is `void (InventoryUI)`.
        unsafe {
            call_thunk!(
                InventoryUi::layout_setup(),
                "InventoryUI.LayoutSetup",
                fn(InventoryUi) -> (),
                (ui)
            )
        }?;
        // SAFETY: `ui` is live; `LayoutSetup` has just made new float arrays, which nothing else uses until the game lays the row out again.
        unsafe {
            write(ui.slot_center_x(), self.center);
            fill(
                mono::array_slice_mut(read(ui.slot_positions_x())),
                &self.positions,
                self.center,
            );
            fill(
                mono::array_slice_mut(read(ui.binding_font_sizes())),
                &self.binding_sizes,
                last(&self.binding_sizes),
            );
            fill(
                mono::array_slice_mut(read(ui.no_item_font_sizes())),
                &self.no_item_sizes,
                last(&self.no_item_sizes),
            );
        }
        Ok(())
    }
}

/// Writes `values` over `target`, and `extra` into the elements past them.
fn fill(target: &mut [f32], values: &[f32], extra: f32) {
    for (index, slot) in target.iter_mut().enumerate() {
        *slot = values.get(index).copied().unwrap_or(extra);
    }
}

/// The last of `values`, or `0` for none.
fn last(values: &[f32]) -> f32 {
    values.last().copied().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carrying(name: &str) -> Carry {
        let mut carry = Carry::NEW;
        let now = Instant::now();
        carry.observe(Some((1, Some(name.to_owned()))), true, now);
        carry
    }

    #[test]
    fn taking_the_item_out_forgets_it() {
        let mut carry = carrying("Item Grenade/1");
        assert_eq!(carry.observe(None, true, Instant::now()), None);
        assert_eq!(carry.name, None);
    }

    #[test]
    fn an_unloading_level_changes_nothing() {
        let mut carry = carrying("Item Grenade/1");
        assert_eq!(carry.observe(None, false, Instant::now()), None);
        assert_eq!(carry.name.as_deref(), Some("Item Grenade/1"));
    }

    #[test]
    fn the_item_is_asked_back_in_the_next_level() {
        let mut carry = carrying("Item Grenade/1");
        carry.level_started(true);
        assert!(carry.is_new(1), "ids of the last level mean nothing");
        let start = Instant::now();
        assert_eq!(
            carry.observe(None, false, start),
            None,
            "level still loading"
        );
        assert_eq!(
            carry.observe(None, true, start).as_deref(),
            Some("Item Grenade/1")
        );
        assert_eq!(
            carry.observe(None, true, start),
            None,
            "waits between requests"
        );
        let later = start + RESTORE_RETRY;
        assert_eq!(
            carry.observe(None, true, later).as_deref(),
            Some("Item Grenade/1")
        );

        // Once back, it is the item of the slot in this level, and taking it out forgets it.
        let back = Some((7, Some("Item Grenade/1".to_owned())));
        assert_eq!(carry.observe(back, true, later), None);
        assert_eq!(carry.restore, Restore::Idle);
        assert_eq!(carry.name.as_deref(), Some("Item Grenade/1"));
        carry.observe(None, true, later);
        assert_eq!(carry.name, None);
    }

    #[test]
    fn the_shop_keeps_the_item_for_the_next_level() {
        let mut carry = carrying("Item Grenade/1");
        carry.level_started(false);
        let now = Instant::now();
        assert_eq!(carry.observe(None, true, now), None);
        assert_eq!(carry.observe(None, true, now + RESTORE_TIMEOUT * 2), None);
        assert_eq!(carry.name.as_deref(), Some("Item Grenade/1"));
        carry.level_started(true);
        assert_eq!(carry.restore, Restore::Waiting);
    }

    #[test]
    fn an_item_that_does_not_come_back_is_given_up() {
        let mut carry = carrying("Item Grenade/1");
        carry.level_started(true);
        let start = Instant::now();
        carry.observe(None, true, start);
        assert_eq!(carry.observe(None, true, start + RESTORE_TIMEOUT), None);
        assert_eq!(carry.name, None);
        carry.level_started(true);
        assert_eq!(carry.restore, Restore::Idle);
    }

    #[test]
    fn the_same_item_is_not_renamed() {
        let mut carry = carrying("Item Grenade/1");
        assert!(!carry.is_new(1));
        carry.observe(Some((1, None)), true, Instant::now());
        assert_eq!(carry.name.as_deref(), Some("Item Grenade/1"));
    }

    #[test]
    fn the_layout_gets_the_saved_values_and_the_extra_slot_its_own() {
        let mut target = [0.0; 4];
        fill(&mut target, &[-40.0, 0.0, 40.0], 5.0);
        assert_eq!(target, [-40.0, 0.0, 40.0, 5.0]);

        let mut target = [0.0; 3];
        fill(&mut target, &[-40.0, 0.0, 40.0, 5.0], 5.0);
        assert_eq!(target, [-40.0, 0.0, 40.0]);

        assert_eq!(last(&[12.0, 14.0]), 14.0);
        assert_eq!(last(&[]), 0.0);
    }
}
