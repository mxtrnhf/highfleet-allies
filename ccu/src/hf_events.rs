//! Client for the hf_events runtime API (`hf_events_v3` preferred, then `hf_events_v2`, then
//! `hf_events_v1` fallback for `schedule_city_event`).
//!
//! hf_events owns the staged event packs, dialogue rows and native dialogue display; CCU only
//! resolves the export lazily and asks it to schedule the 1000-shell retaliation trigger or show
//! the city-under-bombardment Pyotr notice. `hf_events_v3` is validated by its `abi_version` and
//! `struct_size` header through raw scalar reads before reading function pointers; `hf_events_v2`
//! and `hf_events_v1` keep their unchanged 24-byte and 16-byte layouts.

use std::{
    ffi::{c_char, CStr},
    mem::size_of,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

use hf_mod_support::{memory::readable_span, standalone};

const HF_EVENTS_ABI_V3: u32 = 3;

/// Additive `hf_events_v3` headered table (contract published on the shared audit blackboard).
/// `clear_scheduled_events` is part of the ABI layout but intentionally unused by CCU because it
/// would clear every mod's armed events, not only CCU's.
#[repr(C)]
#[derive(Clone, Copy)]
struct EventsApiV3 {
    abi_version: u32,
    struct_size: u32,
    _apply_city_effect: unsafe extern "C" fn(usize, *const c_char) -> u8,
    schedule_city_event: unsafe extern "C" fn(usize, *const c_char) -> u8,
    show_event: unsafe extern "C" fn(*const c_char) -> u8,
    _clear_scheduled_events: unsafe extern "C" fn(),
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventsApi {
    _apply_city_effect: unsafe extern "C" fn(usize, *const c_char) -> u8,
    schedule_city_event: unsafe extern "C" fn(usize, *const c_char) -> u8,
    show_event: unsafe extern "C" fn(*const c_char) -> u8,
}

/// Legacy `hf_events_v1` table: same leading `_apply_city_effect` / `schedule_city_event` slots,
/// no `show_event` slot.
#[repr(C)]
#[derive(Clone, Copy)]
struct EventsApiV1 {
    _apply_city_effect: unsafe extern "C" fn(usize, *const c_char) -> u8,
    schedule_city_event: unsafe extern "C" fn(usize, *const c_char) -> u8,
}

const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<EventsApiV1>() == 16);
    assert!(offset_of!(EventsApiV1, schedule_city_event) == 8);
    assert!(size_of::<EventsApi>() == 24);
    assert!(offset_of!(EventsApi, schedule_city_event) == 8);
    assert!(offset_of!(EventsApi, show_event) == 16);
    assert!(size_of::<EventsApiV3>() == 40);
    assert!(offset_of!(EventsApiV3, abi_version) == 0);
    assert!(offset_of!(EventsApiV3, struct_size) == 4);
    assert!(offset_of!(EventsApiV3, schedule_city_event) == 16);
    assert!(offset_of!(EventsApiV3, show_event) == 24);
    assert!(offset_of!(EventsApiV3, _clear_scheduled_events) == 32);
};

#[derive(Clone, Copy)]
enum EventsClient {
    V3(EventsApiV3),
    V2(EventsApi),
    V1(EventsApiV1),
}

static API: Mutex<Option<EventsClient>> = Mutex::new(None);
/// Negative cache for a missing `hf_events` DLL/exports so event calls never repeatedly enumerate
/// process modules once `hf_events` is absent.
static API_MISSING: AtomicBool = AtomicBool::new(false);
static WARNED_NO_SHOW_EVENT: AtomicBool = AtomicBool::new(false);

fn cached_client() -> Option<EventsClient> {
    let slot = API
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot
}

/// Copies a plain `Copy` C table of function pointers from `get()` after checking readability of
/// the table span, without creating a long-lived reference into the other DLL.
unsafe fn read_table<T: Copy>(address: usize, export_name: &str) -> Option<T> {
    let get: extern "C" fn() -> *const T = std::mem::transmute(address);
    // SAFETY: only hf_events exports these versioned symbols, and Modloader keeps participant
    // DLLs loaded. `get()` itself is an extern "C" export that returns its static table pointer.
    let pointer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| get())).ok()?;
    if pointer.is_null() || !readable_span(pointer as usize, size_of::<T>()) {
        log::warn!("CCU: {export_name} returned a null or unreadable table");
        return None;
    }
    // SAFETY: `T` is a `Copy` struct of function pointers (no Drop/ownership); `size_of::<T>()`
    // bytes are readable. `read_unaligned` does not assume alignment of the foreign pointer.
    Some(pointer.read_unaligned())
}

/// Resolves and validates the `hf_events_v3` headered table via raw header reads before reading
/// any function pointer or forming a reference.
unsafe fn read_v3_table(address: usize) -> Option<EventsApiV3> {
    let get: extern "C" fn() -> *const EventsApiV3 = std::mem::transmute(address);
    let pointer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| get())).ok()?;
    if pointer.is_null() || !readable_span(pointer as usize, 8) {
        log::warn!("CCU: hf_events_v3 returned a null or unreadable header");
        return None;
    }
    let base = pointer as usize as *const u8;
    // SAFETY: 8-byte header span is readable; raw unaligned u32 reads only (no reference formed).
    let abi_version = base.cast::<u32>().read_unaligned();
    let struct_size = base.add(4).cast::<u32>().read_unaligned();
    if abi_version != HF_EVENTS_ABI_V3
        || struct_size < size_of::<EventsApiV3>() as u32
        || !readable_span(pointer as usize, size_of::<EventsApiV3>())
    {
        log::warn!(
            "CCU: incompatible hf_events_v3 table (abi_version={abi_version}, struct_size={struct_size}); falling back to v2/v1"
        );
        return None;
    }
    // SAFETY: full table span is readable and version/size match; copy plain Copy table by value
    // with `read_unaligned` since page readability alone does not prove Rust alignment.
    Some(pointer.read_unaligned())
}

fn client() -> Option<EventsClient> {
    if let Some(client) = cached_client() {
        return Some(client);
    }
    if API_MISSING.load(Ordering::Relaxed) {
        return None;
    }
    // SAFETY: called on the game thread during campaign map gameplay, after Modloader has
    // serially initialized all mod DLLs.
    let found = unsafe {
        let v3 = standalone::find_export(c"hf_events_v3")
            .and_then(|address| read_v3_table(address))
            .map(EventsClient::V3);
        if v3.is_some() {
            v3
        } else if let Some(address) = standalone::find_export(c"hf_events_v2") {
            read_table::<EventsApi>(address, "hf_events_v2").map(EventsClient::V2)
        } else if let Some(address) = standalone::find_export(c"hf_events_v1") {
            read_table::<EventsApiV1>(address, "hf_events_v1").map(EventsClient::V1)
        } else {
            None
        }
    };
    match found {
        Some(client) => {
            if matches!(client, EventsClient::V1(_)) {
                log::warn!(
                    "CCU: hf_events exports only hf_events_v1; schedule_city_event uses the v1 table and show_event is unavailable"
                );
            }
            let mut slot = API
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *slot = Some(client);
            Some(client)
        }
        None => {
            API_MISSING.store(true, Ordering::Relaxed);
            log::info!(
                "CCU: hf_events runtime exports not found; CCU event calls disabled for this session"
            );
            None
        }
    }
}

/// Arms one random staged pack event with `trigger` for the next city arrival at `location`.
///
/// # Safety
/// Call on the game thread with `location` a live game-owned Location that remains alive for
/// this call.
pub(crate) unsafe fn schedule_city_event(location: usize, trigger: &CStr) -> bool {
    match client() {
        Some(EventsClient::V3(api)) => (api.schedule_city_event)(location, trigger.as_ptr()) != 0,
        Some(EventsClient::V2(api)) => (api.schedule_city_event)(location, trigger.as_ptr()) != 0,
        Some(EventsClient::V1(api)) => (api.schedule_city_event)(location, trigger.as_ptr()) != 0,
        None => false,
    }
}

/// Shows one staged pack event immediately on the live campaign map.
///
/// # Safety
/// Call on the game thread while the campaign map is ready and no other modal dialogue is open.
pub(crate) unsafe fn show_event(event: &CStr) -> bool {
    match client() {
        Some(EventsClient::V3(api)) => (api.show_event)(event.as_ptr()) != 0,
        Some(EventsClient::V2(api)) => (api.show_event)(event.as_ptr()) != 0,
        Some(EventsClient::V1(_)) => {
            if !WARNED_NO_SHOW_EVENT.swap(true, Ordering::Relaxed) {
                log::warn!(
                    "CCU: hf_events v1 has no show_event; event `{}` skipped",
                    event.to_string_lossy()
                );
            }
            false
        }
        None => false,
    }
}
