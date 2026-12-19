//! MOD SETTINGS manifest for `ally.json`.

use std::ffi::{c_char, CStr};

use hf_mod_support::settings::{
    self, format_number, format_number_list, parse_key_code, parse_number_in_range,
    parse_number_list, parse_toggle, EntryV4, ProviderV4, StaticEntries, StaticProvider,
    ABI_VERSION, ALLOW_COMMA, ALLOW_DIGITS, ALLOW_DOT,
};

const KEY_ENABLED: &CStr = c"enabled";
const KEY_BOMBERS: &CStr = c"ally_bombers";
const KEY_AI_AMMO: &CStr = c"ally_ai_ammo";
const KEY_RETREAT: &CStr = c"retreat_key";
const KEY_FOCUS_TARGET: &CStr = c"focus_target_key";
const KEY_OVERLAY_ENABLE: &CStr = c"debug_overlay.enable";
const KEY_OVERLAY_WAYPOINT: &CStr = c"debug_overlay.ai_waypoint";
const KEY_OVERLAY_PREDICTION: &CStr = c"debug_overlay.prediction_marker";
const KEY_OVERLAY_CIRCLES: &CStr = c"debug_overlay.circles";
const KEY_OVERLAY_POINTER: &CStr = c"debug_overlay.pointer_length";
const KEY_LOG_DEBUG: &CStr = c"logging.debug_log";
const KEY_LOG_GUI: &CStr = c"logging.gui_inspect";
const KEY_LOG_CREATURES: &CStr = c"logging.log_creatures";

const DEFAULT_RETREAT: &CStr = c"119";
const DEFAULT_FOCUS_TARGET: &CStr = c"90";
const DEFAULT_CIRCLES: &CStr = c"250, 500, 1000";
const DEFAULT_POINTER: &CStr = c"300";

static DEBUG_ENTRIES: StaticEntries<5> = StaticEntries([
    EntryV4::toggle(
        KEY_OVERLAY_ENABLE.as_ptr(),
        c"ENABLE".as_ptr(),
        false,
        false,
    )
    .legacy(c"debug_overlay;logging.debug_overlay".as_ptr()),
    EntryV4::toggle(
        KEY_OVERLAY_WAYPOINT.as_ptr(),
        c"AI WAYPOINT".as_ptr(),
        true,
        false,
    ),
    EntryV4::toggle(
        KEY_OVERLAY_PREDICTION.as_ptr(),
        c"PREDICTION MARKER".as_ptr(),
        false,
        false,
    ),
    EntryV4::text_number_list(
        KEY_OVERLAY_CIRCLES.as_ptr(),
        c"CIRCLES".as_ptr(),
        DEFAULT_CIRCLES.as_ptr(),
        64,
        8,
        ALLOW_DIGITS | ALLOW_DOT | ALLOW_COMMA,
        f32::MIN_POSITIVE,
        f32::MAX,
        false,
    ),
    EntryV4::text_number(
        KEY_OVERLAY_POINTER.as_ptr(),
        c"POINTER LENGTH".as_ptr(),
        DEFAULT_POINTER.as_ptr(),
        24,
        ALLOW_DIGITS | ALLOW_DOT | ALLOW_COMMA,
        0.0,
        100_000.0,
        false,
    ),
]);

static LOGGING_ENTRIES: StaticEntries<3> = StaticEntries([
    EntryV4::toggle(KEY_LOG_DEBUG.as_ptr(), c"DEBUG LOG".as_ptr(), false, true)
        .legacy(c"debug_log".as_ptr()),
    EntryV4::toggle(KEY_LOG_GUI.as_ptr(), c"GUI INSPECT".as_ptr(), false, true)
        .legacy(c"gui_inspect".as_ptr()),
    EntryV4::toggle(
        KEY_LOG_CREATURES.as_ptr(),
        c"LOG CREATURES".as_ptr(),
        false,
        true,
    )
    .legacy(c"log_creatures".as_ptr()),
]);

static ALLY_ENTRIES: StaticEntries<7> = StaticEntries([
    EntryV4::toggle(KEY_ENABLED.as_ptr(), c"ENABLE".as_ptr(), true, true),
    EntryV4::toggle(KEY_BOMBERS.as_ptr(), c"BOMBER AI".as_ptr(), true, true),
    EntryV4::toggle(
        KEY_AI_AMMO.as_ptr(),
        c"ALLY RANDOM AMMO".as_ptr(),
        true,
        false,
    ),
    EntryV4::keybind(
        KEY_RETREAT.as_ptr(),
        c"RETREAT KEY".as_ptr(),
        DEFAULT_RETREAT.as_ptr(),
        false,
    ),
    EntryV4::keybind(
        KEY_FOCUS_TARGET.as_ptr(),
        c"FOCUS TARGET KEY".as_ptr(),
        DEFAULT_FOCUS_TARGET.as_ptr(),
        false,
    ),
    EntryV4::group(
        c"DEBUG OVERLAY".as_ptr(),
        std::ptr::addr_of!(DEBUG_ENTRIES.0) as *const EntryV4,
        DEBUG_ENTRIES.0.len(),
    ),
    EntryV4::group(
        c"LOGGING".as_ptr(),
        std::ptr::addr_of!(LOGGING_ENTRIES.0) as *const EntryV4,
        LOGGING_ENTRIES.0.len(),
    ),
]);

static PROVIDER: StaticProvider = StaticProvider::new(ProviderV4 {
    abi_version: ABI_VERSION,
    struct_size: std::mem::size_of::<ProviderV4>() as u32,
    id: c"hf_ally".as_ptr(),
    name: c"ALLIES".as_ptr(),
    config_path: c"Modloader/config/ally.json".as_ptr(),
    entries: ALLY_ENTRIES.0.as_ptr(),
    entry_count: ALLY_ENTRIES.0.len(),
    apply: Some(apply_live),
});

hf_mod_support::export_settings_provider!(PROVIDER);

unsafe extern "C-unwind" fn apply_live(key: *const c_char, value: *const c_char) -> i32 {
    if key.is_null() || value.is_null() {
        return 0;
    }
    let key = CStr::from_ptr(key);
    let value = CStr::from_ptr(value).to_str().unwrap_or("");
    let applied = if key == KEY_OVERLAY_ENABLE {
        parse_toggle(value).is_some_and(|enabled| {
            crate::debug_overlay::set_enabled(enabled);
            true
        })
    } else if key == KEY_OVERLAY_WAYPOINT {
        parse_toggle(value).is_some_and(|enabled| {
            crate::debug_overlay::set_ai_waypoint(enabled);
            true
        })
    } else if key == KEY_OVERLAY_PREDICTION {
        parse_toggle(value).is_some_and(|enabled| {
            crate::debug_overlay::set_prediction_marker(enabled);
            true
        })
    } else if key == KEY_OVERLAY_CIRCLES {
        parse_number_list(value, 8, f32::MIN_POSITIVE, f32::MAX)
            .is_some_and(|radii| crate::debug_overlay::set_circles(&radii))
    } else if key == KEY_OVERLAY_POINTER {
        parse_number_in_range(value, 0.0, 100_000.0)
            .is_some_and(crate::debug_overlay::set_pointer_length)
    } else if key == KEY_AI_AMMO {
        parse_toggle(value).is_some_and(|enabled| {
            crate::ally_ammo::set_enabled(enabled);
            true
        })
    } else if key == KEY_RETREAT {
        parse_key_code(value).is_some_and(|code| {
            crate::battle::set_retreat_key(code);
            true
        })
    } else if key == KEY_FOCUS_TARGET {
        parse_key_code(value).is_some_and(|code| {
            crate::battle::set_focus_target_key(code);
            true
        })
    } else {
        false
    };
    if applied {
        log::info!("hf_ally: MOD SETTINGS applied {}", key.to_string_lossy());
        1
    } else {
        log::warn!(
            "hf_ally: MOD SETTINGS rejected {} = {value:?}",
            key.to_string_lossy()
        );
        0
    }
}

pub(crate) fn verify_defaults() -> Result<(), String> {
    let config = crate::config::Config::default();
    let debug = &config.debug_overlay;
    expect_toggle(&ALLY_ENTRIES.0[0], "ENABLED", config.enabled)?;
    expect_toggle(&ALLY_ENTRIES.0[1], "BOMBER AI", config.ally_bombers)?;
    expect_toggle(&ALLY_ENTRIES.0[2], "ALLY RANDOM AMMO", config.ally_ai_ammo)?;
    expect_key(&ALLY_ENTRIES.0[3], "RETREAT KEY", config.retreat_key)?;
    expect_key(
        &ALLY_ENTRIES.0[4],
        "FOCUS TARGET KEY",
        config.focus_target_key,
    )?;
    expect_toggle(&DEBUG_ENTRIES.0[0], "DEBUG OVERLAY / ENABLE", debug.enable)?;
    expect_toggle(
        &DEBUG_ENTRIES.0[1],
        "DEBUG OVERLAY / AI WAYPOINT",
        debug.ai_waypoint,
    )?;
    expect_toggle(
        &DEBUG_ENTRIES.0[2],
        "DEBUG OVERLAY / PREDICTION MARKER",
        debug.prediction_marker,
    )?;
    expect_text(
        &DEBUG_ENTRIES.0[3],
        "DEBUG OVERLAY / CIRCLES",
        &format_number_list(&debug.circles),
    )?;
    expect_text(
        &DEBUG_ENTRIES.0[4],
        "DEBUG OVERLAY / POINTER LENGTH",
        &format_number(debug.pointer_length),
    )?;
    expect_toggle(
        &LOGGING_ENTRIES.0[0],
        "LOGGING / DEBUG LOG",
        config.logging.debug_log,
    )?;
    expect_toggle(
        &LOGGING_ENTRIES.0[1],
        "LOGGING / GUI INSPECT",
        config.logging.gui_inspect,
    )?;
    expect_toggle(
        &LOGGING_ENTRIES.0[2],
        "LOGGING / LOG CREATURES",
        config.logging.log_creatures,
    )?;
    Ok(())
}

fn manifest_default(entry: &EntryV4) -> Result<&'static str, String> {
    unsafe { settings::default_text(entry) }.ok_or_else(|| "missing default text".into())
}

fn expect_toggle(entry: &EntryV4, label: &str, expected: bool) -> Result<(), String> {
    let actual = parse_toggle(manifest_default(entry)?)
        .ok_or_else(|| format!("{label}: invalid manifest toggle default"))?;
    if actual != expected {
        return Err(format!(
            "{label}: manifest {actual:?} != config {expected:?}"
        ));
    }
    Ok(())
}

fn expect_key(entry: &EntryV4, label: &str, expected: u32) -> Result<(), String> {
    let actual = parse_key_code(manifest_default(entry)?)
        .ok_or_else(|| format!("{label}: invalid manifest key default"))?;
    if actual != expected {
        return Err(format!("{label}: manifest {actual} != config {expected}"));
    }
    Ok(())
}

fn expect_text(entry: &EntryV4, label: &str, expected: &str) -> Result<(), String> {
    let actual = manifest_default(entry)?;
    if actual != expected {
        return Err(format!(
            "{label}: manifest {actual:?} != config {expected:?}"
        ));
    }
    Ok(())
}
