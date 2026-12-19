//! C ABI between the MOD SETTINGS handler and compatible mod settings providers.
//!
//! A compatible mod exports `hf_settings_provider_v3` returning a pointer to a
//! static [`ProviderV3`]. The handler discovers loaded modules by that export,
//! lists each provider's own display name, and renders its declared control tree,
//! including nested subdirectories (`CONTROL_GROUP`) and key-binding controls
//! (`CONTROL_KEY`).

use std::ffi::{c_char, CStr};

/// Versioned export name looked up in every loaded module.
pub const PROVIDER_EXPORT: &CStr = c"hf_settings_provider_v3";
pub const ABI_VERSION: u32 = 3;

/// Entry kinds understood by the handler.
pub const CONTROL_TOGGLE: u32 = 0;
pub const CONTROL_TEXT: u32 = 1;
pub const CONTROL_GROUP: u32 = 2;
/// Decimal Windows virtual-key code (`0` disables the binding); the handler captures
/// the key when the control is clicked.
pub const CONTROL_KEY: u32 = 3;

/// Allowed-character flags for text controls.
pub const ALLOW_DIGITS: u32 = 1 << 0;
pub const ALLOW_DOT: u32 = 1 << 1;
pub const ALLOW_COMMA: u32 = 1 << 2;
pub const ALLOW_MINUS: u32 = 1 << 3;

/// Entry behavior flags.
pub const ENTRY_RESTART_REQUIRED: u32 = 1 << 0;

/// One setting control or subdirectory declared by a provider.
/// Strings are static, NUL-terminated UTF-8.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EntryV3 {
    /// Stable provider-local key for controls; null for groups.
    pub key: *const c_char,
    /// Human-readable label shown in the handler's button.
    pub label: *const c_char,
    /// One of `CONTROL_TOGGLE`, `CONTROL_TEXT`, `CONTROL_GROUP`, or `CONTROL_KEY`.
    pub kind: u32,
    /// Maximum text-field length for `CONTROL_TEXT`.
    pub max_len: u32,
    /// `ALLOW_*` bit mask for `CONTROL_TEXT`.
    pub allowed: u32,
    /// `ENTRY_*` behavior flags.
    pub flags: u32,
    /// Child controls/groups for `CONTROL_GROUP`; null for controls.
    pub children: *const EntryV3,
    pub child_count: usize,
}

/// A compatible mod's settings provider table. Static for the process lifetime.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProviderV3 {
    pub abi_version: u32,
    pub struct_size: u32,
    /// Stable identifier, e.g. `"aces"` / `"hf_ally"`.
    pub id: *const c_char,
    /// Display name picked up by the handler's first page.
    pub name: *const c_char,
    pub entries: *const EntryV3,
    pub entry_count: usize,
    /// Writes the current display value as UTF-8 into `buffer` (capacity bytes) and
    /// returns the byte count. Toggles return `"ON"` or `"OFF"`; key controls return
    /// the decimal virtual-key code.
    pub get_value: unsafe extern "C" fn(
        key: *const c_char,
        buffer: *mut u8,
        capacity: usize,
    ) -> usize,
    /// Applies one value (toggles: `"ON"` / `"OFF"`; text controls: the entered text;
    /// key controls: the decimal virtual-key code).
    /// Returns 1 on success, 0 when rejected/invalid.
    pub set_value: unsafe extern "C" fn(key: *const c_char, value: *const c_char) -> i32,
}

/// A `ProviderV3` wrapper that can be stored in a Rust `static`.
#[repr(transparent)]
pub struct StaticProvider(pub ProviderV3);

// SAFETY: provider tables are immutable process-lifetime data; callbacks are
// called on the game thread only.
unsafe impl Sync for StaticProvider {}

impl StaticProvider {
    pub const fn new(provider: ProviderV3) -> Self {
        Self(provider)
    }
}

/// Immutable entry table wrapper for storing raw-pointer entries in a `static`.
#[repr(transparent)]
pub struct StaticEntries<const N: usize>(pub [EntryV3; N]);

// SAFETY: entry tables are immutable process-lifetime data.
unsafe impl<const N: usize> Sync for StaticEntries<N> {}

/// Export a static provider table under the versioned symbol.
#[macro_export]
macro_rules! export_settings_provider {
    ($provider:ident) => {
        /// MOD SETTINGS provider entry point.
        ///
        /// Safety: the returned pointer refers to a process-lifetime static table.
        #[no_mangle]
        pub extern "C" fn hf_settings_provider_v3() -> *const $crate::settings::ProviderV3 {
            &$provider.0
        }
    };
}
