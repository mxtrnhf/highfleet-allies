//! Campaign-only HGBB stock, stored in the native profile's serialized triggers.

use std::mem::{offset_of, size_of};

use highfleet::{general::EscadraString, v1_163::profile::Profile};

use crate::{
    memory::readable_span,
    native::{plausible, read, GetProfileFn, GET_PROFILE},
    native_layout::{Node, NODE_CODE},
};

pub(crate) const CRATE_ROUNDS: u32 = 250;
pub(crate) const CRATE_PRICE: i32 = 1;
pub(crate) const SHOP_CRATES: u32 = 100;
// Stay exact in the serialized float and bound artillery plans and allocations.
pub(crate) const STOCK_LIMIT: u32 = 250_000;
const STOCK_KEY: &str = "CCU_HGBB";
// City supplies handlers use this live Location; Node::id is serialized as m_id.
const CURRENT_LOCATION: usize = 0x1_43a1_1940;
const LOCATION_CLASS: u16 = 0xc7;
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
    assert!(offset_of!(Profile, cash) == 0x2a8);
    assert!(offset_of!(Profile, trigger) == 0x3f0);
    assert!(size_of::<EscadraString>() == 0x20 && STOCK_KEY.len() <= 15);
    assert!(LOCATION_KEY_PREFIX.len() + LOCATION_KEY_DIGITS <= 15);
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
    let head: usize = read(map + MAP_HEAD);
    let buckets: usize = read(map + MAP_BUCKETS);
    let mask: usize = read(map + MAP_MASK);
    let bucket_count: usize = read(map + MAP_BUCKET_COUNT);
    let bucket_bytes = bucket_count.checked_mul(2 * size_of::<usize>())?;
    if !plausible(head)
        || !bucket_count.is_power_of_two()
        || mask != bucket_count - 1
        || !plausible(buckets)
        || !readable_span(buckets, bucket_bytes)
    {
        return None;
    }

    // SAFETY: the short key is inline and owns no allocator storage. The insert
    // helper may move it, but the linked cell and its value remain game-owned.
    let mut key = EscadraString::from(name);
    let value = if create {
        let get_or_insert: unsafe extern "C" fn(usize, *mut EscadraString) -> *mut f32 =
            std::mem::transmute(CREATE_TRIGGER_VALUE);
        get_or_insert(map, &mut key)
    } else {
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
        (result[1] + TRIGGER_VALUE) as *mut f32
    };
    (plausible(value as usize) && readable_span(value as usize, size_of::<f32>()))
        .then_some(Some(value))
}

/// # Safety
/// `value` is the live game-owned scalar returned by `trigger_value`.
unsafe fn stored_count(value: *const f32, limit: u32) -> Option<u32> {
    let count = value.read_unaligned();
    (count >= 0.0 && count <= limit as f32 && count.fract() == 0.0).then_some(count as u32)
}

/// # Safety
/// Game thread while entering or using the supplies room.
unsafe fn shop_key() -> Option<String> {
    let location: usize = read(CURRENT_LOCATION);
    if !plausible(location)
        || !readable_span(location, offset_of!(Node, id) + size_of::<i64>())
        || read::<u16>(location + NODE_CODE) != LOCATION_CLASS
    {
        return None;
    }
    let id = read::<i64>(location + offset_of!(Node, id)) as u64;
    if id == 0 {
        return None;
    }

    // Encode all 64 bits of the saved identifier into an inline native string.
    // Each city gets a separate trigger without transferring heap ownership.
    let mut key = String::with_capacity(LOCATION_KEY_PREFIX.len() + LOCATION_KEY_DIGITS);
    key.push_str(LOCATION_KEY_PREFIX);
    for digit in (0..LOCATION_KEY_DIGITS).rev() {
        key.push(char::from(KEY_DIGITS[((id >> (digit * 6)) & 63) as usize]));
    }
    Some(key)
}

/// # Safety
/// Live campaign profile on the game thread. No native pointers are retained.
unsafe fn quote_for(profile: usize, shop: &str) -> Option<ShopQuote> {
    let bought = match trigger_value(profile, shop, false)? {
        Some(value) => stored_count(value, SHOP_CRATES)?,
        None => 0,
    };
    let rounds = match trigger_value(profile, STOCK_KEY, false)? {
        Some(value) => stored_count(value, STOCK_LIMIT)?,
        None => 0,
    };
    let cash = read::<i32>(profile + offset_of!(Profile, cash)).max(0);
    Some(ShopQuote {
        crates_left: SHOP_CRATES - bought,
        capacity: (STOCK_LIMIT - rounds) / CRATE_ROUNDS,
        affordable: (cash / CRATE_PRICE) as u32,
    })
}

/// # Safety
/// Game thread while entering or using the supplies room.
pub(crate) unsafe fn shop_quote() -> Option<ShopQuote> {
    quote_for(profile()?, &shop_key()?)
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
    let shop = shop_key().ok_or("SHOP UNAVAILABLE")?;
    let quote = quote_for(profile, &shop).ok_or("SHOP UNAVAILABLE")?;
    if quantity == 0 {
        return Err("SELECT AT LEAST ONE CRATE");
    }
    if quote.limit() == 0 {
        return Err(quote.unavailable_reason());
    }
    if quantity > quote.limit() {
        return Err("AVAILABLE QUANTITY CHANGED");
    }

    let city_stock = trigger_value(profile, &shop, true)
        .flatten()
        .ok_or("SHOP UNAVAILABLE")?;
    let campaign_stock = trigger_value(profile, STOCK_KEY, true)
        .flatten()
        .ok_or("HGBB STOCK UNAVAILABLE")?;
    // Native unordered_map inserts may rehash buckets, but keep the linked
    // value cells stable. No native call interleaves these updates.
    let cash = (profile + offset_of!(Profile, cash)) as *mut i32;
    let total_rounds = stored_count(campaign_stock, STOCK_LIMIT).ok_or("HGBB STOCK UNAVAILABLE")?
        + quantity * CRATE_ROUNDS;
    let crates_left = quote.crates_left - quantity;
    cash.write_unaligned(cash.read_unaligned() - quantity as i32 * CRATE_PRICE);
    city_stock.write_unaligned((SHOP_CRATES - crates_left) as f32);
    campaign_stock.write_unaligned(total_rounds as f32);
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
    let shop = shop_key().ok_or("SHOP UNAVAILABLE")?;
    let quote = quote_for(profile, &shop).ok_or("SHOP UNAVAILABLE")?;
    if quantity == 0 {
        return Err("SELECT AT LEAST ONE CRATE");
    }
    if quantity > owned_crates() {
        return Err("NOT ENOUGH HGBB CRATES");
    }
    if quote.crates_left + quantity > SHOP_CRATES {
        return Err("SHOP STOCK FULL");
    }
    let city_stock = trigger_value(profile, &shop, true)
        .flatten()
        .ok_or("SHOP UNAVAILABLE")?;
    let campaign_stock = trigger_value(profile, STOCK_KEY, true)
        .flatten()
        .ok_or("HGBB STOCK UNAVAILABLE")?;
    let cash = (profile + offset_of!(Profile, cash)) as *mut i32;
    let rounds = stored_count(campaign_stock, STOCK_LIMIT).ok_or("HGBB STOCK UNAVAILABLE")?
        - quantity * CRATE_ROUNDS;
    let crates_left = quote.crates_left + quantity;
    cash.write_unaligned(cash.read_unaligned() + quantity as i32 * CRATE_PRICE);
    city_stock.write_unaligned((SHOP_CRATES - crates_left) as f32);
    campaign_stock.write_unaligned(rounds as f32);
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
