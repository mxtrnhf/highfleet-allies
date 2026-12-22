//! Provider manifest discovery and generic JSON-backed settings values.

use std::{
    collections::HashSet,
    ffi::{c_char, CStr, CString},
    fs::{self, OpenOptions},
    io::Write as _,
    panic::{catch_unwind, AssertUnwindSafe},
};

use hf_mod_support::{
    settings::{
        self, format_number, format_number_list, parse_key_code, parse_number_in_range,
        parse_number_list, parse_toggle, EntryV4, ProviderV5, ABI_VERSION, CONTROL_ENUM,
        CONTROL_GROUP, CONTROL_KEY, CONTROL_TEXT, CONTROL_TOGGLE, ENTRY_RESTART_REQUIRED,
        FORMAT_NUMBER, FORMAT_NUMBER_LIST,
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
    pub(crate) choices: Vec<String>,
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
    apply: Option<unsafe extern "C-unwind" fn(*const c_char, *const c_char) -> i32>,
}

#[derive(Clone, Debug)]
enum EntryValue {
    Toggle(bool),
    Key(u32),
    Number(f32),
    List(Vec<f32>),
    Enum(String),
}

pub(crate) unsafe fn discover_providers() -> Vec<ProviderInfo> {
    let mut providers = Vec::new();
    let mut seen_ids = HashSet::new();
    for address in standalone::find_exports(settings::PROVIDER_EXPORT) {
        let get_provider: extern "C" fn() -> *const ProviderV5 = std::mem::transmute(address);
        let pointer = match catch_unwind(AssertUnwindSafe(|| get_provider())) {
            Ok(pointer) => pointer,
            Err(_) => {
                log::error!("MOD SETTINGS: provider export at {address:#x} panicked; skipping");
                continue;
            }
        };
        if pointer.is_null() {
            continue;
        }
        let base = pointer as usize;
        let header_bytes = 2 * std::mem::size_of::<u32>();
        // SAFETY: `pointer` comes from the provider's export. Read header scalars through raw
        // unaligned reads only after checking the header span; never form `&ProviderV5` before
        // `abi_version` and `struct_size` are validated.
        if !hf_mod_support::memory::readable_span(base, header_bytes) {
            log::warn!("MOD SETTINGS: provider header at {address:#x} is unreadable");
            continue;
        }
        let abi_version = std::ptr::read_unaligned(base as *const u32);
        let struct_size = std::ptr::read_unaligned((base + 4) as *const u32);
        if abi_version != ABI_VERSION || struct_size < std::mem::size_of::<ProviderV5>() as u32 {
            log::warn!(
                "MOD SETTINGS: incompatible provider at {address:#x} (abi_version={abi_version}, struct_size={struct_size})"
            );
            continue;
        }
        if !hf_mod_support::memory::readable_span(base, std::mem::size_of::<ProviderV5>()) {
            log::warn!("MOD SETTINGS: provider table at {address:#x} is not fully readable");
            continue;
        }
        // SAFETY: full `ProviderV5` span is readable and layout-compatible for this ABI.
        let provider = &*pointer;
        if provider.id.is_null() || provider.name.is_null() || provider.config_path.is_null() {
            continue;
        }
        if provider.entry_count > MAX_CONTROLS_PER_PROVIDER
            || (provider.entry_count != 0
                && (provider.entries.is_null()
                    || !hf_mod_support::memory::readable_span(
                        provider.entries as usize,
                        provider.entry_count * std::mem::size_of::<EntryV4>(),
                    )))
        {
            log::warn!(
                "MOD SETTINGS: provider at {address:#x} has invalid entry table ({} entries)",
                provider.entry_count
            );
            continue;
        }
        let id = CStr::from_ptr(provider.id).to_string_lossy().into_owned();
        let name = CStr::from_ptr(provider.name).to_string_lossy().into_owned();
        let config_path = CStr::from_ptr(provider.config_path)
            .to_string_lossy()
            .into_owned();
        if id.is_empty() || config_path.is_empty() {
            log::warn!("MOD SETTINGS: provider at {address:#x} has empty id or config path");
            continue;
        }
        if !seen_ids.insert(id.clone()) {
            log::error!("MOD SETTINGS: duplicate provider id {id:?} at {address:#x}; skipping");
            continue;
        }
        let has_apply = provider.apply.is_some();
        let mut budget = ENTRY_BUDGET;
        let mut keys = HashSet::new();
        let entries = collect_entries(
            provider.entries,
            provider.entry_count,
            0,
            &mut budget,
            &id,
            has_apply,
            &mut keys,
        );
        providers.push(ProviderInfo {
            id,
            name,
            config_path,
            entries,
            apply: provider.apply,
        });
        if providers.len() >= MAX_PROVIDERS {
            log::warn!(
                "MOD SETTINGS: more than {MAX_PROVIDERS} providers loaded; ignoring the rest"
            );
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
    provider_id: &str,
    has_apply: bool,
    keys: &mut HashSet<String>,
) -> Vec<EntryInfo> {
    let mut entries = Vec::new();
    if pointer.is_null() || depth > MAX_ENTRY_DEPTH {
        if depth > MAX_ENTRY_DEPTH {
            log::warn!("MOD SETTINGS: {provider_id}: manifest nesting exceeds {MAX_ENTRY_DEPTH}");
        }
        return entries;
    }
    for index in 0..count {
        if *budget == 0 {
            log::warn!("MOD SETTINGS: {provider_id}: manifest entry budget exhausted");
            break;
        }
        *budget -= 1;
        let entry = &*pointer.add(index);
        if entry.label.is_null() {
            log::warn!("MOD SETTINGS: {provider_id}: skipping entry #{index} without a label");
            continue;
        }
        let label = CStr::from_ptr(entry.label).to_string_lossy().into_owned();
        let kind = match entry.kind {
            CONTROL_TOGGLE | CONTROL_TEXT | CONTROL_GROUP | CONTROL_KEY | CONTROL_ENUM => {
                entry.kind
            }
            other => {
                log::warn!(
                    "MOD SETTINGS: {provider_id}: skipping {label:?} with unknown control kind {other}"
                );
                continue;
            }
        };
        if kind == CONTROL_GROUP {
            let children = collect_entries(
                entry.children,
                entry.child_count,
                depth + 1,
                budget,
                provider_id,
                has_apply,
                keys,
            );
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
                choices: Vec::new(),
                legacy_keys: Vec::new(),
                restart_required: false,
                children,
            });
            continue;
        }
        if entry.key.is_null() || entry.default_value.is_null() {
            log::warn!("MOD SETTINGS: {provider_id}: skipping {label:?} without key/default");
            continue;
        }
        let value_kind = if kind == CONTROL_TEXT {
            match entry.value_kind {
                FORMAT_NUMBER | FORMAT_NUMBER_LIST => entry.value_kind,
                other => {
                    log::warn!(
                        "MOD SETTINGS: {provider_id}: skipping {label:?} with unknown text format {other}"
                    );
                    continue;
                }
            }
        } else {
            0
        };
        let key_text = CStr::from_ptr(entry.key).to_string_lossy().into_owned();
        if !keys.insert(key_text.clone()) {
            log::error!(
                "MOD SETTINGS: {provider_id}: duplicate control key {key_text:?} for {label:?}; skipping"
            );
            continue;
        }
        if path_parts(&key_text).is_none() {
            log::error!(
                "MOD SETTINGS: {provider_id}: invalid control key path {key_text:?} for {label:?}; skipping"
            );
            continue;
        }
        let default_value = CStr::from_ptr(entry.default_value)
            .to_string_lossy()
            .into_owned();
        let choices = if entry.choices.is_null() {
            Vec::new()
        } else {
            CStr::from_ptr(entry.choices)
                .to_string_lossy()
                .split(';')
                .map(str::trim)
                .filter(|choice| !choice.is_empty())
                .map(str::to_owned)
                .collect()
        };
        if kind == CONTROL_ENUM && choices.is_empty() {
            log::error!(
                "MOD SETTINGS: {provider_id}: skipping {label:?} ({key_text}): enum has no choices"
            );
            continue;
        }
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
        if legacy_keys.iter().any(|path| path_parts(path).is_none()) {
            log::error!(
                "MOD SETTINGS: {provider_id}: invalid legacy path for {key_text:?}; skipping"
            );
            continue;
        }
        let info = EntryInfo {
            key: Some(CStr::from_ptr(entry.key).to_owned()),
            label: label.clone(),
            kind,
            value_kind,
            max_len: entry.max_len as usize,
            allowed: entry.allowed,
            max_items: entry.max_items as usize,
            min_value: entry.min_value,
            max_value: entry.max_value,
            default_value,
            choices,
            legacy_keys,
            restart_required: entry.flags & ENTRY_RESTART_REQUIRED != 0,
            children: Vec::new(),
        };
        if let Err(reason) = validate_entry(&info, has_apply) {
            log::error!("MOD SETTINGS: {provider_id}: skipping {label:?} ({key_text}): {reason}");
            continue;
        }
        entries.push(info);
    }
    entries
}

fn validate_entry(entry: &EntryInfo, has_apply: bool) -> Result<(), String> {
    if !entry.restart_required && !has_apply {
        return Err("non-restart control needs a provider apply hook".into());
    }
    if entry.kind == CONTROL_TEXT {
        if entry.max_len == 0 {
            return Err("text control max_len must be non-zero".into());
        }
        if entry.min_value.is_nan() || entry.max_value.is_nan() || entry.min_value > entry.max_value
        {
            return Err("invalid numeric range".into());
        }
        if entry.value_kind == FORMAT_NUMBER_LIST && entry.max_items == 0 {
            return Err("number-list max_items must be non-zero".into());
        }
    }
    parse_entry_value(entry, &entry.default_value)?;
    Ok(())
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
    let document = load_read_document(provider);
    format_entry_from_document(entry, &document)
}

pub(crate) fn provider_values(provider: &ProviderInfo, entries: &[EntryInfo]) -> Vec<String> {
    let document = load_read_document(provider);
    entries
        .iter()
        .map(|entry| {
            if entry.kind == CONTROL_GROUP {
                String::new()
            } else {
                format_entry_from_document(entry, &document)
            }
        })
        .collect()
}

fn load_read_document(provider: &ProviderInfo) -> Value {
    match config_document(provider) {
        Ok(document) => document,
        Err(error) => {
            log::warn!(
                "MOD SETTINGS: {}: could not read {} ({error}); using defaults",
                provider.id,
                provider.config_path
            );
            Value::Object(Map::new())
        }
    }
}

fn format_entry_from_document(entry: &EntryInfo, document: &Value) -> String {
    let value = read_entry_value_from_doc(entry, document);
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
    let snapshot = config_snapshot(provider)?;
    let mut new_document = snapshot.document.clone();
    prepare_parent_blocks(provider, key_text, &snapshot.document, &mut new_document);
    set_json_path(&mut new_document, key_text, value_to_json(entry, &parsed))?;
    write_snapshot(provider, &new_document)?;
    let canonical = format_entry_value(entry, &parsed);
    if !entry.restart_required {
        if let Some(apply) = provider.apply {
            let Ok(value_c) = CString::new(canonical.as_str()) else {
                if let Err(error) = restore_snapshot(provider, &snapshot) {
                    log::error!(
                        "MOD SETTINGS: config rollback failed for {}: {error}",
                        provider.id
                    );
                }
                return Err("value contains NUL".into());
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| unsafe {
                apply(key.as_ptr(), value_c.as_ptr())
            }));
            let accepted = match outcome {
                Ok(result) => result > 0,
                Err(_) => {
                    log::error!(
                        "MOD SETTINGS: {} apply panic for {:?}",
                        provider.id,
                        entry.label
                    );
                    false
                }
            };
            if !accepted {
                if let Err(error) = restore_snapshot(provider, &snapshot) {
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

struct ConfigSnapshot {
    document: Value,
    raw: Option<Vec<u8>>,
}

fn config_snapshot(provider: &ProviderInfo) -> Result<ConfigSnapshot, String> {
    match fs::read(&provider.config_path) {
        Ok(bytes) => {
            let document: Value =
                serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            Ok(ConfigSnapshot {
                document,
                raw: Some(bytes),
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ConfigSnapshot {
            document: Value::Object(Map::new()),
            raw: None,
        }),
        Err(error) => Err(error.to_string()),
    }
}

fn config_document(provider: &ProviderInfo) -> Result<Value, String> {
    config_snapshot(provider).map(|snapshot| snapshot.document)
}

fn write_snapshot(provider: &ProviderInfo, document: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(document).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    write_bytes_atomic(&provider.config_path, &bytes)
}

fn write_bytes_atomic(path: &str, bytes: &[u8]) -> Result<(), String> {
    static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = format!("{path}.{}.{sequence}.tmp", std::process::id());
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&temp)
        .map_err(|error| error.to_string())?;
    let write_result = file
        .write_all(bytes)
        .and_then(|_| file.flush())
        .and_then(|_| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    Ok(())
}

fn restore_snapshot(provider: &ProviderInfo, snapshot: &ConfigSnapshot) -> Result<(), String> {
    match &snapshot.raw {
        Some(bytes) => write_bytes_atomic(&provider.config_path, bytes),
        None => match fs::remove_file(&provider.config_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        },
    }
}

fn parse_entry_value(entry: &EntryInfo, text: &str) -> Result<EntryValue, String> {
    match entry.kind {
        CONTROL_TOGGLE => parse_toggle(text)
            .map(EntryValue::Toggle)
            .ok_or_else(|| format!("invalid toggle {text:?}")),
        CONTROL_KEY => parse_key_code(text)
            .map(EntryValue::Key)
            .ok_or_else(|| format!("invalid key {text:?}")),
        CONTROL_TEXT => match entry.value_kind {
            FORMAT_NUMBER => parse_number_in_range(text, entry.min_value, entry.max_value)
                .map(EntryValue::Number)
                .ok_or_else(|| format!("invalid number {text:?}")),
            FORMAT_NUMBER_LIST => {
                parse_number_list(text, entry.max_items, entry.min_value, entry.max_value)
                    .map(EntryValue::List)
                    .ok_or_else(|| format!("invalid number list {text:?}"))
            }
            _ => Err("unsupported text format".into()),
        },
        CONTROL_ENUM => {
            if entry.choices.iter().any(|choice| choice == text) {
                Ok(EntryValue::Enum(text.to_string()))
            } else {
                Err(format!("invalid choice {text:?}"))
            }
        }
        _ => Err("entry is not a control".into()),
    }
}

fn format_entry_value(entry: &EntryInfo, value: &EntryValue) -> String {
    match (entry.kind, value) {
        (CONTROL_TOGGLE, EntryValue::Toggle(enabled)) => {
            if *enabled { "ON" } else { "OFF" }.to_string()
        }
        (CONTROL_KEY, EntryValue::Key(code)) => code.to_string(),
        (CONTROL_TEXT, EntryValue::Number(number)) => format_number(*number),
        (CONTROL_TEXT, EntryValue::List(values)) => format_number_list(values),
        (CONTROL_ENUM, EntryValue::Enum(choice)) => choice.clone(),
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
        (CONTROL_ENUM, EntryValue::Enum(choice)) => Value::String(choice.clone()),
        _ => Value::Null,
    }
}

fn in_range(entry: &EntryInfo, value: f32) -> bool {
    value.is_finite() && value >= entry.min_value && value <= entry.max_value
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
                .filter(|number| in_range(entry, *number))
                .map(EntryValue::Number),
            FORMAT_NUMBER_LIST => json.as_array().map(|array| {
                let mut values = Vec::new();
                for item in array {
                    if entry.max_items != 0 && values.len() >= entry.max_items {
                        log::warn!(
                            "MOD SETTINGS: {:?} has more than {} list items; ignoring extras",
                            entry.label,
                            entry.max_items
                        );
                        break;
                    }
                    let Some(number) = item.as_f64().map(|number| number as f32) else {
                        log::warn!(
                            "MOD SETTINGS: {:?} list has a non-numeric item; ignoring it",
                            entry.label
                        );
                        continue;
                    };
                    if !in_range(entry, number) {
                        log::warn!(
                            "MOD SETTINGS: {:?} list item {number} is out of range; ignoring it",
                            entry.label
                        );
                        continue;
                    }
                    values.push(number);
                }
                EntryValue::List(values)
            }),
            _ => None,
        },
        CONTROL_ENUM => json
            .as_str()
            .filter(|choice| entry.choices.iter().any(|allowed| allowed == choice))
            .map(|choice| EntryValue::Enum(choice.to_string())),
        _ => None,
    }
}

fn read_entry_value_from_doc(entry: &EntryInfo, document: &Value) -> EntryValue {
    if let Some(key) = entry.key.as_ref() {
        if let Ok(key_text) = key.to_str() {
            if let Some(json) = get_json_path(document, key_text) {
                if let Some(value) = json_to_entry_value(entry, json) {
                    return value;
                }
            }
        }
    }
    for legacy in &entry.legacy_keys {
        if let Some(json) = get_json_path(document, legacy) {
            if let Some(value) = json_to_entry_value(entry, json) {
                return value;
            }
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
        CONTROL_ENUM => EntryValue::Enum(entry.default_value.clone()),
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
