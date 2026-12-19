//! MOD SETTINGS manifest for `aces.json`.

use std::ffi::{c_char, CStr};

use hf_mod_support::settings::{
    self, parse_toggle, EntryV4, ProviderV4, StaticEntries, StaticProvider, ABI_VERSION,
};

const KEY_ENABLE: &CStr = c"enable";
const KEY_CRASH_BUTTON: &CStr = c"crash_button";

static CONTROLS: StaticEntries<2> = StaticEntries([
    EntryV4::toggle(KEY_ENABLE.as_ptr(), c"ENABLED".as_ptr(), true, true),
    EntryV4::toggle(
        KEY_CRASH_BUTTON.as_ptr(),
        c"CRASH BUTTON".as_ptr(),
        false,
        false,
    ),
]);

static PROVIDER: StaticProvider = StaticProvider::new(ProviderV4 {
    abi_version: ABI_VERSION,
    struct_size: std::mem::size_of::<ProviderV4>() as u32,
    id: c"aces".as_ptr(),
    name: c"ACES".as_ptr(),
    config_path: c"Modloader/config/aces.json".as_ptr(),
    entries: CONTROLS.0.as_ptr(),
    entry_count: CONTROLS.0.len(),
    apply: Some(apply_live),
});

hf_mod_support::export_settings_provider!(PROVIDER);

unsafe extern "C-unwind" fn apply_live(key: *const c_char, value: *const c_char) -> i32 {
    if key.is_null() || value.is_null() {
        return 0;
    }
    let key = CStr::from_ptr(key);
    if key != KEY_CRASH_BUTTON {
        return 0;
    }
    let Some(enabled) = parse_toggle(CStr::from_ptr(value).to_str().unwrap_or("")) else {
        return 0;
    };
    crate::shipworks::set_crash_enabled(enabled);
    log::info!("ACES: MOD SETTINGS crash_button set to {enabled}");
    1
}

pub(crate) fn verify_defaults() -> Result<(), String> {
    let config = crate::Config::default();
    expect_toggle(&CONTROLS.0[0], "ENABLED", config.enable)?;
    expect_toggle(&CONTROLS.0[1], "CRASH BUTTON", config.crash_button)?;
    Ok(())
}

fn expect_toggle(entry: &EntryV4, label: &str, expected: bool) -> Result<(), String> {
    let default = unsafe { settings::default_text(entry) }
        .ok_or_else(|| format!("{label}: missing manifest default"))?;
    let actual =
        parse_toggle(default).ok_or_else(|| format!("{label}: invalid manifest toggle default"))?;
    if actual != expected {
        return Err(format!(
            "{label}: manifest {actual:?} != config {expected:?}"
        ));
    }
    Ok(())
}
