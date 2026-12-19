//! C ABI between the MOD SETTINGS handler and compatible mod settings providers.
//!
//! A compatible mod exports `hf_settings_provider_v5` returning a pointer to a
//! static [`ProviderV5`] manifest. The manifest declares its JSON config file and
//! controls; the handler discovers loaded modules, renders the tree, reads/writes
//! the config, formats/validates values and calls the optional live-apply hook.

pub use hf_settings_macros::HfSettingsManifest;
use std::ffi::{c_char, CStr};

/// Versioned export name looked up in every loaded module.
pub const PROVIDER_EXPORT: &CStr = c"hf_settings_provider_v5";
pub const ABI_VERSION: u32 = 5;

/// Entry kinds understood by the handler.
pub const CONTROL_TOGGLE: u32 = 0;
pub const CONTROL_TEXT: u32 = 1;
pub const CONTROL_GROUP: u32 = 2;
/// Decimal Windows virtual-key code (`0` disables the binding); the handler captures
/// the key when the control is clicked.
pub const CONTROL_KEY: u32 = 3;
/// One of a fixed list of string choices; the handler cycles on click.
pub const CONTROL_ENUM: u32 = 4;

/// Numeric storage/input format for `CONTROL_TEXT`.
pub const FORMAT_NUMBER: u32 = 0;
/// Comma-separated list of numbers stored as a JSON array.
pub const FORMAT_NUMBER_LIST: u32 = 1;

/// Allowed-character flags for text controls.
pub const ALLOW_DIGITS: u32 = 1 << 0;
pub const ALLOW_DOT: u32 = 1 << 1;
pub const ALLOW_COMMA: u32 = 1 << 2;
pub const ALLOW_MINUS: u32 = 1 << 3;

/// Entry behavior flags.
pub const ENTRY_RESTART_REQUIRED: u32 = 1 << 0;

/// One setting control or subdirectory declared by a provider manifest.
/// Strings are static, NUL-terminated UTF-8.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EntryV4 {
    /// Dot-separated JSON path and live-apply key for controls; null for groups.
    pub key: *const c_char,
    /// Human-readable label shown in the handler's button.
    pub label: *const c_char,
    /// One of `CONTROL_TOGGLE`, `CONTROL_TEXT`, `CONTROL_GROUP`, or `CONTROL_KEY`.
    pub kind: u32,
    /// `FORMAT_*` for `CONTROL_TEXT`; ignored otherwise.
    pub value_kind: u32,
    /// `ENTRY_*` behavior flags.
    pub flags: u32,
    /// Maximum text-field length for `CONTROL_TEXT`.
    pub max_len: u32,
    /// `ALLOW_*` bit mask for `CONTROL_TEXT`.
    pub allowed: u32,
    /// Maximum list items for `FORMAT_NUMBER_LIST`.
    pub max_items: u32,
    /// Inclusive numeric range for `CONTROL_TEXT` (also applies to list items).
    pub min_value: f32,
    pub max_value: f32,
    /// Textual default value in the handler's canonical format.
    pub default_value: *const c_char,
    /// `;`-separated choices for `CONTROL_ENUM`; null otherwise.
    pub choices: *const c_char,
    /// Optional `;`-separated legacy JSON paths read when `key` is absent/invalid.
    pub legacy_key: *const c_char,
    /// Child controls/groups for `CONTROL_GROUP`; null for controls.
    pub children: *const EntryV4,
    pub child_count: usize,
}

impl EntryV4 {
    pub const fn toggle(
        key: *const c_char,
        label: *const c_char,
        default_on: bool,
        restart: bool,
    ) -> Self {
        Self {
            key,
            label,
            kind: CONTROL_TOGGLE,
            value_kind: 0,
            flags: if restart { ENTRY_RESTART_REQUIRED } else { 0 },
            max_len: 0,
            allowed: 0,
            max_items: 0,
            min_value: f32::NEG_INFINITY,
            max_value: f32::INFINITY,
            default_value: if default_on {
                c"ON".as_ptr()
            } else {
                c"OFF".as_ptr()
            },
            choices: std::ptr::null(),
            legacy_key: std::ptr::null(),
            children: std::ptr::null(),
            child_count: 0,
        }
    }

    pub const fn keybind(
        key: *const c_char,
        label: *const c_char,
        default_value: *const c_char,
        restart: bool,
    ) -> Self {
        Self {
            key,
            label,
            kind: CONTROL_KEY,
            value_kind: 0,
            flags: if restart { ENTRY_RESTART_REQUIRED } else { 0 },
            max_len: 0,
            allowed: 0,
            max_items: 0,
            min_value: 0.0,
            max_value: 255.0,
            default_value,
            choices: std::ptr::null(),
            legacy_key: std::ptr::null(),
            children: std::ptr::null(),
            child_count: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub const fn text_number(
        key: *const c_char,
        label: *const c_char,
        default_value: *const c_char,
        max_len: u32,
        allowed: u32,
        min_value: f32,
        max_value: f32,
        restart: bool,
    ) -> Self {
        Self {
            key,
            label,
            kind: CONTROL_TEXT,
            value_kind: FORMAT_NUMBER,
            flags: if restart { ENTRY_RESTART_REQUIRED } else { 0 },
            max_len,
            allowed,
            max_items: 0,
            min_value,
            max_value,
            default_value,
            choices: std::ptr::null(),
            legacy_key: std::ptr::null(),
            children: std::ptr::null(),
            child_count: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub const fn text_number_list(
        key: *const c_char,
        label: *const c_char,
        default_value: *const c_char,
        max_len: u32,
        max_items: u32,
        allowed: u32,
        min_value: f32,
        max_value: f32,
        restart: bool,
    ) -> Self {
        Self {
            key,
            label,
            kind: CONTROL_TEXT,
            value_kind: FORMAT_NUMBER_LIST,
            flags: if restart { ENTRY_RESTART_REQUIRED } else { 0 },
            max_len,
            allowed,
            max_items,
            min_value,
            max_value,
            default_value,
            choices: std::ptr::null(),
            legacy_key: std::ptr::null(),
            children: std::ptr::null(),
            child_count: 0,
        }
    }

    pub const fn enum_choice(
        key: *const c_char,
        label: *const c_char,
        default_value: *const c_char,
        choices: *const c_char,
        restart: bool,
    ) -> Self {
        Self {
            key,
            label,
            kind: CONTROL_ENUM,
            value_kind: 0,
            flags: if restart { ENTRY_RESTART_REQUIRED } else { 0 },
            max_len: 0,
            allowed: 0,
            max_items: 0,
            min_value: f32::NEG_INFINITY,
            max_value: f32::INFINITY,
            default_value,
            choices,
            legacy_key: std::ptr::null(),
            children: std::ptr::null(),
            child_count: 0,
        }
    }

    pub const fn group(label: *const c_char, children: *const EntryV4, child_count: usize) -> Self {
        Self {
            key: std::ptr::null(),
            label,
            kind: CONTROL_GROUP,
            value_kind: 0,
            flags: 0,
            max_len: 0,
            allowed: 0,
            max_items: 0,
            min_value: f32::NEG_INFINITY,
            max_value: f32::INFINITY,
            default_value: std::ptr::null(),
            choices: std::ptr::null(),
            legacy_key: std::ptr::null(),
            children,
            child_count,
        }
    }

    pub const fn legacy(mut self, legacy_key: *const c_char) -> Self {
        self.legacy_key = legacy_key;
        self
    }
}

/// A compatible mod's settings manifest. Static for the process lifetime.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProviderV5 {
    pub abi_version: u32,
    pub struct_size: u32,
    /// Stable identifier, e.g. `"aces"` / `"hf_ally"`.
    pub id: *const c_char,
    /// Display name picked up by the handler's first page.
    pub name: *const c_char,
    /// JSON config file edited by the handler, e.g. `Modloader/config/ally.json`.
    pub config_path: *const c_char,
    pub entries: *const EntryV4,
    pub entry_count: usize,
    /// Optional runtime apply callback for non-restart controls. Receives the
    /// canonical value string and returns 1 on success, 0 to roll the config back.
    /// Uses the unwind ABI so the handler's `catch_unwind` boundary contains panics.
    pub apply: Option<unsafe extern "C-unwind" fn(key: *const c_char, value: *const c_char) -> i32>,
}

/// A `ProviderV5` wrapper that can be stored in a Rust `static`.
#[repr(transparent)]
pub struct StaticProvider(pub ProviderV5);

// SAFETY: provider tables are immutable process-lifetime data; callbacks are
// called on the game thread only.
unsafe impl Sync for StaticProvider {}

impl StaticProvider {
    pub const fn new(provider: ProviderV5) -> Self {
        Self(provider)
    }
}

/// Immutable entry table wrapper for storing raw-pointer entries in a `static`.
#[repr(transparent)]
pub struct StaticEntries<const N: usize>(pub [EntryV4; N]);

// SAFETY: entry tables are immutable process-lifetime data.
unsafe impl<const N: usize> Sync for StaticEntries<N> {}

/// Export a static provider manifest under the versioned symbol.
#[macro_export]
macro_rules! export_settings_provider {
    ($provider:ident) => {
        /// MOD SETTINGS provider manifest entry point.
        ///
        /// Safety: the returned pointer refers to a process-lifetime static table.
        #[no_mangle]
        pub extern "C" fn hf_settings_provider_v5() -> *const $crate::settings::ProviderV5 {
            &$provider.0
        }
    };
}

/// Parses the canonical ON/OFF toggle text accepted by the handler.
pub fn parse_toggle(text: &str) -> Option<bool> {
    match text.trim() {
        "ON" | "on" | "true" | "TRUE" | "1" => Some(true),
        "OFF" | "off" | "false" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

/// Parses a decimal Windows virtual-key code accepted by the handler.
pub fn parse_key_code(text: &str) -> Option<u32> {
    let code: u32 = text.trim().parse().ok()?;
    (code <= 0xff).then_some(code)
}

/// Parses one finite number (comma decimal separator allowed) within `min..=max`.
pub fn parse_number_in_range(text: &str, min: f32, max: f32) -> Option<f32> {
    let normalized = text.trim().replace(',', ".");
    if normalized.is_empty() {
        return None;
    }
    let value: f32 = normalized.parse().ok()?;
    (value.is_finite() && value >= min && value <= max).then_some(value)
}

/// Parses a comma-separated finite number list within `min..=max` and item cap.
pub fn parse_number_list(text: &str, max_items: usize, min: f32, max: f32) -> Option<Vec<f32>> {
    let mut values = Vec::new();
    for token in text.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if max_items != 0 && values.len() >= max_items {
            return None;
        }
        let value: f32 = token.parse().ok()?;
        if !value.is_finite() || value < min || value > max {
            return None;
        }
        values.push(value);
    }
    Some(values)
}

/// Returns the canonical displayed text for a finite number.
pub fn format_number(value: f32) -> String {
    value.to_string()
}

/// Returns the canonical displayed text for a number list.
pub fn format_number_list(values: &[f32]) -> String {
    values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Reads a manifest entry's static default text.
///
/// # Safety
/// `entry.default_value` must be null or point to static NUL-terminated UTF-8.
pub unsafe fn default_text(entry: &EntryV4) -> Option<&'static str> {
    if entry.default_value.is_null() {
        return None;
    }
    CStr::from_ptr(entry.default_value).to_str().ok()
}
