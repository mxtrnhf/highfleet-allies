//! MOD SETTINGS manifest for `hf_ai.json`, generated from the schema below.

use hf_mod_support::settings::HfSettingsManifest;

#[allow(dead_code)]
#[derive(HfSettingsManifest)]
#[settings(
    id = "hf_ai",
    name = "COMBAT AI",
    config = "Modloader/config/hf_ai.json",
    root = crate::Config
)]
struct AiSettings {
    #[setting(toggle, key = "enabled", label = "ENABLED", restart, default = true, probe = enabled)]
    enabled: (),
    #[setting(toggle, key = "logging.log_panic", label = "LOG PANIC", restart, default = false, legacy = "ai_flares.log_panic", probe = logging.log_panic)]
    log_panic: (),
    #[setting(toggle, key = "ai_flares.enabled", label = "FLARES", restart, default = true, probe = ai_flares.enabled)]
    flares: (),
    #[setting(toggle, key = "tactics.enabled", label = "MANEUVERS", restart, default = true, probe = tactics.enabled)]
    maneuvers: (),
}
