//! Versioned C ABI exports (`hf_events_v1`, `hf_events_v2`, `hf_events_v3`).
//!
//! `hf_events_v1` (16 bytes) and `hf_events_v2` (24 bytes) layouts are frozen for existing
//! consumers (including CCU's hand-mirrored v2 struct). `hf_events_v3` is an additive contract
//! with an explicit `abi_version` (`3`) and `struct_size` header followed by the same first
//! three function pointers as v2, plus `clear_scheduled_events`.
//!
//! Every function pointer catches panics and returns `0` on panic so Rust never unwinds across
//! a DLL boundary. Exports return null while `hf_events` is disabled or before the game image
//! is verified (`GAME_BASE == 0`).

use std::ffi::c_char;
use std::mem::{offset_of, size_of};
use std::panic::{catch_unwind, AssertUnwindSafe};

use super::{actions, game_base, state};

pub const EVENTS_API_ABI_VERSION_V3: u32 = 3;

/// Original v1 ABI kept intact for existing consumers.
#[repr(C)]
pub struct EventsApiV1 {
    pub apply_city_effect: unsafe extern "C" fn(location: usize, effect: *const c_char) -> u8,
    pub schedule_city_event: unsafe extern "C" fn(location: usize, trigger: *const c_char) -> u8,
}

/// v2 C ABI (`hf_events_v2`). Field order and types are unchanged from 0.11.x.
#[repr(C)]
pub struct EventsApi {
    /// Apply one city denial effect to a live `Location` on the game thread.
    /// `effect` is a NUL-terminated ASCII effect name (`no_refuel`, `no_shipworks`,
    /// `no_supplies`, `no_repair`).
    /// Returns 1 when applied, 0 when the location/effect is unknown or the game is not ready.
    pub apply_city_effect: unsafe extern "C" fn(location: usize, effect: *const c_char) -> u8,
    /// Arm the next city-arrival event at `location` with one random staged pack event whose
    /// `on:` trigger matches `trigger`. Returns 1 when an event was armed.
    pub schedule_city_event: unsafe extern "C" fn(location: usize, trigger: *const c_char) -> u8,
    /// Open one staged pack event immediately on the live campaign map.
    pub show_event: unsafe extern "C" fn(event_name: *const c_char) -> u8,
}

/// Additive, size- and version-checked v3 API (`hf_events_v3`).
#[repr(C)]
pub struct EventsApiV3 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub apply_city_effect: unsafe extern "C" fn(location: usize, effect: *const c_char) -> u8,
    pub schedule_city_event: unsafe extern "C" fn(location: usize, trigger: *const c_char) -> u8,
    pub show_event: unsafe extern "C" fn(event_name: *const c_char) -> u8,
    pub clear_scheduled_events: unsafe extern "C" fn(),
}

const _: () = assert!(size_of::<EventsApiV1>() == 16);
const _: () = assert!(offset_of!(EventsApiV1, apply_city_effect) == 0);
const _: () = assert!(offset_of!(EventsApiV1, schedule_city_event) == 8);
const _: () = assert!(size_of::<EventsApi>() == 24);
const _: () = assert!(offset_of!(EventsApi, apply_city_effect) == 0);
const _: () = assert!(offset_of!(EventsApi, schedule_city_event) == 8);
const _: () = assert!(offset_of!(EventsApi, show_event) == 16);
const _: () = assert!(offset_of!(EventsApiV3, abi_version) == 0);
const _: () = assert!(offset_of!(EventsApiV3, struct_size) == 4);
const _: () = assert!(offset_of!(EventsApiV3, apply_city_effect) == 8);
const _: () = assert!(offset_of!(EventsApiV3, schedule_city_event) == 16);
const _: () = assert!(offset_of!(EventsApiV3, show_event) == 24);
const _: () = assert!(offset_of!(EventsApiV3, clear_scheduled_events) == 32);
const _: () = assert!(size_of::<EventsApiV3>() == 40);

unsafe extern "C" fn apply_city_effect(location: usize, effect: *const c_char) -> u8 {
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        actions::apply_city_effect_inner(location, effect)
    })) {
        Ok(result) => result,
        Err(_) => {
            log::error!("hf_events: caught a panic while applying a city effect");
            0
        }
    }
}

unsafe extern "C" fn schedule_city_event(location: usize, trigger: *const c_char) -> u8 {
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        state::schedule_city_event_inner(location, trigger)
    })) {
        Ok(result) => result,
        Err(_) => {
            log::error!("hf_events: caught a panic while scheduling a city event");
            0
        }
    }
}

unsafe extern "C" fn show_event(event_name: *const c_char) -> u8 {
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        state::show_event_inner(event_name)
    })) {
        Ok(result) => result,
        Err(_) => {
            log::error!("hf_events: caught a panic while showing an event");
            0
        }
    }
}

unsafe extern "C" fn clear_scheduled_events() {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        state::clear_event_state("clear_scheduled_events API call");
    }));
}

static EVENTS_API_V1: EventsApiV1 = EventsApiV1 {
    apply_city_effect,
    schedule_city_event,
};
static EVENTS_API: EventsApi = EventsApi {
    apply_city_effect,
    schedule_city_event,
    show_event,
};
static EVENTS_API_V3: EventsApiV3 = EventsApiV3 {
    abi_version: EVENTS_API_ABI_VERSION_V3,
    struct_size: size_of::<EventsApiV3>() as u32,
    apply_city_effect,
    schedule_city_event,
    show_event,
    clear_scheduled_events,
};

/// Original two-field runtime export. Returns null while `hf_events` is disabled.
#[no_mangle]
pub extern "C" fn hf_events_v1() -> *const EventsApiV1 {
    if game_base() == 0 {
        std::ptr::null()
    } else {
        &EVENTS_API_V1
    }
}

/// v2 three-field runtime export (unchanged layout). Returns null while disabled.
#[no_mangle]
pub extern "C" fn hf_events_v2() -> *const EventsApi {
    if game_base() == 0 {
        std::ptr::null()
    } else {
        &EVENTS_API
    }
}

/// Size- and version-checked v3 runtime export. Returns null while disabled.
#[no_mangle]
pub extern "C" fn hf_events_v3() -> *const EventsApiV3 {
    if game_base() == 0 {
        std::ptr::null()
    } else {
        &EVENTS_API_V3
    }
}
