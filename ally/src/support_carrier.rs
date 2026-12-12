//! The Support Carrier role chosen on the pre-combat screen.
//!
//! A ship with this role is not deployed into the battle: its planes are sent in instead
//! (see `carrier_planes`). The role itself is session state, one bit per pre-combat ship
//! number (2..=9), like the ally on/off mask in `precombat`. A ship number only counts as a
//! carrier in a battle while the reserve ship behind that number still carries planes; the
//! per-battle mask is rebuilt from the reserve when a battle starts.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::plane_loadouts;

/// The role as the player set it (bit n = ship number n). Survives battles for the whole session.
static ROLE_MASK: AtomicU32 = AtomicU32::new(0);
/// The role bits that apply to the running battle: a role bit stays only while the reserve ship
/// behind that number still carries planes.
static BATTLE_MASK: AtomicU32 = AtomicU32::new(0);

/// The role mask as the player set it.
pub(crate) fn role_mask() -> u32 {
    ROLE_MASK.load(Ordering::Relaxed)
}

/// Puts the role of ship number `slot` on or off.
pub(crate) fn set_role(slot: usize, on: bool) {
    let bit = 1 << slot;
    if on {
        ROLE_MASK.fetch_or(bit, Ordering::Relaxed);
    } else {
        ROLE_MASK.fetch_and(!bit, Ordering::Relaxed);
    }
}

/// Whether ship number `slot` has the role in the running battle.
pub(crate) fn in_battle(slot: usize) -> bool {
    BATTLE_MASK.load(Ordering::Relaxed) & (1 << slot) != 0
}

/// Rebuilds the per-battle role mask from the reserve ships in list order (front first), where
/// entry `slot - 2` is ship number `slot`. A role bit whose ship carries no planes (the fleet
/// changed since the role was set) is left out of this battle and logged. Returns this battle's
/// carriers as (ship number, ship record).
///
/// # Safety
/// Call on the game thread at battle start, while the native reserve list is this battle's.
/// `reserve` holds creature pointers read from that list; they are only read for plane parts.
pub(crate) unsafe fn begin_battle(reserve: &[usize]) -> Vec<(usize, usize)> {
    let wanted = ROLE_MASK.load(Ordering::Relaxed);
    let mut effective = 0u32;
    let mut carriers = Vec::new();
    let mut dropped = Vec::new();
    for slot in 2..=9usize {
        if wanted & (1 << slot) == 0 {
            continue;
        }
        match reserve.get(slot - 2) {
            Some(&ship) if plane_loadouts::has_planes(ship) => {
                effective |= 1 << slot;
                carriers.push((slot, ship));
            }
            Some(&ship) => dropped.push((slot, ship)),
            None => dropped.push((slot, 0)),
        }
    }
    BATTLE_MASK.store(effective, Ordering::Relaxed);
    log::info!("SUPPORT CARRIER: role mask {wanted:#x}, in this battle {effective:#x}");
    for (slot, ship) in dropped {
        log::info!(
            "SUPPORT CARRIER: ship number {slot} (reserve ship {ship:#x}) has no planes: it fights as a normal ship in this battle"
        );
    }
    carriers
}
