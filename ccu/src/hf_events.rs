//! Client for the hf_events runtime API (`hf_events_v2`).
//!
//! hf_events owns the staged event packs, dialogue rows and native dialogue display; CCU only
//! resolves the export lazily and asks it to schedule the 1000-shell retaliation trigger or show
//! the city-under-bombardment Pyotr notice.

use std::{
    ffi::{c_char, CStr},
    sync::Mutex,
};

use hf_mod_support::standalone;

#[repr(C)]
struct EventsApi {
    _apply_city_effect: unsafe extern "C" fn(usize, *const c_char) -> u8,
    schedule_city_event: unsafe extern "C" fn(usize, *const c_char) -> u8,
    show_event: unsafe extern "C" fn(*const c_char) -> u8,
}

static API: Mutex<Option<&'static EventsApi>> = Mutex::new(None);

fn api() -> Option<&'static EventsApi> {
    if let Ok(slot) = API.try_lock() {
        if let Some(api) = *slot {
            return Some(api);
        }
    }
    let address = unsafe { standalone::find_export(c"hf_events_v2") }?;
    let get: extern "C" fn() -> *const EventsApi = unsafe { std::mem::transmute(address) };
    // SAFETY: only hf_events exports this symbol, and Modloader keeps participant DLLs loaded.
    let api = unsafe { get().as_ref() }?;
    if let Ok(mut slot) = API.lock() {
        *slot = Some(api);
    }
    Some(api)
}

/// Arms one random staged pack event with `trigger` for the next city arrival at `location`.
///
/// # Safety
/// Call on the game thread with `location` a live game-owned Location that remains alive for
/// this call.
pub(crate) unsafe fn schedule_city_event(location: usize, trigger: &CStr) -> bool {
    let Some(api) = api() else {
        log::warn!(
            "CCU: hf_events runtime is unavailable; city event `{}` skipped",
            trigger.to_string_lossy()
        );
        return false;
    };
    (api.schedule_city_event)(location, trigger.as_ptr()) != 0
}

/// Shows one staged pack event immediately on the live campaign map.
///
/// # Safety
/// Call on the game thread while the campaign map is ready and no other modal dialogue is open.
pub(crate) unsafe fn show_event(event: &CStr) -> bool {
    let Some(api) = api() else {
        log::warn!(
            "CCU: hf_events runtime is unavailable; event `{}` skipped",
            event.to_string_lossy()
        );
        return false;
    };
    (api.show_event)(event.as_ptr()) != 0
}
