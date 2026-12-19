//! MOD SETTINGS provider for the root settings, `logging` and `debug_overlay`
//! blocks in `ally.json`, with a nested menu tree.

use std::{
    ffi::{c_char, CStr},
    fs,
};

use hf_mod_support::settings::{
    EntryV3, ProviderV3, StaticEntries, StaticProvider, ABI_VERSION, ALLOW_COMMA, ALLOW_DIGITS,
    ALLOW_DOT, CONTROL_GROUP, CONTROL_KEY, CONTROL_TEXT, CONTROL_TOGGLE, ENTRY_RESTART_REQUIRED,
};
use serde_json::{Map, Value};

const ALLY_CONFIG: &str = crate::config::PATH;
const MAX_CIRCLES: usize = 8;
const MAX_POINTER_LENGTH: f32 = 100_000.0;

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

static DEBUG_ENTRIES: StaticEntries<5> = StaticEntries([
    EntryV3 {
        key: KEY_OVERLAY_ENABLE.as_ptr(),
        label: c"ENABLE".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_OVERLAY_WAYPOINT.as_ptr(),
        label: c"AI WAYPOINT".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_OVERLAY_PREDICTION.as_ptr(),
        label: c"PREDICTION MARKER".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_OVERLAY_CIRCLES.as_ptr(),
        label: c"CIRCLES".as_ptr(),
        kind: CONTROL_TEXT,
        max_len: 64,
        allowed: ALLOW_DIGITS | ALLOW_DOT | ALLOW_COMMA,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_OVERLAY_POINTER.as_ptr(),
        label: c"POINTER LENGTH".as_ptr(),
        kind: CONTROL_TEXT,
        max_len: 24,
        allowed: ALLOW_DIGITS | ALLOW_DOT | ALLOW_COMMA,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
]);

static LOGGING_ENTRIES: StaticEntries<3> = StaticEntries([
    EntryV3 {
        key: KEY_LOG_DEBUG.as_ptr(),
        label: c"DEBUG LOG".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_LOG_GUI.as_ptr(),
        label: c"GUI INSPECT".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_LOG_CREATURES.as_ptr(),
        label: c"LOG CREATURES".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
]);

static ALLY_ENTRIES: StaticEntries<7> = StaticEntries([
    EntryV3 {
        key: KEY_ENABLED.as_ptr(),
        label: c"ENABLE".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_BOMBERS.as_ptr(),
        label: c"BOMBER AI".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_AI_AMMO.as_ptr(),
        label: c"ALLY RANDOM AMMO".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_RETREAT.as_ptr(),
        label: c"RETREAT KEY".as_ptr(),
        kind: CONTROL_KEY,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_FOCUS_TARGET.as_ptr(),
        label: c"FOCUS TARGET KEY".as_ptr(),
        kind: CONTROL_KEY,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: std::ptr::null(),
        label: c"DEBUG OVERLAY".as_ptr(),
        kind: CONTROL_GROUP,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::addr_of!(DEBUG_ENTRIES.0) as *const EntryV3,
        child_count: DEBUG_ENTRIES.0.len(),
    },
    EntryV3 {
        key: std::ptr::null(),
        label: c"LOGGING".as_ptr(),
        kind: CONTROL_GROUP,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::addr_of!(LOGGING_ENTRIES.0) as *const EntryV3,
        child_count: LOGGING_ENTRIES.0.len(),
    },
]);

static PROVIDER: StaticProvider = StaticProvider::new(ProviderV3 {
    abi_version: ABI_VERSION,
    struct_size: std::mem::size_of::<ProviderV3>() as u32,
    id: c"hf_ally".as_ptr(),
    name: c"ALLIES".as_ptr(),
    entries: ALLY_ENTRIES.0.as_ptr(),
    entry_count: ALLY_ENTRIES.0.len(),
    get_value,
    set_value,
});

hf_mod_support::export_settings_provider!(PROVIDER);

unsafe extern "C" fn get_value(key: *const c_char, buffer: *mut u8, capacity: usize) -> usize {
    if key.is_null() || buffer.is_null() || capacity == 0 {
        return 0;
    }
    let key = CStr::from_ptr(key);
    let document = read_document().unwrap_or_else(|_| Value::Object(Map::new()));
    let text = if key == KEY_ENABLED {
        on_off(get_bool(&document, &["enabled"], true)).to_string()
    } else if key == KEY_BOMBERS {
        on_off(get_bool(&document, &["ally_bombers"], true)).to_string()
    } else if key == KEY_AI_AMMO {
        on_off(get_bool(&document, &["ally_ai_ammo"], true)).to_string()
    } else if key == KEY_LOG_DEBUG {
        on_off(get_bool(&document, &["logging", "debug_log"], false)).to_string()
    } else if key == KEY_LOG_GUI {
        on_off(get_bool(&document, &["logging", "gui_inspect"], false)).to_string()
    } else if key == KEY_LOG_CREATURES {
        on_off(get_bool(&document, &["logging", "log_creatures"], false)).to_string()
    } else if key == KEY_OVERLAY_ENABLE {
        on_off(overlay_from_document(&document).enable).to_string()
    } else if key == KEY_OVERLAY_WAYPOINT {
        on_off(overlay_from_document(&document).ai_waypoint).to_string()
    } else if key == KEY_OVERLAY_PREDICTION {
        on_off(overlay_from_document(&document).prediction_marker).to_string()
    } else if key == KEY_OVERLAY_CIRCLES {
        format_circles(&overlay_from_document(&document).circles)
    } else if key == KEY_OVERLAY_POINTER {
        overlay_from_document(&document).pointer_length.to_string()
    } else if key == KEY_RETREAT {
        get_u32(&document, "retreat_key", 0x77).to_string()
    } else if key == KEY_FOCUS_TARGET {
        get_u32(&document, "focus_target_key", 0x5a).to_string()
    } else {
        String::new()
    };
    write_text(buffer, capacity, &text)
}

unsafe extern "C" fn set_value(key: *const c_char, value: *const c_char) -> i32 {
    if key.is_null() || value.is_null() {
        return 0;
    }
    let key = CStr::from_ptr(key);
    let value = CStr::from_ptr(value).to_str().unwrap_or("");
    let old_document = match read_document() {
        Ok(document) => document,
        Err(error) => {
            log::error!("hf_ally: MOD SETTINGS could not read {ALLY_CONFIG}: {error}");
            return 0;
        }
    };
    let mut new_document = old_document.clone();
    let mut live_overlay: Option<OverlaySettings> = None;
    let mut live_ai_ammo: Option<bool> = None;
    let mut live_key: Option<(&'static str, u32)> = None;

    if key == KEY_ENABLED {
        let Some(enabled) = parse_toggle(value) else {
            return 0;
        };
        if insert_root_bool(&mut new_document, "enabled", enabled).is_err() {
            return 0;
        }
    } else if key == KEY_BOMBERS {
        let Some(enabled) = parse_toggle(value) else {
            return 0;
        };
        if insert_root_bool(&mut new_document, "ally_bombers", enabled).is_err() {
            return 0;
        }
    } else if key == KEY_AI_AMMO {
        let Some(enabled) = parse_toggle(value) else {
            return 0;
        };
        if insert_root_bool(&mut new_document, "ally_ai_ammo", enabled).is_err() {
            return 0;
        }
        live_ai_ammo = Some(enabled);
    } else if key == KEY_RETREAT || key == KEY_FOCUS_TARGET {
        let Some(code) = parse_key_code(value) else {
            return 0;
        };
        let name = if key == KEY_RETREAT {
            "retreat_key"
        } else {
            "focus_target_key"
        };
        if insert_root_u32(&mut new_document, name, code).is_err() {
            return 0;
        }
        live_key = Some((name, code));
    } else if key == KEY_LOG_DEBUG {
        if insert_nested_bool(&mut new_document, "logging", "debug_log", value).is_err() {
            return 0;
        }
    } else if key == KEY_LOG_GUI {
        if insert_nested_bool(&mut new_document, "logging", "gui_inspect", value).is_err() {
            return 0;
        }
    } else if key == KEY_LOG_CREATURES {
        if insert_nested_bool(&mut new_document, "logging", "log_creatures", value).is_err() {
            return 0;
        }
    } else {
        let mut overlay = overlay_from_document(&old_document);
        if key == KEY_OVERLAY_ENABLE {
            let Some(enabled) = parse_toggle(value) else {
                return 0;
            };
            overlay.enable = enabled;
        } else if key == KEY_OVERLAY_WAYPOINT {
            let Some(enabled) = parse_toggle(value) else {
                return 0;
            };
            overlay.ai_waypoint = enabled;
        } else if key == KEY_OVERLAY_PREDICTION {
            let Some(enabled) = parse_toggle(value) else {
                return 0;
            };
            overlay.prediction_marker = enabled;
        } else if key == KEY_OVERLAY_CIRCLES {
            match parse_circles(value) {
                Ok(circles) => overlay.circles = circles,
                Err(error) => {
                    log::warn!("hf_ally: MOD SETTINGS invalid circles: {error}");
                    return 0;
                }
            }
        } else if key == KEY_OVERLAY_POINTER {
            match parse_pointer_length(value) {
                Ok(length) => overlay.pointer_length = length,
                Err(error) => {
                    log::warn!("hf_ally: MOD SETTINGS invalid pointer_length: {error}");
                    return 0;
                }
            }
        } else {
            return 0;
        }
        if write_overlay_into(&mut new_document, &overlay).is_err() {
            return 0;
        }
        live_overlay = Some(overlay);
    }

    if let Err(error) = write_document(&new_document) {
        log::error!("hf_ally: MOD SETTINGS could not save {ALLY_CONFIG}: {error}");
        return 0;
    }
    if let Some(overlay) = live_overlay {
        let applied = unsafe {
            crate::debug_overlay::apply_live(
                overlay.enable,
                overlay.ai_waypoint,
                overlay.prediction_marker,
                overlay.pointer_length,
                overlay.circles.as_ptr(),
                overlay.circles.len(),
            )
        };
        if !applied {
            log::error!(
                "hf_ally: MOD SETTINGS live overlay apply failed; rolling back {ALLY_CONFIG}"
            );
            if let Err(error) = write_document(&old_document) {
                log::error!("hf_ally: MOD SETTINGS rollback failed: {error}");
            }
            return 0;
        }
    } else if let Some(enabled) = live_ai_ammo {
        crate::ally_ammo::set_enabled(enabled);
    } else if let Some((name, code)) = live_key {
        if name == "retreat_key" {
            crate::battle::set_retreat_key(code);
        } else {
            crate::battle::set_focus_target_key(code);
        }
    } else {
        log::info!("hf_ally: MOD SETTINGS saved {key:?}; applies on next launch");
    }
    log::info!("hf_ally: MOD SETTINGS updated {}", key.to_string_lossy());
    1
}

fn insert_root_bool(document: &mut Value, key: &str, enabled: bool) -> Result<(), String> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    root.insert(key.to_string(), Value::Bool(enabled));
    Ok(())
}

fn insert_root_u32(document: &mut Value, key: &str, value: u32) -> Result<(), String> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    root.insert(key.to_string(), Value::from(value));
    Ok(())
}

fn insert_nested_bool(
    document: &mut Value,
    block: &str,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let Some(enabled) = parse_toggle(value) else {
        return Err("invalid toggle".into());
    };
    let root = document
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    let block_value = root
        .entry(block.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(object) = block_value.as_object_mut() else {
        return Err(format!("{block} is not a JSON object"));
    };
    object.insert(key.to_string(), Value::Bool(enabled));
    Ok(())
}

unsafe fn write_text(buffer: *mut u8, capacity: usize, text: &str) -> usize {
    let bytes = text.as_bytes();
    let length = bytes.len().min(capacity);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, length);
    length
}

#[derive(Clone, Debug, PartialEq)]
struct OverlaySettings {
    enable: bool,
    circles: Vec<f32>,
    ai_waypoint: bool,
    prediction_marker: bool,
    pointer_length: f32,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            enable: false,
            circles: vec![250.0, 500.0, 1000.0],
            ai_waypoint: true,
            prediction_marker: false,
            pointer_length: 300.0,
        }
    }
}

fn on_off(value: bool) -> &'static str {
    if value {
        "ON"
    } else {
        "OFF"
    }
}

fn parse_key_code(text: &str) -> Option<u32> {
    let code: u32 = text.trim().parse().ok()?;
    (code <= 0xff).then_some(code)
}

fn parse_toggle(text: &str) -> Option<bool> {
    match text.trim() {
        "ON" | "on" | "true" | "TRUE" | "1" => Some(true),
        "OFF" | "off" | "false" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

fn parse_circles(text: &str) -> Result<Vec<f32>, String> {
    let mut values = Vec::new();
    for token in text.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if values.len() >= MAX_CIRCLES {
            return Err(format!("at most {MAX_CIRCLES} circle radii are supported"));
        }
        let value: f32 = token
            .parse()
            .map_err(|_| format!("invalid circle radius {token:?}"))?;
        if !value.is_finite() || value <= 0.0 {
            return Err(format!(
                "circle radius must be a positive finite number: {token:?}"
            ));
        }
        values.push(value);
    }
    Ok(values)
}

fn parse_pointer_length(text: &str) -> Result<f32, String> {
    let normalized = text.trim().replace(',', ".");
    if normalized.is_empty() {
        return Err("pointer length is empty".into());
    }
    let value: f32 = normalized
        .parse()
        .map_err(|_| format!("invalid pointer length {text:?}"))?;
    if !value.is_finite() || !(0.0..=MAX_POINTER_LENGTH).contains(&value) {
        return Err(format!(
            "pointer length must be 0..={MAX_POINTER_LENGTH}: {text:?}"
        ));
    }
    Ok(value)
}

fn format_circles(circles: &[f32]) -> String {
    circles
        .iter()
        .map(|radius| radius.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn get_u32(document: &Value, key: &str, default: u32) -> u32 {
    document
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value <= 0xff)
        .unwrap_or(default)
}

fn get_bool(document: &Value, path: &[&str], default: bool) -> bool {
    let mut value = document;
    for key in path {
        let Some(next) = value.get(*key) else {
            return default;
        };
        value = next;
    }
    value.as_bool().unwrap_or(default)
}

fn read_document() -> Result<Value, String> {
    match fs::read_to_string(ALLY_CONFIG) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(error) => Err(error.to_string()),
    }
}

fn write_document(document: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(document).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    fs::write(ALLY_CONFIG, bytes).map_err(|error| error.to_string())
}

fn overlay_from_document(document: &Value) -> OverlaySettings {
    let mut settings = OverlaySettings::default();
    let Some(root) = document.as_object() else {
        return settings;
    };
    match root.get("debug_overlay") {
        Some(Value::Object(block)) => {
            if let Some(value) = block.get("enable").and_then(Value::as_bool) {
                settings.enable = value;
            }
            if let Some(values) = block.get("circles").and_then(Value::as_array) {
                settings.circles = values
                    .iter()
                    .filter_map(Value::as_f64)
                    .map(|value| value as f32)
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .take(MAX_CIRCLES)
                    .collect();
            }
            if let Some(value) = block.get("ai_waypoint").and_then(Value::as_bool) {
                settings.ai_waypoint = value;
            }
            if let Some(value) = block.get("prediction_marker").and_then(Value::as_bool) {
                settings.prediction_marker = value;
            }
            if let Some(value) = block.get("pointer_length").and_then(Value::as_f64) {
                let value = value as f32;
                if value.is_finite() && (0.0..=MAX_POINTER_LENGTH).contains(&value) {
                    settings.pointer_length = value;
                }
            }
        }
        Some(Value::Bool(enabled)) => settings.enable = *enabled,
        _ => {
            if let Some(enabled) = document
                .get("logging")
                .and_then(|logging| logging.get("debug_overlay"))
                .and_then(Value::as_bool)
            {
                settings.enable = enabled;
            }
        }
    }
    settings
}

fn write_overlay_into(document: &mut Value, settings: &OverlaySettings) -> Result<(), String> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    let mut block = Map::new();
    block.insert("enable".into(), Value::Bool(settings.enable));
    block.insert(
        "circles".into(),
        Value::Array(
            settings
                .circles
                .iter()
                .map(|radius| Value::from(*radius))
                .collect(),
        ),
    );
    block.insert("ai_waypoint".into(), Value::Bool(settings.ai_waypoint));
    block.insert(
        "prediction_marker".into(),
        Value::Bool(settings.prediction_marker),
    );
    block.insert(
        "pointer_length".into(),
        Value::from(settings.pointer_length),
    );
    root.insert("debug_overlay".into(), Value::Object(block));
    Ok(())
}
