//! Campaign-only HGBB stock, stored in the native profile's serialized triggers.

use std::ffi::CStr;
use std::mem::{offset_of, size_of};

use highfleet::{general::EscadraString, v1_163::profile::Profile};

use crate::{
    memory::readable_span,
    native::{plausible, read, GetProfileFn, GET_PROFILE},
    native_layout::Node,
};

pub(crate) const CRATE_ROUNDS: u32 = 250;
pub(crate) const CRATE_PRICE: i32 = 1;
// Temporary: a new campaign stocks 50 crates per city instead of 100.
pub(crate) const SHOP_CRATES: u32 = 50;
// Shop stock lives in the city's own native item list, so the game's save
// keeps it and every city has its own offering. Only a "this city was already
// stocked" marker is ours, keyed by a hash of the city name because the
// location id is assigned again on load. `CURRENT_LOCATION` is a `Location`,
// whose `Node::name` is the stable, unique city name.
const SHOP_KEY: &str = "CCU_HGBB_SHOP";
const CURRENT_LOCATION: usize = 0x1_43a1_1940;
const SHIP_GET_AMMO_COUNT: usize = 0x1_400f_0060;
const ADD_AMMO_TO_LOCATION: usize = 0x1_4011_0470;
const FIND_AMMO_INDEX: usize = 0x1_4021_abb0;
/// Native calls take a C string; a `&str` pointer is not terminated and made
/// `FindAmmoIndex` miss the record.
pub(crate) const HGBB_ITEM: &CStr = c"ITEM_HGBB";
const LOCATION_KEY_PREFIX: &str = "HB_";
const LOCATION_KEY_DIGITS: usize = 11;
const KEY_DIGITS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_-";

// Stay exact in the serialized float and bound artillery plans and allocations.
pub(crate) const STOCK_LIMIT: u32 = 250_000;
const STOCK_KEY: &str = "CCU_HGBB";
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
    assert!(offset_of!(Profile, cash) == 0x2a8);
    assert!(offset_of!(Profile, trigger) == 0x3f0);
    assert!(size_of::<EscadraString>() == 0x20 && STOCK_KEY.len() <= 15);
};

pub(crate) struct ShopQuote {
    pub(crate) crates_left: u32,
    capacity: u32,
    affordable: u32,
}

impl ShopQuote {
    pub(crate) fn limit(&self) -> u32 {
        self.crates_left.min(self.capacity).min(self.affordable)
    }

    pub(crate) fn unavailable_reason(&self) -> &'static str {
        if self.crates_left == 0 {
            "HGBB SOLD OUT"
        } else if self.affordable == 0 {
            "NOT ENOUGH GOLD"
        } else {
            "HGBB STOCK FULL"
        }
    }
}

pub(crate) struct Receipt {
    pub(crate) rounds: u32,
    pub(crate) crates_left: u32,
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

/// # Safety
/// `value` is the live game-owned scalar returned by `trigger_value`.
unsafe fn stored_count(value: *const f32, limit: u32) -> Option<u32> {
    let count = value.read_unaligned();
    (count >= 0.0 && count <= limit as f32 && count.fract() == 0.0).then_some(count as u32)
}

/// Read the current city's `Node::name` as UTF-8.
///
/// `CURRENT_LOCATION` is a `Location`; its `Node` prefix carries the city name
/// (UR, HATTUSA, ...), which is stable across sessions and unique per city. The
/// level seria name at +0x288 is `City_generated.seria` for every generated
/// city, so it cannot identify a city.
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

/// Per-city stock key: a hash of the city name, in the same trigger map the
/// campaign stock uses. Falls back to the campaign-wide key when the name is
/// unavailable, so the stock still persists.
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

/// Crates the current city offers, read from its native item list.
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

/// Table index of the HGBB record, or None when it is not registered yet.
///
/// # Safety
/// Game thread with the ammo table loaded.
unsafe fn hgbb_index() -> Option<i32> {
    let find: unsafe extern "C" fn(*const u8) -> i32 = std::mem::transmute(FIND_AMMO_INDEX);
    let index = find(HGBB_ITEM.as_ptr().cast());
    (index > 0).then_some(index)
}

/// Stock the current city once, the first time it is visited.
///
/// # Safety
/// Game thread with the live supplies location and the HGBB record present.
pub(crate) unsafe fn ensure_city_stocked() {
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
        log::info!("CCU: HGBB this city already offers {stock} crates");
        return;
    }
    if trigger_value(profile, &key, false).flatten().is_some() {
        log::info!("CCU: HGBB this city was stocked before ({key}); not restocking");
        return;
    }
    let add: unsafe extern "C" fn(usize, i32, i32) -> i32 =
        std::mem::transmute(ADD_AMMO_TO_LOCATION);
    add(location, index, SHOP_CRATES as i32);
    if let Some(marker) = trigger_value(profile, &key, true).flatten() {
        marker.write_unaligned(1.0);
    }
    log::info!("CCU: stocked {SHOP_CRATES} HGBB crates in this city ({key})");
}

/// # Safety
/// Live campaign profile on the game thread. No native pointers are retained.
unsafe fn quote_for(profile: usize, _shop: &str) -> Option<ShopQuote> {
    let crates_left = city_stock();
    let rounds = match trigger_value(profile, STOCK_KEY, false)? {
        Some(value) => stored_count(value, STOCK_LIMIT)?,
        None => 0,
    };
    let cash = read::<i32>(profile + offset_of!(Profile, cash)).max(0);
    Some(ShopQuote {
        crates_left,
        capacity: (STOCK_LIMIT - rounds) / CRATE_ROUNDS,
        affordable: (cash / CRATE_PRICE) as u32,
    })
}

/// # Safety
/// Game thread while entering or using the supplies room.
pub(crate) unsafe fn shop_quote() -> Option<ShopQuote> {
    quote_for(profile()?, "")
}

/// # Safety
/// Game thread with an active campaign. No native pointers are retained.
pub(crate) unsafe fn available() -> u32 {
    profile()
        .and_then(|profile| trigger_value(profile, STOCK_KEY, false).flatten())
        .and_then(|value| stored_count(value, STOCK_LIMIT))
        .unwrap_or(0)
}

/// Crates the campaign already owns, rounded down from the stock.
///
/// # Safety
/// Game thread with an active campaign.
pub(crate) unsafe fn owned_crates() -> u32 {
    available() / CRATE_ROUNDS
}

/// # Safety
/// Game-thread click in the live supplies room. The whole order is revalidated
/// before changing cash, city stock, or campaign stock.
pub(crate) unsafe fn buy_crates(quantity: u32) -> Result<Receipt, &'static str> {
    let profile = profile().ok_or("SHOP UNAVAILABLE")?;
    let quote = quote_for(profile, "").ok_or("SHOP UNAVAILABLE")?;
    if quantity == 0 {
        return Err("SELECT AT LEAST ONE CRATE");
    }
    if quote.limit() == 0 {
        return Err(quote.unavailable_reason());
    }
    if quantity > quote.limit() {
        return Err("AVAILABLE QUANTITY CHANGED");
    }

    let location: usize = read(CURRENT_LOCATION);
    let index = hgbb_index().ok_or("SHOP UNAVAILABLE")?;
    let campaign_stock = trigger_value(profile, STOCK_KEY, true)
        .flatten()
        .ok_or("HGBB STOCK UNAVAILABLE")?;
    let rounds = stored_count(campaign_stock, STOCK_LIMIT).ok_or("HGBB STOCK UNAVAILABLE")?;
    let cash = (profile + offset_of!(Profile, cash)) as *mut i32;
    // The city's own item list keeps the offering, so the game's save persists
    // it. `AddAmmoToLocation` adds a *signed* amount: taking crates is a
    // negative amount, and it reports a clamped delta, so the applied amount
    // comes from the list itself.
    let before = city_stock();
    let change: unsafe extern "C" fn(usize, i32, i32) -> i32 =
        std::mem::transmute(ADD_AMMO_TO_LOCATION);
    let reported = change(location, index, -(quantity as i32));
    let crates_left = city_stock();
    let applied = before.saturating_sub(crates_left);
    if applied == 0 {
        return Err("AVAILABLE QUANTITY CHANGED");
    }
    let total_rounds = rounds + applied * CRATE_ROUNDS;
    cash.write_unaligned(cash.read_unaligned() - applied as i32 * CRATE_PRICE);
    campaign_stock.write_unaligned(total_rounds as f32);
    log::info!(
        "CCU: HGBB took {applied} crates (asked {quantity}, native reported {reported}); city has {crates_left} left"
    );
    Ok(Receipt {
        rounds: total_rounds,
        crates_left,
    })
}

/// Sell crates back to the city: refund gold, restore city stock, drop rounds.
///
/// # Safety
/// Game-thread click in the live supplies room. The whole order is revalidated
/// before changing cash, city stock, or campaign stock.
pub(crate) unsafe fn sell_crates(quantity: u32) -> Result<Receipt, &'static str> {
    let profile = profile().ok_or("SHOP UNAVAILABLE")?;
    if quantity == 0 {
        return Err("SELECT AT LEAST ONE CRATE");
    }
    if quantity > owned_crates() {
        return Err("NOT ENOUGH HGBB CRATES");
    }
    let location: usize = read(CURRENT_LOCATION);
    let index = hgbb_index().ok_or("SHOP UNAVAILABLE")?;
    let campaign_stock = trigger_value(profile, STOCK_KEY, true)
        .flatten()
        .ok_or("HGBB STOCK UNAVAILABLE")?;
    let rounds = stored_count(campaign_stock, STOCK_LIMIT).ok_or("HGBB STOCK UNAVAILABLE")?;
    let cash = (profile + offset_of!(Profile, cash)) as *mut i32;
    // `AddAmmoToLocation` applies the whole amount but reports a delta clamped to
    // the crates the city already had, and 0 when it creates the item, so the
    // applied amount comes from the list itself.
    let before = city_stock();
    let add: unsafe extern "C" fn(usize, i32, i32) -> i32 =
        std::mem::transmute(ADD_AMMO_TO_LOCATION);
    let reported = add(location, index, quantity as i32);
    let crates_left = city_stock();
    let applied = crates_left.saturating_sub(before);
    if applied == 0 {
        return Err("AVAILABLE QUANTITY CHANGED");
    }
    let rounds = rounds
        .checked_sub(applied * CRATE_ROUNDS)
        .ok_or("NOT ENOUGH HGBB CRATES")?;
    cash.write_unaligned(cash.read_unaligned() + applied as i32 * CRATE_PRICE);
    campaign_stock.write_unaligned(rounds as f32);
    log::info!(
        "CCU: HGBB returned {applied} crates (asked {quantity}, native reported {reported}); city has {crates_left} left"
    );
    Ok(Receipt {
        rounds,
        crates_left,
    })
}

/// # Safety
/// Game thread; `expected_profile` identifies the campaign that issued the order.
pub(crate) unsafe fn spend(expected_profile: usize, rounds: u32) -> Option<u32> {
    let profile = profile()?;
    if profile != expected_profile {
        return None;
    }
    let stock = trigger_value(profile, STOCK_KEY, false).flatten()?;
    let remaining = stored_count(stock, STOCK_LIMIT)?.checked_sub(rounds)?;
    stock.write_unaligned(remaining as f32);
    Some(remaining)
}
