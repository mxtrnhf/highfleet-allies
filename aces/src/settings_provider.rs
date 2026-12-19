//! MOD SETTINGS provider for `aces.json`.

use std::{
    ffi::{c_char, CStr},
    fs,
};

use hf_mod_support::settings::{
    EntryV3, ProviderV3, StaticEntries, StaticProvider, ABI_VERSION, CONTROL_TOGGLE,
    ENTRY_RESTART_REQUIRED,
};
use serde_json::{Map, Value};

use crate::CONFIG_PATH;

const KEY_ENABLE: &CStr = c"enable";
const KEY_CRASH_BUTTON: &CStr = c"crash_button";
const LABEL_ENABLE: &CStr = c"ENABLED";
const LABEL_CRASH_BUTTON: &CStr = c"CRASH BUTTON";

static CONTROLS: StaticEntries<2> = StaticEntries([
    EntryV3 {
        key: KEY_ENABLE.as_ptr(),
        label: LABEL_ENABLE.as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: ENTRY_RESTART_REQUIRED,
        children: std::ptr::null(),
        child_count: 0,
    },
    EntryV3 {
        key: KEY_CRASH_BUTTON.as_ptr(),
        label: LABEL_CRASH_BUTTON.as_ptr(),
        kind: CONTROL_TOGGLE,
        max_len: 0,
        allowed: 0,
        flags: 0,
        children: std::ptr::null(),
        child_count: 0,
    },
]);

static PROVIDER: StaticProvider = StaticProvider::new(ProviderV3 {
    abi_version: ABI_VERSION,
    struct_size: std::mem::size_of::<ProviderV3>() as u32,
    id: c"aces".as_ptr(),
    name: c"ACES".as_ptr(),
    entries: CONTROLS.0.as_ptr(),
    entry_count: CONTROLS.0.len(),
    get_value,
    set_value,
});

hf_mod_support::export_settings_provider!(PROVIDER);

unsafe extern "C" fn get_value(key: *const c_char, buffer: *mut u8, capacity: usize) -> usize {
    if key.is_null() || buffer.is_null() || capacity == 0 {
        return 0;
    }
    let key = CStr::from_ptr(key);
    let enabled = if key == KEY_ENABLE {
        read_enable().unwrap_or(true)
    } else if key == KEY_CRASH_BUTTON {
        read_crash_button().unwrap_or(false)
    } else {
        return 0;
    };
    let value = if enabled { "ON" } else { "OFF" };
    write_text(buffer, capacity, value)
}

unsafe extern "C" fn set_value(key: *const c_char, value: *const c_char) -> i32 {
    if key.is_null() || value.is_null() {
        return 0;
    }
    let key = CStr::from_ptr(key);
    let Some(enabled) = parse_toggle(CStr::from_ptr(value).to_str().unwrap_or("")) else {
        return 0;
    };
    if key == KEY_ENABLE {
        if let Err(error) = write_enable(enabled) {
            log::error!("ACES: MOD SETTINGS could not save enable={enabled}: {error}");
            return 0;
        }
        log::info!("ACES: MOD SETTINGS enable set to {enabled}");
        1
    } else if key == KEY_CRASH_BUTTON {
        if let Err(error) = write_crash_button(enabled) {
            log::error!("ACES: MOD SETTINGS could not save crash_button={enabled}: {error}");
            return 0;
        }
        crate::shipworks::set_crash_enabled(enabled);
        log::info!("ACES: MOD SETTINGS crash_button set to {enabled}");
        1
    } else {
        0
    }
}

pub(crate) unsafe fn write_text(buffer: *mut u8, capacity: usize, text: &str) -> usize {
    let bytes = text.as_bytes();
    let length = bytes.len().min(capacity);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, length);
    length
}

pub(crate) fn parse_toggle(text: &str) -> Option<bool> {
    match text.trim() {
        "ON" | "on" | "true" | "TRUE" | "1" => Some(true),
        "OFF" | "off" | "false" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

pub(crate) fn read_enable() -> Result<bool, String> {
    let text = fs::read_to_string(CONFIG_PATH).map_err(|error| error.to_string())?;
    let document: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    Ok(document
        .get("enable")
        .and_then(Value::as_bool)
        .unwrap_or(true))
}

pub(crate) fn read_crash_button() -> Result<bool, String> {
    let text = fs::read_to_string(CONFIG_PATH).map_err(|error| error.to_string())?;
    let document: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    Ok(document
        .get("crash_button")
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

pub(crate) fn write_enable(enabled: bool) -> Result<(), String> {
    write_bool("enable", enabled)
}

pub(crate) fn write_crash_button(enabled: bool) -> Result<(), String> {
    write_bool("crash_button", enabled)
}

fn write_bool(key: &str, enabled: bool) -> Result<(), String> {
    let mut document = match fs::read_to_string(CONFIG_PATH) {
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(|error| error.to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(error.to_string()),
    };
    let object = document
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    object.insert(key.into(), Value::Bool(enabled));
    let mut bytes = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    fs::write(CONFIG_PATH, bytes).map_err(|error| error.to_string())
}
