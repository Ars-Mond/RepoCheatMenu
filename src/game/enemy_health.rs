//! Enemy health as the local player can know it.
//!
//! Only the host changes `EnemyHealth.healthCurrent`. Clients get every hit as `EnemyHealth.HurtRPC` with its damage, but the game there only flashes the enemy and keeps the full value until the enemy spawns again.
//! On clients the damage of those messages is summed per enemy, so ESP and the aimbot see the health drop as the host does.

use std::sync::{Mutex, MutexGuard, PoisonError};

use super::classes::{EnemyHealth, read};
use super::state::ObjectId;
use crate::mono::MonoBool;

/// Damage reported to this client per enemy health component since the enemy last spawned.
static DAMAGE: Mutex<Vec<(ObjectId, i32)>> = Mutex::new(Vec::new());

fn damage_list() -> MutexGuard<'static, Vec<(ObjectId, i32)>> {
    DAMAGE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the enemy is dying or dead: the host reports the killing hit as a death, not as damage.
fn is_dead(health: EnemyHealth) -> bool {
    // SAFETY: `health` is live.
    unsafe { read::<MonoBool>(health.dead()) != 0 || read::<MonoBool>(health.dead_impulse()) != 0 }
}

/// Damage the host subtracts for a hit of `damage` against `resistance`, as `EnemyHealth.Hurt` computes it.
fn effective_damage(damage: i32, resistance: f32) -> i32 {
    // C# truncates the product toward zero, as `as` does.
    (damage as f32 * (1.0 - resistance.min(1.0))) as i32
}

/// Health left of `current` after `damage`; an enemy that is still alive keeps at least 1.
fn health_left(current: i32, damage: i32) -> i32 {
    if current <= 0 {
        current
    } else {
        current.saturating_sub(damage).max(1)
    }
}

/// Records a hit the host reported; called right after `EnemyHealth.HurtRPC` runs.
pub(crate) fn on_hurt(health: EnemyHealth, damage: i32) {
    if !super::world::is_client() || health.0.is_null() || is_dead(health) {
        return;
    }
    // SAFETY: `health` is live.
    let amount = effective_damage(damage, unsafe { read(health.damage_resistance()) });
    if amount <= 0 {
        return;
    }
    let id = health.0 as ObjectId;
    let mut list = damage_list();
    match list.iter_mut().find(|(key, _)| *key == id) {
        Some((_, total)) => *total = total.saturating_add(amount),
        None => list.push((id, amount)),
    }
}

/// Forgets the damage of an enemy that spawns again with full health; called right after `EnemyHealth.OnSpawn` runs.
pub(crate) fn on_spawn(health: EnemyHealth) {
    let id = health.0 as ObjectId;
    damage_list().retain(|(key, _)| *key != id);
}

/// Forgets every enemy; called while no level is played, when the enemies are gone.
pub(crate) fn reset() {
    damage_list().clear();
}

/// `(current, max)` health of an enemy: the host's values, or on clients the health minus the damage reported since the enemy spawned. Dying and dead enemies have 0.
pub(crate) fn current(health: EnemyHealth) -> (i32, i32) {
    // SAFETY: `health` is live.
    let (current, max) = unsafe { (read(health.health_current()), read(health.health())) };
    if is_dead(health) {
        return (0, max);
    }
    if !super::world::is_client() {
        return (current, max);
    }
    let id = health.0 as ObjectId;
    let damage = damage_list()
        .iter()
        .find(|(key, _)| *key == id)
        .map_or(0, |(_, total)| *total);
    (health_left(current, damage), max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_follows_the_resistance_like_the_game() {
        assert_eq!(effective_damage(30, 0.0), 30);
        assert_eq!(effective_damage(30, 0.5), 15);
        // Full resistance blocks the hit, and more than full counts as full.
        assert_eq!(effective_damage(30, 1.0), 0);
        assert_eq!(effective_damage(30, 2.0), 0);
        // The product is truncated toward zero.
        assert_eq!(effective_damage(7, 0.5), 3);
    }

    #[test]
    fn a_living_enemy_keeps_some_health() {
        assert_eq!(health_left(100, 30), 70);
        assert_eq!(health_left(100, 100), 1);
        assert_eq!(health_left(100, i32::MAX), 1);
        assert_eq!(health_left(0, 10), 0);
    }
}
