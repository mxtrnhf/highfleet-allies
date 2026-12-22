//! MOD SETTINGS manifest for `ccu.json`, generated from the schema below.

use hf_mod_support::settings::HfSettingsManifest;

#[allow(dead_code)]
#[derive(HfSettingsManifest)]
#[settings(
    id = "ccu",
    name = "CRUISERS & CARRIERS",
    config = "Modloader/config/ccu.json",
    root = crate::Config
)]
struct CcuSettings {
    #[setting(toggle, key = "easy_lanyard", label = "EASY LANYARD", default = false, probe = easy_lanyard, apply = apply_easy_lanyard)]
    easy_lanyard: (),
    #[setting(choice, key = "shake", label = "LANYARD SHAKE", choices = "noshake;standard;strong;Smack my bitch up", default = "standard", probe = shake, apply = apply_shake)]
    shake: (),
}

fn apply_easy_lanyard(enabled: bool) -> bool {
    crate::shelling::set_easy_lanyard(enabled);
    log::info!("CCU: MOD SETTINGS easy_lanyard set to {enabled}");
    true
}

fn apply_shake(mode: &str) -> bool {
    let accepted = crate::map_overlay::set_shake_mode(mode);
    log::info!("CCU: MOD SETTINGS shake set to '{mode}': accepted={accepted}");
    accepted
}
