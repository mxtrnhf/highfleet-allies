//! Client for the hf_events runtime API (`hf_events_v1`).
//!
//! hf_events owns the native city-effect implementation and exports a versioned table; CCU only
//! resolves the export lazily and asks it to apply an effect to the shelled city's live Location.

use std::{
    ffi::{c_char, CStr},
    sync::Mutex,
};

use hf_mod_support::standalone;

#[repr(C)]
struct EventsApi {
    apply_city_effect: unsafe extern "C" fn(usize, *const c_char) -> u8,
}

static API: Mutex<Option<&'static EventsApi>> = Mutex::new(None);

fn api() -> Option<&'static EventsApi> {
    if let Ok(slot) = API.try_lock() {
        if let Some(api) = *slot {
            return Some(api);
        }
    }
    let address = unsafe { standalone::find_export(c"hf_events_v1") }?;
    let get: extern "C" fn() -> *const EventsApi = unsafe { std::mem::transmute(address) };
    // SAFETY: only hf_events exports this symbol, and Modloader keeps participant DLLs loaded.
    let api = unsafe { get().as_ref() }?;
    if let Ok(mut slot) = API.lock() {
        *slot = Some(api);
    }
    Some(api)
}

/// Applies one native city effect through hf_events to a live Location.
///
/// # Safety
/// Call on the game thread with `location` a live game-owned Location that remains alive for
/// this call.
pub(crate) unsafe fn apply_city_effect(location: usize, effect: &CStr) -> bool {
    let Some(api) = api() else {
        log::warn!(
            "CCU: hf_events runtime is unavailable; city effect `{}` skipped",
            effect.to_string_lossy()
        );
        return false;
    };
    (api.apply_city_effect)(location, effect.as_ptr()) != 0
}
