//! Armed/active city event state, campaign reset handling, `city_arrival` rolling, and the
//! dev `test_event` hotkey / hot-reload trigger.
//!
//! Hardening (`H2`): armed events record `(location, node_id, city_name)` — `location` is the
//! `Location*`, `node_id` is `Node.m_id` (`Location+0x78`, i64), and `city_name` is the city
//! `Node.name` (`Location+0xc8`, verified by `Profile_FindLocationByName` `0x140292ce0`). An
//! armed event fires only when the current city's pointer AND identity both match, and the
//! queue is cleared on campaign load (`Profile_Load`), new campaign / profile reset
//! (`Profile_ResetForNewGame`), active-profile slot pointer change, or explicit API reset.

use std::ffi::c_char;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::compiler::CompiledEventMeta;

use super::hooks::{
    active_language_code, mount_pack_media, mount_single_pack_media, register_borrowed_rows,
};
use super::memory::{
    read_game_string, read_i64_at, read_u8_at, read_usize_at, readable_span, write_game_string,
    GameString,
};
use super::{game_base, game_dir, read_cstr_bounded, with_dev_config};

pub(super) const CURRENT_LOCATION_RVA: usize = 0x03a1_1940;
const LOCATION_NODE_ID: usize = 0x78;
const LOCATION_CITY_NAME: usize = 0xc8;
const LOCATION_IDENTITY_SPAN: usize = 0x2a8;
const DIALOG_FORM_STRINGS_RVA: usize = 0x00a_1c70;
/// `hourCount_` campaign hour clock (`double`, `0x143a119c8`).
const CAMPAIGN_HOUR_CLOCK_RVA: usize = 0x03a1_19c8;
/// `ProfileListStart` `CVec<Profile*>` `{ begin, end }` (`0x147fc68b8`).
const PROFILE_LIST_BEGIN_RVA: usize = 0x03fc_68b8;
const PROFILE_LIST_MAX_SLOTS: usize = 64;

// Map-readiness globals verified in Ghidra 1.163 (shared with CCU `map_ready`).
const IS_IN_CAMPAIGN_RVA: usize = 0x03fc_6fd0;
const MAP_DIALOGUE_RVA: usize = 0x03fc_6fd2;
const IS_IN_COMBAT_RVA: usize = 0x03fc_6fb7;
const MAP_DETACH_RVA: usize = 0x03fc_6fd6;
const SCENE_LOAD_PENDING_RVA: usize = 0x03a1_1902;

const MAX_TRIGGER_BYTES: usize = 128;
const MAX_EVENT_NAME_BYTES: usize = 256;
const MAX_CITY_NAME_BYTES: usize = 256;
const DEV_PROFILE_CHECK_INTERVAL: usize = 120;

struct ArmedEvent {
    location: usize,
    node_id: i64,
    city_name: Vec<u8>,
    trigger: String,
    base_key: String,
    root_key: String,
    event_name: String,
}

struct ActiveOverride {
    native_base: String,
}

struct EventRuntime {
    armed: Vec<ArmedEvent>,
    active: Option<ActiveOverride>,
    /// Guards `city_arrival` auto-roll against firing twice on the same landing pass
    /// (`(location, hour_clock_bits)`).
    last_auto_roll: Option<(usize, u64)>,
    campaign_profile: usize,
}

static EVENT_RUNTIME: Mutex<EventRuntime> = Mutex::new(EventRuntime {
    armed: Vec::new(),
    active: None,
    last_auto_roll: None,
    campaign_profile: 0,
});
static EVENT_META: OnceLock<Vec<CompiledEventMeta>> = OnceLock::new();
static RANDOM_COUNTER: AtomicU64 = AtomicU64::new(1);

static HOTKEY_DOWN: AtomicBool = AtomicBool::new(false);
static DEV_TICK_COUNT: AtomicUsize = AtomicUsize::new(0);

fn event_runtime() -> MutexGuard<'static, EventRuntime> {
    EVENT_RUNTIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn set_event_meta(events: Vec<CompiledEventMeta>) -> bool {
    EVENT_META.set(events).is_ok()
}

pub fn random_u64() -> u64 {
    let counter = RANDOM_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let mut value = nanos ^ counter.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    value ^= value >> 12;
    value ^= value << 25;
    value ^= value >> 27;
    value.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

/// Reads `(Node.m_id, Node.name)` from a candidate `Location*` without owning game memory.
///
/// # Safety
/// Page-checks the full `Location` identity span and string buffer before reading.
unsafe fn location_identity(location: usize) -> Option<(i64, Vec<u8>)> {
    if location == 0 || !readable_span(location, LOCATION_IDENTITY_SPAN) {
        return None;
    }
    let node_id = unsafe { read_i64_at(location + LOCATION_NODE_ID) }?;
    let city_name = unsafe { read_game_string(location + LOCATION_CITY_NAME) }?;
    if city_name.is_empty() || city_name.len() > MAX_CITY_NAME_BYTES {
        return None;
    }
    Some((node_id, city_name))
}

/// Reads `ProfileListStart[0]` via scalar page-checked loads (never calls `Get_Profile_`, which
/// allocates and frees a temporary vector on every call).
///
/// # Safety
/// Only reads validated global spans.
unsafe fn current_profile_slot_ptr(base: usize) -> usize {
    let begin = unsafe { read_usize_at(base + PROFILE_LIST_BEGIN_RVA) }.unwrap_or(0);
    let end = unsafe { read_usize_at(base + PROFILE_LIST_BEGIN_RVA + 8) }.unwrap_or(0);
    if begin == 0 || end <= begin {
        return 0;
    }
    let bytes = end - begin;
    if bytes % size_of::<usize>() != 0 || bytes / size_of::<usize>() > PROFILE_LIST_MAX_SLOTS {
        return 0;
    }
    if !readable_span(begin, bytes) {
        return 0;
    }
    unsafe { read_usize_at(begin) }.unwrap_or(0)
}

fn check_profile_change(base: usize) {
    // SAFETY: scalar page-checked reads of global profile vector header and slot 0.
    let profile = unsafe { current_profile_slot_ptr(base) };
    if profile == 0 {
        return;
    }
    let mut runtime = event_runtime();
    if runtime.campaign_profile != 0 && runtime.campaign_profile != profile {
        drop(runtime);
        clear_event_state("active profile pointer changed");
        event_runtime().campaign_profile = profile;
        return;
    }
    runtime.campaign_profile = profile;
}

/// Clears all armed city events and the stored native-event resume override. Touches only
/// Rust-owned `Mutex` state — safe to call from any thread, never calls game functions.
pub(super) fn clear_event_state(reason: &str) {
    let mut runtime = event_runtime();
    let armed_count = runtime.armed.len();
    let had_active = runtime.active.is_some();
    runtime.armed.clear();
    runtime.active = None;
    runtime.last_auto_roll = None;
    if armed_count > 0 || had_active {
        log::info!(
            "hf_events: cleared {armed_count} armed event(s) and active override ({reason})"
        );
    }
}

pub(super) fn take_active_native_base() -> Option<String> {
    event_runtime()
        .active
        .take()
        .map(|active| active.native_base)
}

fn trigger_matches(event_trigger: &str, requested: &str) -> bool {
    if event_trigger == requested {
        return true;
    }
    // Bare caller trigger `"foo"` matches namespaced pack trigger `"ns:foo"` (including the
    // `"custom:foo"` form produced by `on: custom("foo")`).
    if !requested.contains(':') {
        if let Some((_, bare)) = event_trigger.split_once(':') {
            return bare == requested;
        }
    }
    false
}

fn pick_weighted<'a>(
    candidates: &[&'a CompiledEventMeta],
    allow_zero_weight: bool,
) -> Option<&'a CompiledEventMeta> {
    if candidates.is_empty() {
        return None;
    }
    let weights: Vec<u64> = candidates
        .iter()
        .map(|event| {
            if allow_zero_weight {
                u64::from(event.weight.max(1))
            } else {
                u64::from(event.weight)
            }
        })
        .collect();
    let total_weight: u64 = weights.iter().sum();
    if total_weight == 0 {
        return None;
    }
    let mut roll = random_u64() % total_weight;
    for (event, weight) in candidates.iter().zip(weights) {
        if roll < weight {
            return Some(*event);
        }
        roll -= weight;
    }
    candidates.last().copied()
}

/// Writes the pack event's base key into `PENDING_EVENT` (native display appends `_1`) and
/// stores the previous pending event key for `continue_native_event`.
///
/// # Safety
/// Called on the game thread; `pending` is the `PENDING_EVENT` game global `EscadraString`.
unsafe fn swap_pending_to_pack(base: usize, pending: usize, base_key: &str) -> bool {
    // SAFETY: `pending` points at the game global pending event string (page-checked inside).
    let native_bytes = unsafe { read_game_string(pending) }.unwrap_or_default();
    if unsafe { write_game_string(base, pending, base_key.as_bytes()) } {
        let native_base = String::from_utf8_lossy(&native_bytes).into_owned();
        event_runtime().active = Some(ActiveOverride { native_base });
        true
    } else {
        false
    }
}

/// Runs on the game thread before the `PENDING_EVENT == "EVENT_DISASTER"` comparison.
/// Priority: (1) armed external `schedule_city_event` entry matching this exact city identity,
/// (2) weighted `on: city_arrival` pool roll.
///
/// # Safety
/// Called on the game thread from the city-event comparison bridge; only page-checked reads
/// and `write_game_string` (`CopyString`) on `pending` are performed.
pub unsafe fn try_select_pack_arrival(base: usize, pending: usize) {
    check_profile_change(base);
    let location = unsafe { read_usize_at(base + CURRENT_LOCATION_RVA) }.unwrap_or(0);
    if location == 0 {
        return;
    }
    let identity = unsafe { location_identity(location) };

    let selected_armed = {
        let mut runtime = event_runtime();
        let position = match &identity {
            Some((node_id, city_name)) => runtime.armed.iter().position(|event| {
                event.location == location
                    && event.node_id == *node_id
                    && event.city_name.as_slice() == city_name.as_slice()
            }),
            None => None,
        };
        position.map(|index| runtime.armed.remove(index))
    };

    if let Some(event) = selected_armed {
        if unsafe { swap_pending_to_pack(base, pending, &event.base_key) } {
            log::info!(
                "hf_events: armed city event `{}` (`{}`) selected at {location:#x} (node {}, city `{}`); native pending event saved",
                event.event_name,
                event.root_key,
                event.node_id,
                String::from_utf8_lossy(&event.city_name)
            );
            unsafe { mount_pack_media(base) };
        } else {
            log::warn!(
                "hf_events: could not replace pending city event with `{}`; keeping native event",
                event.event_name
            );
            event_runtime().armed.push(event);
        }
        return;
    }

    // Automatic `on: city_arrival` pool roll (E3): requires verified city identity and respects
    // `weight: 0` as opt-out of automatic rolling.
    let Some(identity) = &identity else {
        log::warn!("hf_events: city arrival skipped: current Location identity unreadable");
        return;
    };
    let Some(events) = EVENT_META.get() else {
        return;
    };
    let pool: Vec<&CompiledEventMeta> = events
        .iter()
        .filter(|event| event.trigger == "city_arrival" && event.weight > 0)
        .collect();
    if pool.is_empty() {
        return;
    }
    let Some(chosen) = pick_weighted(&pool, false) else {
        return;
    };
    let hour_bits = unsafe { read_usize_at(base + CAMPAIGN_HOUR_CLOCK_RVA) }.unwrap_or(0) as u64;
    {
        let mut runtime = event_runtime();
        if runtime.last_auto_roll == Some((location, hour_bits)) {
            return;
        }
        runtime.last_auto_roll = Some((location, hour_bits));
    }
    if unsafe { swap_pending_to_pack(base, pending, &chosen.base_key) } {
        log::info!(
            "hf_events: city_arrival event `{}.{}` (`{}`) drawn at {location:#x} (city `{}`)",
            chosen.namespace,
            chosen.name,
            chosen.root_key,
            String::from_utf8_lossy(&identity.1)
        );
        unsafe { mount_pack_media(base) };
    } else {
        event_runtime().last_auto_roll = None;
    }
}

fn valid_trigger_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_TRIGGER_BYTES
        && text.trim() == text
        && text.bytes().all(|b| b.is_ascii_graphic())
}

/// # Safety
/// Called on the game thread; `location` must be a live `Location*` and `trigger` a readable
/// NUL-terminated ASCII trigger string. Strings are read with bounded page-checked reads.
pub unsafe fn schedule_city_event_inner(location: usize, trigger: *const c_char) -> u8 {
    let base = game_base();
    if base == 0 || location == 0 || trigger.is_null() {
        return 0;
    }
    let Some(trigger_bytes) = (unsafe { read_cstr_bounded(trigger, MAX_TRIGGER_BYTES + 1) }) else {
        log::warn!("hf_events: cannot schedule city event: trigger string unreadable or too long");
        return 0;
    };
    let Ok(trigger_name) = std::str::from_utf8(&trigger_bytes) else {
        log::warn!("hf_events: cannot schedule city event: trigger is not valid UTF-8");
        return 0;
    };
    if !valid_trigger_text(trigger_name) {
        log::warn!(
            "hf_events: cannot schedule city event: invalid trigger string `{trigger_name}`"
        );
        return 0;
    }
    // SAFETY: page-checked `Location` identity read.
    let Some((node_id, city_name)) = (unsafe { location_identity(location) }) else {
        log::warn!(
            "hf_events: cannot schedule city event `{trigger_name}`: location {location:#x} identity is unreadable"
        );
        return 0;
    };
    check_profile_change(base);

    let Some(events) = EVENT_META.get() else {
        log::warn!("hf_events: cannot schedule city event `{trigger_name}`: no staged events");
        return 0;
    };
    let candidates: Vec<&CompiledEventMeta> = events
        .iter()
        .filter(|event| trigger_matches(&event.trigger, trigger_name))
        .collect();
    if candidates.is_empty() {
        log::warn!("hf_events: no staged event has trigger `{trigger_name}`");
        return 0;
    }
    let Some(chosen) = pick_weighted(&candidates, true) else {
        log::warn!("hf_events: no eligible event for trigger `{trigger_name}`");
        return 0;
    };
    let event = ArmedEvent {
        location,
        node_id,
        city_name: city_name.clone(),
        trigger: trigger_name.to_owned(),
        base_key: chosen.base_key.clone(),
        root_key: chosen.root_key.clone(),
        event_name: format!("{}.{}", chosen.namespace, chosen.name),
    };
    {
        let mut runtime = event_runtime();
        runtime.armed.retain(|armed| {
            let same_city = (armed.location == location && armed.node_id == node_id)
                || (armed.node_id == node_id && armed.city_name == city_name);
            !(same_city && armed.trigger == trigger_name)
        });
        runtime.armed.push(event);
    }
    log::info!(
        "hf_events: scheduled `{}.{}` (`{}`) for city `{}` at {location:#x} (node {node_id}) on trigger `{trigger_name}`",
        chosen.namespace,
        chosen.name,
        chosen.root_key,
        String::from_utf8_lossy(&city_name)
    );
    1
}

/// Opens a root dialogue key via `Dialog_FormStrings` on the game thread.
///
/// # Safety
/// Caller must ensure the campaign map is ready and no other modal dialogue owns it.
unsafe fn show_root_key(base: usize, root_key: &str) -> bool {
    // `CopyString` gives `Dialog_FormStrings` the owning string layout it consumes and tidies.
    let mut key = GameString::empty();
    if !unsafe {
        write_game_string(
            base,
            &mut key as *mut GameString as usize,
            root_key.as_bytes(),
        )
    } {
        log::warn!("hf_events: could not allocate dialogue key `{root_key}`");
        return false;
    }
    unsafe { mount_pack_media(base) };
    // SAFETY: verified 1.163 `Dialog_FormStrings` signature and consuming string semantics.
    let form: unsafe extern "C" fn(*mut GameString, bool, bool) =
        std::mem::transmute(base + DIALOG_FORM_STRINGS_RVA);
    unsafe { form(&mut key, true, true) };
    true
}

unsafe fn show_staged_event(base: usize, requested: &str) -> bool {
    let Some(events) = EVENT_META.get() else {
        log::warn!("hf_events: cannot show event `{requested}`: no staged events");
        return false;
    };
    let Some(chosen) = events.iter().find(|event| {
        event.name == requested
            || format!("{}.{}", event.namespace, event.name) == requested
            || format!("{}.{}", event.pack_id, event.name) == requested
    }) else {
        log::warn!("hf_events: no staged event matches `{requested}`");
        return false;
    };
    if unsafe { show_root_key(base, &chosen.root_key) } {
        log::info!(
            "hf_events: showed event `{}.{}` (`{}`)",
            chosen.namespace,
            chosen.name,
            chosen.root_key
        );
        true
    } else {
        false
    }
}

/// # Safety
/// Called on the game thread while the campaign map is ready; `event_name` must point to a
/// NUL-terminated string (read with bounded page checks).
pub unsafe fn show_event_inner(event_name: *const c_char) -> u8 {
    let base = game_base();
    if base == 0 || event_name.is_null() {
        return 0;
    }
    let Some(name_bytes) = (unsafe { read_cstr_bounded(event_name, MAX_EVENT_NAME_BYTES) }) else {
        log::warn!("hf_events: cannot show event: name unreadable, unterminated, or too long");
        return 0;
    };
    let Ok(requested) = std::str::from_utf8(&name_bytes) else {
        log::warn!("hf_events: cannot show event: name is not valid UTF-8");
        return 0;
    };
    u8::from(unsafe { show_staged_event(base, requested) })
}

/// Returns true only when the strategic map is live with no open dialogue, combat, detach,
/// or scene load pending. All five globals are page-checked `u8` reads.
///
/// # Safety
/// Reads fixed image globals in the verified image only.
unsafe fn map_ready(base: usize) -> bool {
    unsafe { read_u8_at(base + IS_IN_CAMPAIGN_RVA) }.unwrap_or(0) != 0
        && unsafe { read_u8_at(base + MAP_DIALOGUE_RVA) }.unwrap_or(1) == 0
        && unsafe { read_u8_at(base + IS_IN_COMBAT_RVA) }.unwrap_or(1) == 0
        && unsafe { read_u8_at(base + MAP_DETACH_RVA) }.unwrap_or(1) == 0
        && unsafe { read_u8_at(base + SCENE_LOAD_PENDING_RVA) }.unwrap_or(1) == 0
}

/// Per-frame callback body for `SomethingInputTask` (installed only when `test_event` is set).
/// Does no allocation or file I/O on ordinary frames — only a `GetAsyncKeyState` poll.
///
/// # Safety
/// Called on the game thread via the `SomethingInputTask` bridge.
pub unsafe fn dev_tick(base: usize) {
    let ticks = DEV_TICK_COUNT.fetch_add(1, Ordering::Relaxed);
    if ticks.is_multiple_of(DEV_PROFILE_CHECK_INTERVAL) {
        check_profile_change(base);
    }
    let pressed_edge = with_dev_config(|config| {
        let Some(event) = config.test_event.as_deref() else {
            HOTKEY_DOWN.store(false, Ordering::Relaxed);
            return None;
        };
        if event.trim().is_empty() {
            HOTKEY_DOWN.store(false, Ordering::Relaxed);
            return None;
        }
        let vk = config.test_hotkey_vk;
        if vk == 0 || vk > 255 {
            HOTKEY_DOWN.store(false, Ordering::Relaxed);
            return None;
        }
        // SAFETY: Win32 `GetAsyncKeyState` for VK 1..=255 is side-effect-free for keyboard state.
        let down = unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 };
        let was_down = HOTKEY_DOWN.swap(down, Ordering::Relaxed);
        if down && !was_down {
            Some(event.to_string())
        } else {
            None
        }
    })
    .flatten();

    let Some(test_event) = pressed_edge else {
        return;
    };
    // SAFETY: game-thread callback; `map_ready` validates globals before reading.
    if !unsafe { map_ready(base) } {
        log::warn!("hf_events: dev test_event trigger ignored: campaign map is not ready or a dialogue is open");
        return;
    }
    log::info!("hf_events: dev test_event trigger pressed; refreshing `{test_event}` from source");
    unsafe { reload_and_show_test_event(base, &test_event) };
}

/// Recompiles packs from `Modloader/events/` on the game thread (dev hotkey press only), pushes
/// the matching pack's dialogue rows directly into the live table through the game's own
/// `Dialogue_RegisterStringInGlobalTable` (overwriting changed keys in place), and opens the
/// freshly compiled event root. Falls back to launch-staged metadata if source is unavailable.
///
/// # Safety
/// Called on the game thread while `map_ready(base)` is true.
unsafe fn reload_and_show_test_event(base: usize, test_event: &str) {
    let Some(root_dir) = game_dir() else {
        log::warn!("hf_events: dev reload: game directory unknown; trying staged metadata");
        let _ = unsafe { show_staged_event(base, test_event) };
        return;
    };
    let events_dir = root_dir.join("Modloader/events");
    let mut pack_dirs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&events_dir) {
        for entry in entries.flatten().take(64) {
            let path = entry.path();
            if path.join("pack.toml").is_file() {
                pack_dirs.push(path);
            }
        }
    }
    pack_dirs.sort();

    let mut sources = Vec::new();
    for dir in pack_dirs {
        match crate::staging::compile_source_pack(&dir) {
            Ok(source) => {
                for warning in &source.warnings {
                    log::warn!("hf_events dev reload: {warning}");
                }
                sources.push(source);
            }
            Err(error) => log::error!("hf_events dev reload: {error}"),
        }
    }

    let rank = |event: &CompiledEventMeta| -> u8 {
        if event.name != test_event
            && format!("{}.{}", event.namespace, event.name) != test_event
            && format!("{}.{}", event.pack_id, event.name) != test_event
        {
            255
        } else if test_event.contains('.') {
            0
        } else {
            1
        }
    };

    let mut best: Option<(u8, usize, usize)> = None;
    for (source_index, source) in sources.iter().enumerate() {
        for (event_index, event) in source.compiled.events.iter().enumerate() {
            let score = rank(event);
            if score == 255 {
                continue;
            }
            // Prefer exact `<namespace>.<name>` / `<pack_id>.<name>` over bare `<name>`: when a
            // dotted name was given it can still match `pack_id.name` (rank 0) or bare name
            // containing a dot (none), so score 0 sorts before 1.
            let better = match &best {
                None => true,
                Some((best_score, _, _)) => score < *best_score,
            };
            if better {
                best = Some((score, source_index, event_index));
            }
        }
    }

    let Some((_, source_index, event_index)) = best else {
        log::warn!(
            "hf_events: dev `test_event` `{test_event}` not found in source packs; falling back to launch-staged events"
        );
        let _ = unsafe { show_staged_event(base, test_event) };
        return;
    };

    let source = &sources[source_index];
    let event = &source.compiled.events[event_index];
    let language = active_language_code(base);
    let Some(encoding) = crate::seria_enc::code_page(language) else {
        log::error!("hf_events: dev reload: no code page for active language `{language}`");
        return;
    };

    let entries = source
        .compiled
        .entries_by_language
        .get(language)
        .or_else(|| {
            source
                .compiled
                .entries_by_language
                .get(&source.primary_language)
        });
    if let Some(entries) = entries {
        let mut records = Vec::new();
        let mut skipped = 0_usize;
        for entry in entries {
            match crate::staging::record(&entry.key, &entry.value, encoding) {
                Ok(mut record) => {
                    record.push(0);
                    records.push(record);
                }
                Err(_) => skipped += 1,
            }
        }
        if skipped > 0 {
            log::warn!(
                "hf_events: dev reload skipped {skipped} rows that cannot encode in `{language}`"
            );
        }
        let count = unsafe { register_borrowed_rows(base, &records) };
        log::info!(
            "hf_events: dev reload registered {count} `{language}` rows from pack `{}`",
            source.pack_id
        );
    }

    unsafe { mount_single_pack_media(base, &root_dir, &source.root) };

    let label = format!("{}.{}", event.namespace, event.name);
    if unsafe { show_root_key(base, &event.root_key) } {
        log::info!(
            "hf_events: dev reload opened `{label}` from {}",
            source.root.display()
        );
    } else {
        log::error!("hf_events: dev reload could not open `{label}`");
    }
}
