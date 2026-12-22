//! Campaign HGBB stock, stored as shells in the native profile item list.
//!
//! The ammo record itself comes from ammo_extended's configuration; CCU never
//! creates or moves ammo-table records. One `ITEM_HGBB` profile item is one
//! HGBB shell, so the native ammo shop (opened by ammo_extended's shelf panel)
//! buys and sells exactly what the shelling barrage spends.
//!
//! Only two pieces of CCU state remain:
//!
//! * the current city's first-visit stock, written into the city's native item
//!   list so the game's save keeps it and ammo_extended's shop reads it;
//! * a per-city "already stocked" marker in the profile trigger map, keyed by a
//!   hash of the city name, so a sold-out city is not restocked.

use std::{
    ffi::CStr,
    mem::{offset_of, size_of},
    sync::atomic::{AtomicI32, AtomicU32, Ordering::Relaxed},
};

use highfleet::{general::EscadraString, v1_163::profile::Profile};

use crate::{
    memory::readable_span,
    native::{plausible, read, GetProfileFn, GET_PROFILE},
    native_layout::Node,
    patchy::{PatchSession, ReturnType, Trampoline},
    time::pick,
};

/// Default inclusive `[min, max]` first-visit city stock range (`shells_in_shop`).
const DEFAULT_SHELLS_IN_SHOP: [i32; 2] = [100, 300];
const HGBB_ITEM: &CStr = c"ITEM_HGBB";
const CURRENT_LOCATION: usize = 0x1_43a1_1940;
const SHIP_GET_AMMO_COUNT: usize = 0x1_400f_0060;
const ADD_AMMO_TO_LOCATION: usize = 0x1_4011_0470;
const FIND_AMMO_INDEX: usize = 0x1_4021_abb0;
const PROFILE_GET_ITEM_COUNT: usize = 0x1_4028_c460;
const PROFILE_REMOVE_ITEM: usize = 0x1_4029_3ad0;
const PROFILE_ADD_ITEM: usize = 0x1_4029_3cf0;
const SUPPLY_ROOM: usize = 0x1_401f_99f0;
/// `supplyRoom`'s first 16 bytes (`mov rax,rsp`, three register saves and
/// `push rbp`) are replayed before the stocking callback.
const SUPPLY_ROOM_ENTRY_STOLEN: usize = 16;
/// The last direct call in `supplyRoom`, after the register and the shop panels
/// are built and before the native finish calls; `RDI` holds `SUPPLIES_ROOM_BACK`.
const SHOP_BUILD_SEAM: usize = 0x1_401f_bc2f;
const SHOW_CURSOR_TOOLTIP: usize = 0x1_401c_5b40;
const SHOP_KEY: &str = "CCU_HGBB_SHOP";
/// Per-profile marker for the one-time starting stock grant.
const START_KEY: &str = "CCU_HGBB_START";
const LOCATION_KEY_PREFIX: &str = "HB_";
const LOCATION_KEY_DIGITS: usize = 11;
const KEY_DIGITS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_-";

const FIND_TRIGGER: usize = 0x1_4005_86d0;
const CREATE_TRIGGER_VALUE: usize = 0x1_400a_1bb0;
// See hf_notes/docs/ghidra/2026-11-11/data/toimport.tsv for the native HashMap.
const MAP_HEAD: usize = 0x08;
const MAP_BUCKETS: usize = 0x18;
const MAP_MASK: usize = 0x30;
const MAP_BUCKET_COUNT: usize = 0x38;
const TRIGGER_VALUE: usize = 0x30;

const _: () = {
    assert!(LOCATION_KEY_PREFIX.len() + LOCATION_KEY_DIGITS <= 15);
    assert!(offset_of!(Node, name) == 0xc8);
    assert!(offset_of!(Profile, trigger) == 0x3f0);
    assert!(size_of::<EscadraString>() == 0x20 && SHOP_KEY.len() <= 15 && START_KEY.len() <= 15);
    assert!(
        DEFAULT_SHELLS_IN_SHOP[0] >= 0 && DEFAULT_SHELLS_IN_SHOP[0] <= DEFAULT_SHELLS_IN_SHOP[1]
    );
};

static STARTING_SHELLS: AtomicU32 = AtomicU32::new(500);
static CITY_SHELLS_MIN: AtomicI32 = AtomicI32::new(DEFAULT_SHELLS_IN_SHOP[0]);
static CITY_SHELLS_MAX: AtomicI32 = AtomicI32::new(DEFAULT_SHELLS_IN_SHOP[1]);

/// Sets how many HGBB shells a new campaign starts with.
pub(crate) fn configure_starting_shells(shells: u32) {
    STARTING_SHELLS.store(shells, Relaxed);
}

/// Sets the inclusive `[min, max]` first-visit city stock range from `shells_in_shop`.
///
/// Native item counts are `i32`, so valid values are two integers in
/// `0..=i32::MAX` with `min <= max`. Anything else logs a warning and falls back
/// to `DEFAULT_SHELLS_IN_SHOP`.
pub(crate) fn configure_shells_in_shop(value: &serde_json::Value, config_path: &str) {
    let range = value.as_array().and_then(|items| {
        let [min, max] = items.as_slice() else {
            return None;
        };
        let min = min.as_u64()?;
        let max = max.as_u64()?;
        if min > max || max > i32::MAX as u64 {
            return None;
        }
        Some((min as i32, max as i32))
    });
    let (min, max) = match range {
        Some(range) => range,
        None => {
            log::warn!(
                "CCU: invalid shells_in_shop {value} in {config_path}; expected [min, max] with 0 <= min <= max <= {}, using default {DEFAULT_SHELLS_IN_SHOP:?}",
                i32::MAX
            );
            (DEFAULT_SHELLS_IN_SHOP[0], DEFAULT_SHELLS_IN_SHOP[1])
        }
    };
    CITY_SHELLS_MIN.store(min, Relaxed);
    CITY_SHELLS_MAX.store(max, Relaxed);
}

/// # Safety
/// Game thread with an active campaign and the supported executable mapped.
pub(crate) unsafe fn profile() -> Option<usize> {
    let get_profile: GetProfileFn = std::mem::transmute(GET_PROFILE);
    let profile = get_profile();
    (plausible(profile) && readable_span(profile, offset_of!(Profile, trigger) + 0x40))
        .then_some(profile)
}

/// Find a trigger without inserting it unless requested.
///
/// # Safety
/// `profile` was resolved in this game-thread callback and no profile replacement
/// or mutation of its native trigger map may intervene. The key fits inline.
unsafe fn trigger_value(profile: usize, name: &str, create: bool) -> Option<Option<*mut f32>> {
    let map = profile + offset_of!(Profile, trigger);
    if !readable_span(map, MAP_BUCKET_COUNT + size_of::<usize>()) {
        return None;
    }

    // SAFETY: the short key is inline and owns no allocator storage. The insert
    // helper may move it, but the linked cell and its value remain game-owned.
    let mut key = EscadraString::from(name);
    if create {
        // The native helper allocates the bucket array for a map that was never
        // written, so it needs no bucket validation from us.
        let get_or_insert: unsafe extern "C" fn(usize, *mut EscadraString) -> *mut f32 =
            std::mem::transmute(CREATE_TRIGGER_VALUE);
        let value = get_or_insert(map, &mut key);
        return (plausible(value as usize) && readable_span(value as usize, size_of::<f32>()))
            .then_some(Some(value));
    }

    let buckets: usize = read(map + MAP_BUCKETS);
    let bucket_count: usize = read(map + MAP_BUCKET_COUNT);
    if bucket_count == 0 || buckets == 0 {
        // A map that was never written has no bucket array yet, so no key can
        // be stored in it.
        return Some(None);
    }
    let head: usize = read(map + MAP_HEAD);
    let mask: usize = read(map + MAP_MASK);
    let bucket_bytes = bucket_count.checked_mul(2 * size_of::<usize>())?;
    if !plausible(head)
        || !bucket_count.is_power_of_two()
        || mask != bucket_count - 1
        || !plausible(buckets)
        || !readable_span(buckets, bucket_bytes)
    {
        return None;
    }

    let hash = name.bytes().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    let find: unsafe extern "C" fn(usize, *mut [usize; 2], *const EscadraString, u64) -> usize =
        std::mem::transmute(FIND_TRIGGER);
    let mut result = [0; 2];
    find(map, &mut result, &key, hash);
    if result[1] == 0 {
        return Some(None);
    }
    let value = (result[1] + TRIGGER_VALUE) as *mut f32;
    (plausible(value as usize) && readable_span(value as usize, size_of::<f32>()))
        .then_some(Some(value))
}

/// Read the current city's `Node::name` as UTF-8.
///
/// `CURRENT_LOCATION` is a `Location`; its `Node` prefix carries the city name
/// (UR, HATTUSA, ...), which is stable across sessions and unique per city.
///
/// # Safety
/// `location` is the live supplies location on the game thread.
unsafe fn location_name(location: usize) -> String {
    let offset = offset_of!(Node, name);
    let length = read::<u64>(location + offset + 0x10) as usize;
    if length == 0 || length > 64 {
        return String::new();
    }
    let capacity = read::<u64>(location + offset + 0x18);
    let pointer = if capacity > 15 {
        read::<usize>(location + offset)
    } else {
        location + offset
    };
    if !plausible(pointer) || !readable_span(pointer, length) {
        return String::new();
    }
    let mut bytes = Vec::with_capacity(length);
    for index in 0..length {
        bytes.push(read::<u8>(pointer + index));
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Per-city marker key: a hash of the city name, in the profile trigger map.
///
/// # Safety
/// Game thread while entering or using the supplies room.
unsafe fn shop_key() -> Option<String> {
    let location: usize = read(CURRENT_LOCATION);
    if !plausible(location) {
        return Some(SHOP_KEY.to_string());
    }
    let name = location_name(location);
    if name.is_empty() {
        return Some(SHOP_KEY.to_string());
    }
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3)
    });
    let mut key = String::with_capacity(LOCATION_KEY_PREFIX.len() + LOCATION_KEY_DIGITS);
    key.push_str(LOCATION_KEY_PREFIX);
    for digit in (0..LOCATION_KEY_DIGITS).rev() {
        key.push(char::from(
            KEY_DIGITS[((hash >> (digit * 6)) & 63) as usize],
        ));
    }
    Some(key)
}

/// Shells the current city still offers, read from its native item list.
///
/// # Safety
/// Game thread with the live supplies location.
unsafe fn city_stock() -> u32 {
    let location: usize = read(CURRENT_LOCATION);
    if !plausible(location) {
        return 0;
    }
    let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
        std::mem::transmute(SHIP_GET_AMMO_COUNT);
    count(location, HGBB_ITEM.as_ptr().cast()).max(0) as u32
}

/// Table index of the HGBB record, or None when ammo_extended did not define it.
///
/// # Safety
/// Game thread with the ammo table loaded.
unsafe fn hgbb_index() -> Option<i32> {
    let find: unsafe extern "C" fn(*const u8) -> i32 = std::mem::transmute(FIND_AMMO_INDEX);
    let index = find(HGBB_ITEM.as_ptr().cast());
    (index > 0).then_some(index)
}

/// Install the supplies-room hooks that guard the record and stock the city.
///
/// The entry hook runs before the room's register reads the profile. The seam
/// hook runs after the native room is built (so `CURRENT_LOCATION` is set) and
/// before ammo_extended's own shop build at `SHOP_BUILD_SEAM + 5`, so the custom
/// shelf already sees the city's shells.
///
/// # Safety
/// Serialized initialization against the verified Steam 1.163 image.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    session
        .patch_call(
            SUPPLY_ROOM,
            on_supplies_entry as *const (),
            SUPPLY_ROOM_ENTRY_STOLEN,
            true,
            ReturnType::None,
        )
        .map_err(|error| error.to_string())?;

    let mut build = Trampoline::new();
    // Replay the displaced call, then stock the city for this visit.
    build.absolute_call(SHOW_CURSOR_TOOLTIP as *const ());
    build.preserved_call(on_room_built as *const (), &[], &[], ReturnType::None);
    build.relative_jump(SHOP_BUILD_SEAM + 5);
    session
        .detour_trampoline(SHOP_BUILD_SEAM, 5, build)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// `supplyRoom` entry: fail soft when the record is gone.
unsafe extern "C" fn on_supplies_entry() {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if hgbb_index().is_none() {
            log::error!(
                "CCU: ITEM_HGBB is not in the ammo table; ammo_extended's ammo_extended.json must define it. \
                 The HGBB offer is disabled."
            );
            // A profile item without a table record makes the native register index
            // past the vector, so drop the items instead of crashing the room.
            withdraw_profile_items();
        }
    }));
}

/// The supplies room is built: stock the current city before ammo_extended reads it.
unsafe extern "C" fn on_room_built() {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if hgbb_index().is_some() {
            ensure_city_stocked();
        }
    }));
}

/// Remove every `ITEM_HGBB` profile entry when the record cannot be resolved.
///
/// # Safety
/// Game thread with a live campaign profile.
unsafe fn withdraw_profile_items() {
    let Some(profile) = profile() else {
        return;
    };
    let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
        std::mem::transmute(PROFILE_GET_ITEM_COUNT);
    let held = count(profile, HGBB_ITEM.as_ptr().cast());
    if held <= 0 {
        return;
    }
    let remove: unsafe extern "C" fn(usize, *const u8, i32) -> i32 =
        std::mem::transmute(PROFILE_REMOVE_ITEM);
    remove(profile, HGBB_ITEM.as_ptr().cast(), held);
    log::warn!("CCU: removed {held} ITEM_HGBB shells so the supplies register stays valid");
}

/// Stock the current city once, the first time it is visited.
///
/// # Safety
/// Game thread with the live supplies location and the HGBB record present.
unsafe fn ensure_city_stocked() {
    let location: usize = read(CURRENT_LOCATION);
    let Some(profile) = profile() else {
        log::warn!("CCU: HGBB stocking skipped: no campaign profile");
        return;
    };
    let Some(index) = hgbb_index() else {
        log::warn!("CCU: HGBB stocking skipped: ITEM_HGBB is not in the ammo table");
        return;
    };
    if !plausible(location) {
        log::warn!("CCU: HGBB stocking skipped: no current location");
        return;
    }
    let stock = city_stock();
    let Some(key) = shop_key() else { return };
    if stock > 0 {
        // A city stocked before the key change has no name-keyed marker yet.
        // Record it now so selling out does not restock the city later.
        if trigger_value(profile, &key, false).flatten().is_none() {
            if let Some(marker) = trigger_value(profile, &key, true).flatten() {
                marker.write_unaligned(1.0);
            }
        }
        log::info!("CCU: HGBB this city already offers {stock} shells");
        return;
    }
    if trigger_value(profile, &key, false).flatten().is_some() {
        log::info!("CCU: HGBB this city was stocked before ({key}); not restocking");
        return;
    }
    let min = CITY_SHELLS_MIN.load(Relaxed);
    let max = CITY_SHELLS_MAX.load(Relaxed);
    // Inclusive uniform draw in [min, max]; width >= 1 keeps `pick` nonzero.
    let shells = min + pick((max - min) as usize + 1) as i32;
    if shells > 0 {
        let add: unsafe extern "C" fn(usize, i32, i32) -> i32 =
            std::mem::transmute(ADD_AMMO_TO_LOCATION);
        add(location, index, shells);
    }
    if let Some(marker) = trigger_value(profile, &key, true).flatten() {
        marker.write_unaligned(1.0);
    }
    log::info!("CCU: stocked {shells} HGBB shells in this city ({key})");
}

/// Grants the configured starting shells once to each campaign profile.
///
/// A new campaign starts with an empty profile trigger map, so the marker both
/// makes the grant one-time and keeps it from repeating on every tick. A marker
/// is written even when the configured amount is zero, so raising the value
/// later does not retroactively grant shells to an existing campaign.
///
/// # Safety
/// Game thread with the live campaign map.
pub(crate) unsafe fn grant_starting_stock() {
    let Some(profile) = profile() else {
        return;
    };
    if trigger_value(profile, START_KEY, false).flatten().is_some() {
        return;
    }
    if hgbb_index().is_none() {
        return;
    }
    let amount = STARTING_SHELLS.load(Relaxed).min(i32::MAX as u32);
    if amount > 0 {
        let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
            std::mem::transmute(PROFILE_GET_ITEM_COUNT);
        let before = count(profile, HGBB_ITEM.as_ptr().cast()).max(0);
        let add: unsafe extern "C" fn(usize, *const u8, i32) =
            std::mem::transmute(PROFILE_ADD_ITEM);
        add(profile, HGBB_ITEM.as_ptr().cast(), amount as i32);
        let after = count(profile, HGBB_ITEM.as_ptr().cast()).max(0);
        let added = after - before;
        if added != amount as i32 {
            log::warn!("CCU: starting stock added {added} HGBB shells instead of {amount}");
        } else {
            log::info!("CCU: granted {amount} starting HGBB shells");
        }
    }
    if let Some(marker) = trigger_value(profile, START_KEY, true).flatten() {
        marker.write_unaligned(1.0);
    }
}

/// Shells the campaign owns, read from the profile item list.
///
/// # Safety
/// Game thread with an active campaign.
pub(crate) unsafe fn available() -> u32 {
    let Some(profile) = profile() else {
        return 0;
    };
    let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
        std::mem::transmute(PROFILE_GET_ITEM_COUNT);
    count(profile, HGBB_ITEM.as_ptr().cast()).max(0) as u32
}

/// Spend `shells` from the campaign stock and return what is left.
///
/// # Safety
/// Game thread; `expected_profile` identifies the campaign that issued the order.
pub(crate) unsafe fn spend(expected_profile: usize, shells: u32) -> Option<u32> {
    let profile = profile()?;
    if profile != expected_profile {
        return None;
    }
    let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
        std::mem::transmute(PROFILE_GET_ITEM_COUNT);
    let held = count(profile, HGBB_ITEM.as_ptr().cast());
    if held <= 0 || shells > held as u32 {
        return None;
    }
    let remove: unsafe extern "C" fn(usize, *const u8, i32) -> i32 =
        std::mem::transmute(PROFILE_REMOVE_ITEM);
    remove(profile, HGBB_ITEM.as_ptr().cast(), shells as i32);
    let remaining = count(profile, HGBB_ITEM.as_ptr().cast()).max(0) as u32;
    if remaining != held as u32 - shells {
        log::warn!(
            "CCU: HGBB spend removed {} shells instead of {shells}",
            held as u32 - remaining
        );
    }
    Some(remaining)
}
