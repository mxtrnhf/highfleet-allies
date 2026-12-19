//! Provider manifest discovery and generic JSON-backed settings values.

use std::{
    ffi::{c_char, CStr, CString},
    fs,
};

use hf_mod_support::{
    settings::{
        self, EntryV4, ProviderV4, ABI_VERSION, CONTROL_GROUP, CONTROL_KEY, CONTROL_TEXT,
        CONTROL_TOGGLE, ENTRY_RESTART_REQUIRED, FORMAT_NUMBER, FORMAT_NUMBER_LIST,
    },
    standalone,
};
use serde_json::{Map, Value};

const MAX_PROVIDERS: usize = 32;
const MAX_CONTROLS_PER_PROVIDER: usize = 32;
const MAX_ENTRY_DEPTH: usize = 8;
const ENTRY_BUDGET: usize = 128;

#[derive(Clone)]
pub(crate) struct EntryInfo {
    pub(crate) key: Option<CString>,
    pub(crate) label: String,
    pub(crate) kind: u32,
    pub(crate) value_kind: u32,
    pub(crate) max_len: usize,
    pub(crate) allowed: u32,
    pub(crate) max_items: usize,
    pub(crate) min_value: f32,
    pub(crate) max_value: f32,
    pub(crate) default_value: String,
    pub(crate) legacy_keys: Vec<String>,
    pub(crate) restart_required: bool,
    pub(crate) children: Vec<EntryInfo>,
}

#[derive(Clone)]
pub(crate) struct ProviderInfo {
    pub(crate) id: String,
    pub(crate) name: String,
    config_path: String,
    pub(crate) entries: Vec<EntryInfo>,
    apply: Option<unsafe extern "C" fn(*const c_char, *const c_char) -> i32>,
}

#[derive(Clone, Debug)]
enum EntryValue {
    Toggle(bool),
    Key(u32),
    Number(f32),
    List(Vec<f32>),
}

pub(crate) unsafe fn discover_providers() -> Vec<ProviderInfo> {
    let mut providers = Vec::new();
    for address in standalone::find_exports(settings::PROVIDER_EXPORT) {
        let get_provider: extern "C" fn() -> *const ProviderV4 = std::mem::transmute(address);
        let pointer = get_provider();
        if pointer.is_null() {
            continue;
        }
        let provider = &*pointer;
        if provider.abi_version != ABI_VERSION
            || provider.struct_size < std::mem::size_of::<ProviderV4>() as u32
        {
            log::warn!("MOD SETTINGS: incompatible provider at {address:#x}");
            continue;
        }
        if provider.id.is_null() || provider.name.is_null() || provider.config_path.is_null() {
            continue;
        }
        if provider.entry_count > MAX_CONTROLS_PER_PROVIDER
            || (provider.entry_count != 0 && provider.entries.is_null())
        {
            continue;
        }
        let id = CStr::from_ptr(provider.id).to_string_lossy().into_owned();
        let name = CStr::from_ptr(provider.name).to_string_lossy().into_owned();
        let config_path = CStr::from_ptr(provider.config_path)
            .to_string_lossy()
            .into_owned();
        if config_path.is_empty() {
            continue;
        }
        let mut budget = ENTRY_BUDGET;
        let entries = collect_entries(provider.entries, provider.entry_count, 0, &mut budget);
        providers.push(ProviderInfo {
            id,
            name,
            config_path,
            entries,
            apply: provider.apply,
        });
        if providers.len() >= MAX_PROVIDERS {
            break;
        }
    }
    providers.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    providers
}

unsafe fn collect_entries(
    pointer: *const EntryV4,
    count: usize,
    depth: usize,
    budget: &mut usize,
) -> Vec<EntryInfo> {
    let mut entries = Vec::new();
    if pointer.is_null() || depth > MAX_ENTRY_DEPTH {
        return entries;
    }
    for index in 0..count {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let entry = &*pointer.add(index);
        if entry.label.is_null() {
            continue;
        }
        let label = CStr::from_ptr(entry.label).to_string_lossy().into_owned();
        let kind = match entry.kind {
            CONTROL_TOGGLE | CONTROL_TEXT | CONTROL_GROUP | CONTROL_KEY => entry.kind,
            _ => continue,
        };
        if kind == CONTROL_GROUP {
            let children = collect_entries(entry.children, entry.child_count, depth + 1, budget);
            entries.push(EntryInfo {
                key: None,
                label,
                kind,
                value_kind: 0,
                max_len: 0,
                allowed: 0,
                max_items: 0,
                min_value: f32::NEG_INFINITY,
                max_value: f32::INFINITY,
                default_value: String::new(),
                legacy_keys: Vec::new(),
                restart_required: false,
                children,
            });
            continue;
        }
        if entry.key.is_null() || entry.default_value.is_null() {
            continue;
        }
        let value_kind = if kind == CONTROL_TEXT {
            match entry.value_kind {
                FORMAT_NUMBER | FORMAT_NUMBER_LIST => entry.value_kind,
                _ => continue,
            }
        } else {
            0
        };
        let default_value = CStr::from_ptr(entry.default_value)
            .to_string_lossy()
            .into_owned();
        let legacy_keys = if entry.legacy_key.is_null() {
            Vec::new()
        } else {
            CStr::from_ptr(entry.legacy_key)
                .to_string_lossy()
                .split(';')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let info = EntryInfo {
            key: Some(CStr::from_ptr(entry.key).to_owned()),
            label,
            kind,
            value_kind,
            max_len: entry.max_len as usize,
            allowed: entry.allowed,
            max_items: entry.max_items as usize,
            min_value: entry.min_value,
            max_value: entry.max_value,
            default_value,
            legacy_keys,
            restart_required: entry.flags & ENTRY_RESTART_REQUIRED != 0,
            children: Vec::new(),
        };
        if parse_entry_value(&info, &info.default_value).is_err() {
            log::warn!(
                "MOD SETTINGS: skipping entry {:?} with invalid default",
                info.label
            );
            continue;
        }
        entries.push(info);
    }
    entries
}

pub(crate) fn resolve_entries<'a>(
    provider: &'a ProviderInfo,
    path: &[usize],
) -> Option<&'a [EntryInfo]> {
    let mut entries = provider.entries.as_slice();
    for &index in path {
        let entry = entries.get(index)?;
        if entry.kind != CONTROL_GROUP {
            return None;
        }
        entries = entry.children.as_slice();
    }
    Some(entries)
}

pub(crate) fn current_entries(provider: &ProviderInfo, path: &[usize]) -> Vec<EntryInfo> {
    resolve_entries(provider, path).unwrap_or(&[]).to_vec()
}

pub(crate) fn provider_value(provider: &ProviderInfo, entry: &EntryInfo) -> String {
    let Some(key) = entry.key.as_ref() else {
        return String::new();
    };
    if key.to_bytes().is_empty() {
        return String::new();
    }
    let document = config_document(provider).unwrap_or_else(|_| Value::Object(Map::new()));
    let value = read_entry_value_from_doc(entry, &document);
    format_entry_value(entry, &value)
}

pub(crate) unsafe fn apply_entry_value(
    provider: &ProviderInfo,
    entry: &EntryInfo,
    input: &str,
) -> Result<String, String> {
    let key = entry
        .key
        .as_ref()
        .ok_or_else(|| "entry has no key".to_string())?;
    let key_text = key
        .to_str()
        .map_err(|_| "entry key is not UTF-8".to_string())?;
    let parsed = parse_entry_value(entry, input)?;
    let old_document = config_document(provider)?;
    let mut new_document = old_document.clone();
    prepare_parent_blocks(provider, key_text, &old_document, &mut new_document);
    set_json_path(&mut new_document, key_text, value_to_json(entry, &parsed))?;
    write_document(provider, &new_document)?;
    let canonical = format_entry_value(entry, &parsed);
    if !entry.restart_required {
        if let Some(apply) = provider.apply {
            let Ok(value_c) = CString::new(canonical.as_str()) else {
                return Err("value contains NUL".into());
            };
            let result = apply(key.as_ptr(), value_c.as_ptr());
            if result <= 0 {
                if let Err(error) = write_document(provider, &old_document) {
                    log::error!(
                        "MOD SETTINGS: config rollback failed for {}: {error}",
                        provider.id
                    );
                }
                return Err(format!("{} rejected {}", provider.id, entry.label));
            }
        }
    }
    Ok(canonical)
}

fn config_document(provider: &ProviderInfo) -> Result<Value, String> {
    match fs::read_to_string(&provider.config_path) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(error) => Err(error.to_string()),
    }
}

fn write_document(provider: &ProviderInfo, document: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(document).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    fs::write(&provider.config_path, bytes).map_err(|error| error.to_string())
}

fn parse_entry_value(entry: &EntryInfo, text: &str) -> Result<EntryValue, String> {
    match entry.kind {
        CONTROL_TOGGLE => parse_toggle(text)
            .map(EntryValue::Toggle)
            .ok_or_else(|| format!("invalid toggle {text:?}")),
        CONTROL_KEY => {
            let code: u32 = text
                .trim()
                .parse()
                .map_err(|_| format!("invalid key {text:?}"))?;
            if code > 0xff {
                return Err(format!("key code out of range: {text:?}"));
            }
            Ok(EntryValue::Key(code))
        }
        CONTROL_TEXT => match entry.value_kind {
            FORMAT_NUMBER => parse_number(entry, text).map(EntryValue::Number),
            FORMAT_NUMBER_LIST => parse_number_list(entry, text).map(EntryValue::List),
            _ => Err("unsupported text format".into()),
        },
        _ => Err("entry is not a control".into()),
    }
}

fn parse_toggle(text: &str) -> Option<bool> {
    match text.trim() {
        "ON" | "on" | "true" | "TRUE" | "1" => Some(true),
        "OFF" | "off" | "false" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

fn parse_number(entry: &EntryInfo, text: &str) -> Result<f32, String> {
    let normalized = text.trim().replace(',', ".");
    if normalized.is_empty() {
        return Err("number is empty".into());
    }
    let value: f32 = normalized
        .parse()
        .map_err(|_| format!("invalid number {text:?}"))?;
    validate_number(entry, value, text)?;
    Ok(value)
}

fn parse_number_list(entry: &EntryInfo, text: &str) -> Result<Vec<f32>, String> {
    let mut values = Vec::new();
    for token in text.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if entry.max_items != 0 && values.len() >= entry.max_items {
            return Err(format!("at most {} values are supported", entry.max_items));
        }
        let value: f32 = token
            .parse()
            .map_err(|_| format!("invalid number {token:?}"))?;
        validate_number(entry, value, token)?;
        values.push(value);
    }
    Ok(values)
}

fn validate_number(entry: &EntryInfo, value: f32, text: &str) -> Result<(), String> {
    if !value.is_finite() {
        return Err(format!("number must be finite: {text:?}"));
    }
    if value < entry.min_value || value > entry.max_value {
        return Err(format!("number out of range: {text:?}"));
    }
    Ok(())
}

fn format_entry_value(entry: &EntryInfo, value: &EntryValue) -> String {
    match (entry.kind, value) {
        (CONTROL_TOGGLE, EntryValue::Toggle(enabled)) => {
            if *enabled { "ON" } else { "OFF" }.to_string()
        }
        (CONTROL_KEY, EntryValue::Key(code)) => code.to_string(),
        (CONTROL_TEXT, EntryValue::Number(number)) => number.to_string(),
        (CONTROL_TEXT, EntryValue::List(values)) => values
            .iter()
            .map(f32::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

fn value_to_json(entry: &EntryInfo, value: &EntryValue) -> Value {
    match (entry.kind, value) {
        (CONTROL_TOGGLE, EntryValue::Toggle(enabled)) => Value::Bool(*enabled),
        (CONTROL_KEY, EntryValue::Key(code)) => Value::from(*code),
        (CONTROL_TEXT, EntryValue::Number(number)) => Value::from(*number),
        (CONTROL_TEXT, EntryValue::List(values)) => {
            Value::Array(values.iter().map(|v| Value::from(*v)).collect())
        }
        _ => Value::Null,
    }
}

fn json_to_entry_value(entry: &EntryInfo, json: &Value) -> Option<EntryValue> {
    match entry.kind {
        CONTROL_TOGGLE => json.as_bool().map(EntryValue::Toggle),
        CONTROL_KEY => json
            .as_u64()
            .and_then(|code| u32::try_from(code).ok())
            .filter(|code| *code <= 0xff)
            .map(EntryValue::Key),
        CONTROL_TEXT => match entry.value_kind {
            FORMAT_NUMBER => json
                .as_f64()
                .map(|number| number as f32)
                .filter(|number| validate_number(entry, *number, "").is_ok())
                .map(EntryValue::Number),
            FORMAT_NUMBER_LIST => json.as_array().map(|array| {
                let mut values = Vec::new();
                for item in array {
                    if entry.max_items != 0 && values.len() >= entry.max_items {
                        break;
                    }
                    let Some(number) = item.as_f64().map(|number| number as f32) else {
                        continue;
                    };
                    if validate_number(entry, number, "").is_ok() {
                        values.push(number);
                    }
                }
                EntryValue::List(values)
            }),
            _ => None,
        },
        _ => None,
    }
}

fn read_entry_value_from_doc(entry: &EntryInfo, document: &Value) -> EntryValue {
    let Some(key) = entry.key.as_ref() else {
        return default_entry_value(entry);
    };
    if let Ok(key_text) = key.to_str() {
        if let Some(json) = get_json_path(document, key_text) {
            return json_to_entry_value(entry, json).unwrap_or_else(|| default_entry_value(entry));
        }
    }
    for legacy in &entry.legacy_keys {
        if let Some(json) = get_json_path(document, legacy) {
            return json_to_entry_value(entry, json).unwrap_or_else(|| default_entry_value(entry));
        }
    }
    default_entry_value(entry)
}

fn default_entry_value(entry: &EntryInfo) -> EntryValue {
    parse_entry_value(entry, &entry.default_value).unwrap_or_else(|_| match entry.kind {
        CONTROL_TOGGLE => EntryValue::Toggle(false),
        CONTROL_KEY => EntryValue::Key(0),
        CONTROL_TEXT => match entry.value_kind {
            FORMAT_NUMBER_LIST => EntryValue::List(Vec::new()),
            _ => EntryValue::Number(0.0),
        },
        _ => EntryValue::Toggle(false),
    })
}

fn prepare_parent_blocks(
    provider: &ProviderInfo,
    key_path: &str,
    old_document: &Value,
    new_document: &mut Value,
) {
    let Some(parts) = path_parts(key_path) else {
        return;
    };
    if parts.len() <= 1 {
        return;
    }
    for depth in 1..parts.len() {
        let prefix = parts[..depth].join(".");
        let existing = get_json_path(new_document, &prefix);
        let needs_seed = match existing {
            Some(Value::Object(_)) => false,
            Some(_) => true,
            None => has_legacy_sibling(provider, &prefix),
        };
        if !needs_seed {
            continue;
        }
        let mut siblings = Vec::new();
        collect_direct_siblings(&provider.entries, &prefix, &mut siblings);
        let mut object = Map::new();
        for sibling in siblings {
            let Some(sibling_key) = sibling.key.as_ref() else {
                continue;
            };
            let Ok(sibling_text) = sibling_key.to_str() else {
                continue;
            };
            let prefix_dot = format!("{prefix}.");
            let Some(suffix) = sibling_text.strip_prefix(&prefix_dot) else {
                continue;
            };
            if suffix.contains('.') {
                continue;
            }
            let value = read_entry_value_from_doc(sibling, old_document);
            object.insert(suffix.to_string(), value_to_json(sibling, &value));
        }
        if set_json_path(new_document, &prefix, Value::Object(object)).is_err() {
            continue;
        }
    }
}

fn has_legacy_sibling(provider: &ProviderInfo, prefix: &str) -> bool {
    let mut siblings = Vec::new();
    collect_direct_siblings(&provider.entries, prefix, &mut siblings);
    siblings.iter().any(|entry| !entry.legacy_keys.is_empty())
}

fn collect_direct_siblings<'a>(
    entries: &'a [EntryInfo],
    prefix: &str,
    siblings: &mut Vec<&'a EntryInfo>,
) {
    let prefix_dot = format!("{prefix}.");
    for entry in entries {
        if entry.kind == CONTROL_GROUP {
            collect_direct_siblings(&entry.children, prefix, siblings);
            continue;
        }
        let Some(key) = entry.key.as_ref() else {
            continue;
        };
        let Ok(key_text) = key.to_str() else {
            continue;
        };
        let Some(suffix) = key_text.strip_prefix(&prefix_dot) else {
            continue;
        };
        if !suffix.is_empty() && !suffix.contains('.') {
            siblings.push(entry);
        }
    }
}

fn path_parts(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() {
        return None;
    }
    let parts: Vec<&str> = path.split('.').collect();
    if parts.iter().any(|part| part.is_empty()) {
        None
    } else {
        Some(parts)
    }
}

fn get_json_path<'a>(document: &'a Value, path: &str) -> Option<&'a Value> {
    let parts = path_parts(path)?;
    let mut value = document;
    for part in parts {
        value = value.as_object()?.get(part)?;
    }
    Some(value)
}

fn set_json_path(document: &mut Value, path: &str, leaf: Value) -> Result<(), String> {
    let parts = path_parts(path).ok_or_else(|| format!("invalid JSON path {path:?}"))?;
    set_json_path_parts(document, &parts, leaf)
}

fn set_json_path_parts(value: &mut Value, parts: &[&str], leaf: Value) -> Result<(), String> {
    let Some(first) = parts.first() else {
        return Err("empty JSON path".into());
    };
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    let object = value
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    if parts.len() == 1 {
        object.insert((*first).to_string(), leaf);
        return Ok(());
    }
    let child = object
        .entry((*first).to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    set_json_path_parts(child, &parts[1..], leaf)
}
