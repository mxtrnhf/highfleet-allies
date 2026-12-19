//! MOD SETTINGS manifest for the top-level `enabled`, `logging.log_panic`,
//! `ai_flares.enabled` and `tactics.enabled` switches in `hf_ai.json`.

use std::{
    ffi::{c_char, CStr},
    fs,
};

use hf_mod_support::settings::{
    EntryV3, ProviderV3, StaticEntries, StaticProvider, ABI_VERSION, CONTROL_TOGGLE,
    ENTRY_RESTART_REQUIRED,
};
use serde_json::{Map, Value};

const AI_CONFIG: &str = "Modloader/config/hf_ai.json";

const KEY_ENABLED: &CStr = c"enabled";
const KEY_LOG_PANIC: &CStr = c"logging.log_panic";
const KEY_FLARES: &CStr = c"ai_flares.enabled";
const KEY_TACTICS: &CStr = c"tactics.enabled";

static ENTRIES: StaticEntries<4> = StaticEntries([
    EntryV3 {
        key: KEY_ENABLED.as_ptr(),
        label: c"ENABLED".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_LOG_PANIC.as_ptr(),
        label: c"LOG PANIC".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_FLARES.as_ptr(),
        label: c"FLARES".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_TACTICS.as_ptr(),
        label: c"MANEUVERS".as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
]);

static PROVIDER: StaticProvider = StaticProvider::new(ProviderV3 {
    abi_version: ABI_VERSION,
    struct_size: std::mem::size_of::<ProviderV3>() as u32,
    id: c"hf_ai".as_ptr(),
    name: c"COMBAT AI".as_ptr(),
    entries: ENTRIES.0.as_ptr(),
    entry_count: ENTRIES.0.len(),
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
    let value = if key == KEY_ENABLED {
        get_bool(&document, &["enabled"], true)
    } else if key == KEY_LOG_PANIC {
        get_log_panic(&document)
    } else if key == KEY_FLARES {
        get_bool(&document, &["ai_flares", "enabled"], true)
    } else if key == KEY_TACTICS {
        get_bool(&document, &["tactics", "enabled"], true)
    } else {
        return 0;
    };
    let text = on_off(value);
    write_text(buffer, capacity, text)
}

unsafe extern "C" fn set_value(key: *const c_char, value: *const c_char) -> i32 {
    if key.is_null() || value.is_null() {
        return 0;
    }
    let key = CStr::from_ptr(key);
    let value = CStr::from_ptr(value).to_str().unwrap_or("");
    let Some(enabled) = parse_toggle(value) else {
        return 0;
    };
    let mut document = match read_document() {
        Ok(document) => document,
        Err(error) => {
            log::error!("hf_ai: MOD SETTINGS could not read {AI_CONFIG}: {error}");
            return 0;
        }
    };
    let updated = if key == KEY_ENABLED {
        insert_root_bool(&mut document, "enabled", enabled)
    } else if key == KEY_LOG_PANIC {
        insert_nested_bool(&mut document, "logging", "log_panic", enabled)
    } else if key == KEY_FLARES {
        insert_nested_bool(&mut document, "ai_flares", "enabled", enabled)
    } else if key == KEY_TACTICS {
        insert_nested_bool(&mut document, "tactics", "enabled", enabled)
    } else {
        false
    };
    if !updated {
        return 0;
    }
    if let Err(error) = write_document(&document) {
        log::error!("hf_ai: MOD SETTINGS could not save {AI_CONFIG}: {error}");
        return 0;
    }
    log::info!(
        "hf_ai: MOD SETTINGS updated {} to {}",
        key.to_string_lossy(),
        on_off(enabled)
    );
    1
}

fn insert_root_bool(document: &mut Value, key: &str, enabled: bool) -> bool {
    let Some(root) = document.as_object_mut() else {
        return false;
    };
    root.insert(key.to_string(), Value::Bool(enabled));
    true
}

fn insert_nested_bool(document: &mut Value, block: &str, key: &str, enabled: bool) -> bool {
    let Some(root) = document.as_object_mut() else {
        return false;
    };
    let block_value = root
        .entry(block.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(object) = block_value.as_object_mut() else {
        return false;
    };
    object.insert(key.to_string(), Value::Bool(enabled));
    true
}

unsafe fn write_text(buffer: *mut u8, capacity: usize, text: &str) -> usize {
    let bytes = text.as_bytes();
    let length = bytes.len().min(capacity);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, length);
    length
}

fn on_off(value: bool) -> &'static str {
    if value {
        "ON"
    } else {
        "OFF"
    }
}

fn parse_toggle(text: &str) -> Option<bool> {
    match text.trim() {
        "ON" | "on" | "true" | "TRUE" | "1" => Some(true),
        "OFF" | "off" | "false" | "FALSE" | "0" => Some(false),
        _ => None,
    }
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

fn get_log_panic(document: &Value) -> bool {
    if let Some(logging) = document.get("logging").and_then(Value::as_object) {
        if let Some(value) = logging.get("log_panic").and_then(Value::as_bool) {
            return value;
        }
    }
    document
        .get("ai_flares")
        .and_then(|flares| flares.get("log_panic"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn read_document() -> Result<Value, String> {
    match fs::read_to_string(AI_CONFIG) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(error) => Err(error.to_string()),
    }
}

fn write_document(document: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(document).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    fs::write(AI_CONFIG, bytes).map_err(|error| error.to_string())
}
