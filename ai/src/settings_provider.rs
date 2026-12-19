//! MOD SETTINGS manifest for `hf_ai.json`.

use std::ffi::CStr;

use hf_mod_support::settings::{EntryV4, ProviderV4, StaticEntries, StaticProvider, ABI_VERSION};

const KEY_ENABLED: &CStr = c"enabled";
const KEY_LOG_PANIC: &CStr = c"logging.log_panic";
const KEY_FLARES: &CStr = c"ai_flares.enabled";
const KEY_TACTICS: &CStr = c"tactics.enabled";

static ENTRIES: StaticEntries<4> = StaticEntries([
    EntryV4::toggle(KEY_ENABLED.as_ptr(), c"ENABLED".as_ptr(), true, true),
    EntryV4::toggle(KEY_LOG_PANIC.as_ptr(), c"LOG PANIC".as_ptr(), false, true)
        .legacy(c"ai_flares.log_panic".as_ptr()),
    EntryV4::toggle(KEY_FLARES.as_ptr(), c"FLARES".as_ptr(), true, true),
    EntryV4::toggle(KEY_TACTICS.as_ptr(), c"MANEUVERS".as_ptr(), true, true),
]);

static PROVIDER: StaticProvider = StaticProvider::new(ProviderV4 {
    abi_version: ABI_VERSION,
    struct_size: std::mem::size_of::<ProviderV4>() as u32,
    id: c"hf_ai".as_ptr(),
    name: c"COMBAT AI".as_ptr(),
    config_path: c"Modloader/config/hf_ai.json".as_ptr(),
    entries: ENTRIES.0.as_ptr(),
    entry_count: ENTRIES.0.len(),
    apply: None,
});

hf_mod_support::export_settings_provider!(PROVIDER);
