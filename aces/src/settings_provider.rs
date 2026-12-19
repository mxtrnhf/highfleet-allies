//! MOD SETTINGS manifest for `aces.json`, generated from the schema below.

use hf_mod_support::settings::HfSettingsManifest;

#[allow(dead_code)]
#[derive(HfSettingsManifest)]
#[settings(
    id = "aces",
    name = "ACES",
    config = "Modloader/config/aces.json",
    root = crate::Config
)]
struct AcesSettings {
    #[setting(toggle, key = "enable", label = "ENABLED", restart, default = true, probe = enable)]
    enable: (),
    #[setting(toggle, key = "crash_button", label = "CRASH BUTTON", default = false, probe = crash_button, apply = apply_crash_button)]
    crash_button: (),
}

fn apply_crash_button(enabled: bool) -> bool {
    crate::shipworks::set_crash_enabled(enabled);
    log::info!("ACES: MOD SETTINGS crash_button set to {enabled}");
    true
}
