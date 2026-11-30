//! Shop discount: lowers the price of the shop item the local player holds, or held last, the way the shop keeper does when it likes an item.
//!
//! The price changes through `ItemAttributes.ValueDiscount`, which works only for the host and sends the new value to everyone. The floating "discount" text and the shop keeper's mark are local effects.

use std::sync::{Mutex, PoisonError};

use super::binding::call_thunk;
use super::classes::{
    ItemAttributes, PhysGrabber, ShopKeeperItemReaction, ValueLostStyle, WorldSpaceUIParent, read,
    read_static,
};
use super::state::DiscountView;
use super::unity::{self, CallResult, Component, GameObject, Vector3};
use crate::mono::{self, MonoBool, ObjPtr, WeakHandle};
use crate::settings::ItemSettings;

/// The shop item the local player held last; weak, so it never keeps a bought or destroyed item alive.
static LAST: Mutex<Option<WeakHandle>> = Mutex::new(None);

/// The discount range of the shop keeper (`ShopKeeper.itemLikeDiscountRange`), as fractions of the price.
pub(crate) const KEEPER_RANGE: (f32, f32) = (0.5, 0.7);

/// The fraction of the price the next discount takes: the chosen percentage, or a share in [`KEEPER_RANGE`] picked by `unit` in `[0, 1)` when the random discount is on.
#[must_use]
pub(crate) fn fraction(items: ItemSettings, unit: f32) -> f32 {
    if items.discount_random {
        let (min, max) = KEEPER_RANGE;
        min + (max - min) * unit.clamp(0.0, 1.0)
    } else {
        // The setting is clamped to a small range, so the conversion is exact.
        items.discount_percent as f32 / 100.0
    }
}

/// Forgets the last held item, when the shop is left.
pub(crate) fn reset() {
    *LAST.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Whether `item` is a shop item with a price left to lower.
fn discountable(item: ItemAttributes) -> bool {
    // SAFETY: `item` is live.
    unsafe { read::<MonoBool>(item.shop_item()) != 0 && read(item.value()) > 0 }
}

/// The shop item in the local player's hands.
fn held_item() -> CallResult<Option<ItemAttributes>> {
    // SAFETY: the static field address was resolved at startup.
    let Some(grabber) = (unsafe { read_static(PhysGrabber::instance()) }).non_null() else {
        return Ok(None);
    };
    // SAFETY: `grabber` is live; the object field holds null or a live object.
    let (grabbed, object) = unsafe {
        (
            read::<MonoBool>(grabber.grabbed()) != 0,
            read(grabber.grabbed_phys_grab_object()),
        )
    };
    let Some(object) = object.non_null().filter(|_| grabbed) else {
        return Ok(None);
    };
    let item = ItemAttributes(Component::component_of(
        object.0,
        ItemAttributes::type_object(),
    )?);
    Ok(item.non_null().filter(|&item| discountable(item)))
}

/// Remembers the shop item in the local player's hands; called every frame in the shop.
///
/// # Errors
///
/// Fails if reading the held item throws.
pub(crate) fn tick() -> CallResult<()> {
    let Some(item) = held_item()? else {
        return Ok(());
    };
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: main thread.
    if last.as_ref().map(|handle| unsafe { handle.target() }) != Some(item.0) {
        // SAFETY: main thread; `item` is live.
        *last = unsafe { WeakHandle::new(item.0) };
    }
    Ok(())
}

/// The item a discount applies to and whether it is in the local player's hands: the held shop item, or else the one held last while it is still in the shop.
fn target() -> CallResult<Option<(ItemAttributes, bool)>> {
    if let Some(item) = held_item()? {
        return Ok(Some((item, true)));
    }
    let last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: main thread.
    let object: ObjPtr = last
        .as_ref()
        .map_or(std::ptr::null_mut(), |handle| unsafe { handle.target() });
    if object.is_null() {
        return Ok(None);
    }
    // A destroyed item throws here and an item put away is inactive; neither can be discounted.
    let alive = Component::game_object_of(object).and_then(GameObject::active_in_hierarchy);
    let item = ItemAttributes(object);
    Ok((matches!(alive, Ok(true)) && discountable(item)).then_some((item, false)))
}

/// What the menu shows about the item a discount would apply to.
pub(crate) fn view() -> Option<DiscountView> {
    let (item, held) = target().ok().flatten()?;
    Some(DiscountView {
        name: super::world::item_name(item),
        // SAFETY: `item` is live.
        value: unsafe { read(item.value()) },
        held,
    })
}

/// Lowers the price of the [`target`] item by `fraction` of it, at least by one unit, and shows the shop keeper's discount effect; host only.
///
/// # Errors
///
/// Fails if a game method throws.
pub(crate) fn apply(fraction: f32) -> CallResult<()> {
    let Some((item, _)) = target()? else {
        return Ok(());
    };
    // SAFETY: main thread; `ValueDiscount` is `int (ItemAttributes, float, int)`. A minimum of 0 keeps the chosen fraction, rounded up.
    let lost = unsafe {
        call_thunk!(
            ItemAttributes::value_discount(),
            "ItemAttributes.ValueDiscount",
            fn(ItemAttributes, f32, i32) -> i32,
            (item, fraction.clamp(0.0, 1.0), 0)
        )
    }?;
    if lost <= 0 {
        return Ok(());
    }
    crate::log_info!("discount: {} -{lost}K", super::world::item_name(item));

    let object = Component::game_object_of(item.0)?;
    // SAFETY: main thread; `GetOrAdd` is `ShopKeeperItemReaction (GameObject)`.
    let reaction = unsafe {
        call_thunk!(
            ShopKeeperItemReaction::get_or_add(),
            "ShopKeeperItemReaction.GetOrAdd",
            fn(GameObject) -> ShopKeeperItemReaction,
            (object)
        )
    }?;
    if let Some(reaction) = reaction.non_null() {
        // SAFETY: main thread; `DiscountSet` is `void (ShopKeeperItemReaction)`.
        unsafe {
            call_thunk!(
                ShopKeeperItemReaction::discount_set(),
                "ShopKeeperItemReaction.DiscountSet",
                fn(ShopKeeperItemReaction) -> (),
                (reaction)
            )
        }?;
    }

    // SAFETY: the static field address was resolved at startup.
    let Some(ui) = (unsafe { read_static(WorldSpaceUIParent::instance()) }).non_null() else {
        return Ok(());
    };
    // SAFETY: `item` is live; the grab object field holds null or a live object.
    let position: Vector3 = match unsafe { read(item.phys_grab_object()) }.non_null() {
        // SAFETY: `grab` is live.
        Some(grab) => unsafe { read(grab.center_point()) },
        None => Component::transform_of(item.0)?.position()?,
    };
    let position = unity::boxed_vector3(position);
    // SAFETY: main thread; this `ValueLostCreate` overload is `void (WorldSpaceUIParent, Vector3, int, WorldSpaceUIValueLost.Style)`.
    unsafe {
        call_thunk!(
            WorldSpaceUIParent::value_lost_create(),
            "WorldSpaceUIParent.ValueLostCreate",
            fn(WorldSpaceUIParent, *const mono::Boxed<Vector3>, i32, i32) -> (),
            (ui, position.as_ptr(), lost, ValueLostStyle::discount())
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fraction_follows_the_settings() {
        let mut items = ItemSettings::DEFAULT;
        items.discount_percent = 30;
        assert!((fraction(items, 0.9) - 0.3).abs() < 1e-6);

        items.discount_random = true;
        assert!((fraction(items, 0.0) - KEEPER_RANGE.0).abs() < 1e-6);
        assert!((fraction(items, 1.0) - KEEPER_RANGE.1).abs() < 1e-6);
        assert!((fraction(items, 0.5) - 0.6).abs() < 1e-6);
    }
}
