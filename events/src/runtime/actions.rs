//! Native city effects and `HFE_*` / `NO_REFUEL` choice action handlers.
//!
//! Game objects are borrowed and never owned or dropped. All scalar reads and writes go through
//! `memory` page-checked helpers. Choice action tokens run from `Dialog_ExecuteChoiceActions`.

use std::ffi::{c_char, c_void, CStr};
use std::mem::size_of;

use super::hooks::LOOKUP_RVA;
use super::memory::{
    read_f32_at, read_game_string, read_i32_at, read_usize_at, readable_span, writable_span,
    write_f32_at, write_game_string, write_i32_at, write_u8_at, GameString,
};
use super::{game_base, read_cstr_bounded, state, LOCATION_SPAN};

const PLAYER_ESCADRA_RVA: usize = 0x03a1_3eb0;
const GET_PROFILE_RVA: usize = 0x0029_2a90;
/// `Location.fuel` (`m_fuel`, the city's buyable fuel reserve), in internal units (tonnes x 1000).
const LOCATION_FUEL_RESERVE: usize = 0x26c;
/// `Location.fuelGranted` (`m_fuel_granted`, stock already bought for the docked fleet to pump).
const LOCATION_FUEL_GRANTED: usize = 0x274;
const LOCATION_REPAIR_CAPACITY: usize = 0x278;
const LOCATION_SUPPLIES: usize = 0x27c;
const LOCATION_SHIPWORKS: usize = 0x27d;
/// `Location.items`: `SentinelList<Item>` header (head at +0x338, count at +0x340).
const LOCATION_ITEMS_HEAD: usize = 0x338;
const LOCATION_ITEMS_SPAN: usize = 0x348;
const ITEM_INDEX: usize = 0x48;
const ITEM_COUNT: usize = 0x4c;
const LIST_NEXT: usize = 0x0;
const LIST_DATA: usize = 0x10;
const MAX_LOCATION_ITEMS: usize = 4096;
const ADD_AMMO_TO_LOCATION_RVA: usize = 0x0011_0470;
const GUI_DESTROY_ELEMENTS_BY_NAME_RVA: usize = 0x1a_9420;
const AMMO_LIST_BEGIN_RVA: usize = 0x03a1_3be0;
const AMMO_RECORD_SIZE: usize = 0x188;
const AMMO_RETICLE: usize = 0x0;
const AMMO_MILIMETERAGE: usize = 0x68;
const AMMO_SHOP_PRICE: usize = 0x170;
const MAX_AMMO_RECORDS: usize = 4096;
const PROFILE_ADD_ITEM_BY_INDEX_RVA: usize = 0x0029_3bb0;
/// Flat `somethingBodyArray_` (`Body*`, rebuilt every frame) and its `u32` count.
const BODY_ARRAY_RVA: usize = 0x03a3_3c90;
const BODY_COUNT_RVA: usize = 0x03a5_1150;
const MAX_BODIES: usize = 15_000;
const NODE_TYPE: usize = 0xe8;
const BODY_LOGIC_F1: usize = 0x3d0;
const BODY_LOGIC_I1: usize = 0x3e4;
const BODY_PAD_SPAN: usize = 0x3e8;
const FLEET_SHIP_LIST: usize = 0x100;
const MAX_FLEET_SHIPS: usize = 64;
const GET_PROPERTY_LINKED_OBJECT_RVA: usize = 0x0021_b070;
const CREATURE_REPAIR_BONUS: usize = 0xb60;
const ESCADRA_SPARE_PARTS: usize = 0x478;
const ESCADRA_PARTS_SPAN: usize = 0x47c;
const PENDING_EVENT_RVA: usize = 0x003c_2ba0;
const STRING_TIDY_RVA: usize = 0x0000_6d70;
const GUI_CREATE_MESSAGE_PANEL_RVA: usize = 0x00a_31f0;

const BANNER_TOKEN_PREFIX: &[u8] = b"HFE_BANNER=";
const CONTINUE_NATIVE_TOKEN: &[u8] = b"HFE_CONTINUE_NATIVE_EVENT";
const NO_REFUEL_TOKEN: &[u8] = b"NO_REFUEL";
const CITY_FUEL_TOKEN_PREFIX: &[u8] = b"HFE_CITY_FUEL=";
const CITY_AMMO_SET_PREFIX: &[u8] = b"HFE_CITY_AMMO=";
const CITY_AMMO_DIV_PREFIX: &[u8] = b"HFE_CITY_AMMO_DIV=";
const CITY_REPAIR_SCALE_PREFIX: &[u8] = b"HFE_CITY_REPAIR_SCALE=";
const FLEET_PARTS_PREFIX: &[u8] = b"HFE_FLEET_PARTS=";
const AMMO_GIFT_PREFIX: &[u8] = b"HFE_AMMO_GIFT=";

fn parse_u32(bytes: &[u8]) -> Option<u32> {
    std::str::from_utf8(bytes).ok()?.parse::<u32>().ok()
}

fn parse_i32(bytes: &[u8]) -> Option<i32> {
    std::str::from_utf8(bytes).ok()?.parse::<i32>().ok()
}

/// Sets both the city's buyable reserve (`+0x26c`) and pump stock (`+0x274`) from tonnes.
/// Callers must have validated `location` writability; scalar writes also self-check.
///
/// # Safety
/// `location` must be a validated live `Location*` on the game thread.
unsafe fn write_city_fuel(location: usize, tonnes: u32) -> bool {
    let units = tonnes as f32 * 1000.0;
    let a = unsafe { write_f32_at(location + LOCATION_FUEL_RESERVE, units) };
    let b = unsafe { write_f32_at(location + LOCATION_FUEL_GRANTED, units) };
    a && b
}

/// # Safety
/// Called on the game thread with a candidate game-owned `Location` pointer and C string.
pub unsafe fn apply_city_effect_inner(location: usize, effect: *const c_char) -> u8 {
    let base = game_base();
    if base == 0 || location == 0 || effect.is_null() {
        return 0;
    }
    if !readable_span(location, LOCATION_SPAN) || !writable_span(location, LOCATION_SPAN) {
        log::warn!("hf_events: city effect skipped: location {location:#x} is not writable");
        return 0;
    }
    // SAFETY: page-checked bounded read of the external C string (max 64 bytes).
    let Some(name) = (unsafe { read_cstr_bounded(effect, 64) }) else {
        log::warn!("hf_events: city effect skipped: unreadable or unterminated effect string");
        return 0;
    };
    let current_location =
        unsafe { read_usize_at(base + state::CURRENT_LOCATION_RVA) }.unwrap_or(0);
    let on_current_city = current_location == location;
    let destroy_on_current = |gui_name: &CStr| {
        if !on_current_city {
            return;
        }
        // SAFETY: verified image global function pointer and static NUL-terminated name.
        unsafe {
            let destroy: unsafe extern "C" fn(*const c_char) =
                std::mem::transmute(base + GUI_DESTROY_ELEMENTS_BY_NAME_RVA);
            destroy(gui_name.as_ptr());
        }
    };

    let effect_name = match name.as_slice() {
        b"no_refuel" | b"NO_REFUEL" => {
            if !unsafe { write_city_fuel(location, 0) } {
                return 0;
            }
            "no_refuel"
        }
        b"no_shipworks" | b"NO_SHIPWORKS" => {
            destroy_on_current(c"LANDMODE_SHIPWORKS");
            if !unsafe { write_u8_at(location + LOCATION_SHIPWORKS, 0) } {
                return 0;
            }
            "no_shipworks"
        }
        b"no_supplies" | b"NO_SUPPLIES" => {
            destroy_on_current(c"HOUSE_SUPPLIES");
            if !unsafe { write_u8_at(location + LOCATION_SUPPLIES, 0) } {
                return 0;
            }
            "no_supplies"
        }
        b"no_repair" | b"NO_REPAIR" => {
            destroy_on_current(c"LANDMODE_SHIPWORKS");
            let a = unsafe { write_f32_at(location + LOCATION_REPAIR_CAPACITY, 0.0) };
            let b = unsafe { write_u8_at(location + LOCATION_SHIPWORKS, 0) };
            if !a || !b {
                return 0;
            }
            "no_repair"
        }
        _ => return 0,
    };
    log::info!("hf_events: applied city effect `{effect_name}` at {location:#x}");
    1
}

/// # Safety
/// `location` is a live `Location*` writable across `LOCATION_SPAN`.
unsafe fn set_city_fuel(location: usize, tonnes: u32) -> bool {
    if location == 0
        || !readable_span(location, LOCATION_SPAN)
        || !writable_span(location, LOCATION_SPAN)
    {
        log::warn!("hf_events: city fuel effect skipped: location {location:#x} is not writable");
        return false;
    }
    if unsafe { write_city_fuel(location, tonnes) } {
        log::info!("hf_events: set city fuel reserve at {location:#x} to {tonnes} t");
        true
    } else {
        false
    }
}

/// # Safety
/// `location` is a live `Location*` writable across `LOCATION_SPAN`.
unsafe fn deny_refuel_at(location: usize) -> bool {
    if location == 0
        || !readable_span(location, LOCATION_SPAN)
        || !writable_span(location, LOCATION_SPAN)
    {
        log::warn!("hf_events: no_refuel skipped: location {location:#x} is not writable");
        return false;
    }
    if unsafe { write_city_fuel(location, 0) } {
        log::info!("hf_events: denied refueling at current city {location:#x}");
        true
    } else {
        false
    }
}

/// Snapshot of the city's native Item list (`Location+0x338`) as `(ammo index, count)` pairs.
///
/// # Safety
/// Reads page-validated memory only; returns Rust-owned tuples without touching native lists.
unsafe fn location_items(location: usize) -> Option<Vec<(i32, i32)>> {
    if !readable_span(location, LOCATION_ITEMS_SPAN) {
        return None;
    }
    let head = unsafe { read_usize_at(location + LOCATION_ITEMS_HEAD) }?;
    if head == 0 || !readable_span(head, 0x18) {
        return None;
    }
    let mut node = unsafe { read_usize_at(head + LIST_NEXT) }?;
    let mut items = Vec::new();
    for _ in 0..MAX_LOCATION_ITEMS {
        if node == 0 || node == head {
            return Some(items);
        }
        if !readable_span(node, 0x18) {
            return None;
        }
        let data = unsafe { read_usize_at(node + LIST_DATA) }.unwrap_or(0);
        if data != 0 && readable_span(data, 0x50) {
            let index = unsafe { read_i32_at(data + ITEM_INDEX) }.unwrap_or(0);
            let count = unsafe { read_i32_at(data + ITEM_COUNT) }.unwrap_or(0);
            if index > 0 && count > 0 {
                items.push((index, count));
            }
        }
        node = unsafe { read_usize_at(node + LIST_NEXT) }?;
    }
    None
}

enum AmmoStockChange {
    Set(i32),
    /// Positive `i32` divisor only — constructed via `i32::try_from` + `> 0` filter (M6).
    Divide(i32),
}

impl AmmoStockChange {
    fn divide(raw_divisor: u32) -> Option<Self> {
        i32::try_from(raw_divisor)
            .ok()
            .filter(|&divisor| divisor > 0)
            .map(Self::Divide)
    }
}

/// Rewrites every ammo count in the city's Item list through `AddAmmoToLocation`.
///
/// # Safety
/// Called on the game thread; validates `location` list spans and writability before mutating.
unsafe fn change_city_ammo(base: usize, location: usize, change: AmmoStockChange) -> bool {
    if location == 0
        || !readable_span(location, LOCATION_ITEMS_SPAN)
        || !writable_span(location, LOCATION_ITEMS_SPAN)
    {
        log::warn!("hf_events: city ammo effect skipped: location {location:#x} is not writable");
        return false;
    }
    let Some(items) = (unsafe { location_items(location) }) else {
        log::warn!("hf_events: city ammo effect skipped: item list at {location:#x} is unreadable");
        return false;
    };
    let delta_for = |count: i32| -> Option<i32> {
        let target = match change {
            AmmoStockChange::Set(value) => value,
            AmmoStockChange::Divide(divisor) => {
                if divisor <= 0 {
                    return None;
                }
                count.checked_div(divisor)?
            }
        };
        target.checked_sub(count)
    };
    // SAFETY: verified 1.163 `AddAmmoToLocation(Location*, int itemIndex, int delta)`.
    let add_ammo: unsafe extern "C" fn(usize, i32, i32) -> i32 =
        unsafe { std::mem::transmute(base + ADD_AMMO_TO_LOCATION_RVA) };
    let mut changed = 0_usize;
    let mut removed = 0_usize;
    for (index, count) in items {
        let Some(delta) = delta_for(count) else {
            log::warn!("hf_events: city ammo change aborted on arithmetic overflow");
            return false;
        };
        if delta == 0 {
            continue;
        }
        let _ = unsafe { add_ammo(location, index, delta) };
        changed += 1;
        if count.saturating_add(delta) <= 0 {
            removed += 1;
        }
    }
    let operation = match change {
        AmmoStockChange::Set(value) => format!("set {value}"),
        AmmoStockChange::Divide(divisor) => format!("divide by {divisor}"),
    };
    log::info!(
        "hf_events: city ammo stock at {location:#x}: {operation}, changed {changed} entries, removed {removed}"
    );
    true
}

/// Grants `count` of a random purchasable ammo record matching `label`.
///
/// # Safety
/// Called on the game thread; all table/profile spans are page-checked before reading.
unsafe fn grant_random_ammo(base: usize, label: &[u8], count: u32) -> bool {
    if label.is_empty() || count == 0 || count > i32::MAX as u32 {
        return false;
    }
    let Some(begin) = (unsafe { read_usize_at(base + AMMO_LIST_BEGIN_RVA) }) else {
        return false;
    };
    let Some(end) = (unsafe { read_usize_at(base + AMMO_LIST_BEGIN_RVA + 8) }) else {
        return false;
    };
    if begin == 0 || end < begin {
        return false;
    }
    let bytes = end - begin;
    if bytes % AMMO_RECORD_SIZE != 0 {
        return false;
    }
    let records = bytes / AMMO_RECORD_SIZE;
    if records == 0 || records > MAX_AMMO_RECORDS || !readable_span(begin, bytes) {
        return false;
    }
    let mut candidates = Vec::new();
    for index in 1..records {
        let record = begin + index * AMMO_RECORD_SIZE;
        if !readable_span(record, AMMO_RECORD_SIZE) {
            continue;
        }
        let reticle = unsafe { read_i32_at(record + AMMO_RETICLE) }.unwrap_or(0);
        let price = unsafe { read_i32_at(record + AMMO_SHOP_PRICE) }.unwrap_or(0);
        if reticle == 0 || price <= 0 {
            continue;
        }
        let Some(caliber) = (unsafe { read_game_string(record + AMMO_MILIMETERAGE) }) else {
            continue;
        };
        if caliber == label {
            candidates.push(index as i32);
        }
    }
    if candidates.is_empty() {
        log::warn!(
            "hf_events: ammo gift found no priced records labelled `{}`",
            String::from_utf8_lossy(label)
        );
        return false;
    }
    let Some(chosen) = candidates
        .get((state::random_u64() % candidates.len() as u64) as usize)
        .copied()
    else {
        return false;
    };
    // SAFETY: verified image functions for active profile and inventory item grant.
    let get_profile: unsafe extern "C" fn() -> usize =
        unsafe { std::mem::transmute(base + GET_PROFILE_RVA) };
    let profile = unsafe { get_profile() };
    if profile == 0 {
        return false;
    }
    let add_item: unsafe extern "C" fn(usize, i32, i32) =
        unsafe { std::mem::transmute(base + PROFILE_ADD_ITEM_BY_INDEX_RVA) };
    unsafe { add_item(profile, chosen, count as i32) };
    log::info!(
        "hf_events: granted {} shells of table index {chosen} (`{}`) to the profile",
        count,
        String::from_utf8_lossy(label)
    );
    true
}

/// # Safety
/// Called on the game thread; reads/writes `PLAYER_ESCADRA_` only after page checks.
unsafe fn adjust_fleet_parts(base: usize, delta: i32) -> bool {
    let Some(fleet) = (unsafe { read_usize_at(base + PLAYER_ESCADRA_RVA) }) else {
        return false;
    };
    if fleet == 0
        || !readable_span(fleet, ESCADRA_PARTS_SPAN)
        || !writable_span(fleet, ESCADRA_PARTS_SPAN)
    {
        log::warn!("hf_events: fleet parts effect skipped: player fleet is unreadable");
        return false;
    }
    let parts = unsafe { read_f32_at(fleet + ESCADRA_SPARE_PARTS) }.unwrap_or(0.0);
    let updated = (parts + delta as f32).max(0.0);
    if !unsafe { write_f32_at(fleet + ESCADRA_SPARE_PARTS, updated) } {
        return false;
    }
    log::info!("hf_events: fleet spare parts {parts} -> {updated}");
    true
}

/// Scales city repair capacity, landing-pad bonuses, and landed ships' repair bonus.
///
/// # Safety
/// Called on the game thread; every pointer and span is page-checked before read/write.
unsafe fn scale_city_repair(base: usize, location: usize, percent: u32) -> bool {
    if location == 0
        || !readable_span(location, LOCATION_SPAN)
        || !writable_span(location, LOCATION_SPAN)
    {
        log::warn!("hf_events: city repair effect skipped: location {location:#x} is not writable");
        return false;
    }
    let factor = percent as f32 / 100.0;
    let capacity = unsafe { read_f32_at(location + LOCATION_REPAIR_CAPACITY) }.unwrap_or(0.0);
    let _ = unsafe { write_f32_at(location + LOCATION_REPAIR_CAPACITY, capacity * factor) };

    let mut pads = 0_usize;
    if let Some(count) = unsafe { read_i32_at(base + BODY_COUNT_RVA) } {
        let count = (count.max(0) as usize).min(MAX_BODIES);
        let array = base + BODY_ARRAY_RVA;
        if count > 0 && readable_span(array, count * size_of::<usize>()) {
            for slot in 0..count {
                let Some(body) = (unsafe { read_usize_at(array + slot * size_of::<usize>()) })
                else {
                    continue;
                };
                if body == 0
                    || !readable_span(body, BODY_PAD_SPAN)
                    || !writable_span(body, BODY_PAD_SPAN)
                {
                    continue;
                }
                if unsafe { read_i32_at(body + NODE_TYPE) } != Some(2) {
                    continue;
                }
                if unsafe { read_f32_at(body + BODY_LOGIC_F1) }.unwrap_or(0.0) == 0.0 {
                    continue;
                }
                let bonus = unsafe { read_i32_at(body + BODY_LOGIC_I1) }.unwrap_or(0);
                if unsafe { write_i32_at(body + BODY_LOGIC_I1, (bonus as f32 * factor) as i32) } {
                    pads += 1;
                }
            }
        }
    }

    let mut ships = 0_usize;
    if let Some(fleet) = unsafe { read_usize_at(base + PLAYER_ESCADRA_RVA) } {
        if fleet != 0 && readable_span(fleet + FLEET_SHIP_LIST, 8) {
            if let Some(sentinel) = unsafe { read_usize_at(fleet + FLEET_SHIP_LIST) } {
                if sentinel != 0 && readable_span(sentinel, 0x18) {
                    let mut node = unsafe { read_usize_at(sentinel + LIST_NEXT) }.unwrap_or(0);
                    // SAFETY: verified 1.163 `GetPropertyLinkedObject` address.
                    let linked_object: unsafe extern "C" fn(usize) -> usize =
                        unsafe { std::mem::transmute(base + GET_PROPERTY_LINKED_OBJECT_RVA) };
                    for _ in 0..MAX_FLEET_SHIPS {
                        if node == 0 || node == sentinel {
                            break;
                        }
                        if !readable_span(node, 0x18) {
                            break;
                        }
                        let property = unsafe { read_usize_at(node + LIST_DATA) }.unwrap_or(0);
                        if property != 0 && readable_span(property, 0x10) {
                            let creature = unsafe { linked_object(property) };
                            if creature != 0
                                && readable_span(creature, CREATURE_REPAIR_BONUS + 4)
                                && writable_span(creature, CREATURE_REPAIR_BONUS + 4)
                            {
                                let bonus =
                                    unsafe { read_f32_at(creature + CREATURE_REPAIR_BONUS) }
                                        .unwrap_or(1.0);
                                if bonus > 1.0 {
                                    let updated = 1.0 + (bonus - 1.0) * factor;
                                    if unsafe {
                                        write_f32_at(creature + CREATURE_REPAIR_BONUS, updated)
                                    } {
                                        ships += 1;
                                    }
                                }
                            }
                        }
                        node = unsafe { read_usize_at(node + LIST_NEXT) }.unwrap_or(0);
                    }
                }
            }
        }
    }
    log::info!(
        "hf_events: scaled city repair capacity at {location:#x} to {percent}% ({capacity} -> {}), adjusted {pads} landing pads and {ships} ships",
        capacity * factor
    );
    true
}

/// # Safety
/// Called on the game thread; uses `Gui_CreateMessagePanel` with freshly allocated strings.
unsafe fn show_banner(base: usize, key: &[u8]) {
    if key.is_empty() || key.contains(&0) {
        log::warn!("hf_events: banner skipped: empty or invalid dialogue key");
        return;
    }
    let mut key_z = key.to_vec();
    key_z.push(0);
    let mut title = GameString::empty();
    // SAFETY: `Gui_LookupStringByKey` fills caller-provided `EscadraString` out-param.
    let lookup: unsafe extern "C" fn(*mut GameString, *const c_char) -> *mut GameString =
        unsafe { std::mem::transmute(base + LOOKUP_RVA) };
    unsafe {
        lookup(&mut title, key_z.as_ptr() as *const c_char);
    }
    if title.length == 0 {
        if title.max_length > 0xf {
            let tidy: unsafe extern "C" fn(*mut GameString) =
                unsafe { std::mem::transmute(base + STRING_TIDY_RVA) };
            unsafe { tidy(&mut title) };
        }
        log::warn!(
            "hf_events: banner skipped: dialogue key `{}` has no text",
            String::from_utf8_lossy(key)
        );
        return;
    }
    let mut second = GameString::empty();
    let mut third = GameString::empty();
    let mut fourth = GameString::empty();
    // SAFETY: `Gui_CreateMessagePanel` takes ownership of all four game strings and resets them.
    let create_panel: unsafe extern "C" fn(
        *mut GameString,
        *mut GameString,
        *mut GameString,
        *mut GameString,
    ) -> *mut c_void = unsafe { std::mem::transmute(base + GUI_CREATE_MESSAGE_PANEL_RVA) };
    let _ = unsafe { create_panel(&mut title, &mut second, &mut third, &mut fourth) };
    log::info!(
        "hf_events: showed result banner `{}`",
        String::from_utf8_lossy(key)
    );
}

/// # Safety
/// Called on the game thread; restores the saved native pending event key if present.
unsafe fn restore_native_event(base: usize) {
    let Some(native_base) = state::take_active_native_base() else {
        return;
    };
    if native_base.is_empty() {
        log::info!("hf_events: pack event finished; no native city event was selected to resume");
        return;
    }
    let pending = base + PENDING_EVENT_RVA;
    // SAFETY: `PENDING_EVENT` is a game-owned `EscadraString` global written via `CopyString`.
    if unsafe { write_game_string(base, pending, native_base.as_bytes()) } {
        log::info!("hf_events: queued native city event `{native_base}` after the pack event");
    } else {
        log::warn!("hf_events: could not restore pending native event `{native_base}`");
    }
}

/// Handles pack action tokens from `Dialog_ExecuteChoiceActions`. Every token is page-checked
/// and validated before dispatch; arithmetic divisions guard divisor range (M6).
///
/// # Safety
/// Called on the game thread from the `Dialog_ExecuteChoiceActions` detour; `actions` points to
/// the game-owned action string (only read, never mutated or freed).
pub unsafe fn handle_action_tokens(base: usize, actions: usize) {
    let Some(action_bytes) = (unsafe { super::memory::read_game_string(actions) }) else {
        return;
    };
    let current_location =
        unsafe { read_usize_at(base + state::CURRENT_LOCATION_RVA) }.unwrap_or(0);
    for token in action_bytes.split(|byte| *byte == b'|') {
        if token == NO_REFUEL_TOKEN {
            if current_location != 0 {
                unsafe { deny_refuel_at(current_location) };
            } else {
                log::warn!("hf_events: no_refuel action ran with no current city");
            }
        } else if let Some(key) = token.strip_prefix(BANNER_TOKEN_PREFIX) {
            unsafe { show_banner(base, key) };
        } else if token == CONTINUE_NATIVE_TOKEN {
            unsafe { restore_native_event(base) };
        } else if let Some(value) = token.strip_prefix(CITY_FUEL_TOKEN_PREFIX) {
            match parse_u32(value) {
                Some(tonnes) if current_location != 0 => {
                    unsafe { set_city_fuel(current_location, tonnes) };
                }
                _ => log::warn!("hf_events: invalid city_fuel action token"),
            }
        } else if let Some(value) = token.strip_prefix(CITY_AMMO_SET_PREFIX) {
            match parse_u32(value).and_then(|target| i32::try_from(target).ok()) {
                Some(target) if current_location != 0 => {
                    unsafe {
                        change_city_ammo(base, current_location, AmmoStockChange::Set(target))
                    };
                }
                _ => log::warn!("hf_events: invalid or out-of-range city_ammo action token"),
            }
        } else if let Some(value) = token.strip_prefix(CITY_AMMO_DIV_PREFIX) {
            match parse_u32(value).and_then(AmmoStockChange::divide) {
                Some(change) if current_location != 0 => {
                    unsafe { change_city_ammo(base, current_location, change) };
                }
                _ => log::warn!(
                    "hf_events: invalid city_ammo divide token (divisor must be 1..=i32::MAX)"
                ),
            }
        } else if let Some(value) = token.strip_prefix(CITY_REPAIR_SCALE_PREFIX) {
            match parse_u32(value) {
                Some(percent) if current_location != 0 => {
                    unsafe { scale_city_repair(base, current_location, percent) };
                }
                _ => log::warn!("hf_events: invalid city_repair_scale action token"),
            }
        } else if let Some(value) = token.strip_prefix(FLEET_PARTS_PREFIX) {
            match parse_i32(value) {
                Some(delta) => {
                    unsafe { adjust_fleet_parts(base, delta) };
                }
                None => log::warn!("hf_events: invalid fleet_parts action token"),
            }
        } else if let Some(value) = token.strip_prefix(AMMO_GIFT_PREFIX) {
            let Some(colon) = value.iter().position(|byte| *byte == b':') else {
                log::warn!("hf_events: invalid ammo_gift action token");
                continue;
            };
            let label = &value[..colon];
            let count = &value[colon + 1..];
            match parse_u32(count) {
                Some(count) => {
                    unsafe { grant_random_ammo(base, label, count) };
                }
                None => log::warn!("hf_events: invalid ammo_gift count"),
            }
        }
    }
}
