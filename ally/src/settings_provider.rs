//! MOD SETTINGS manifest for `ally.json`, generated from the schema below.

use hf_mod_support::settings::HfSettingsManifest;

#[allow(dead_code)]
#[derive(HfSettingsManifest)]
#[settings(
    id = "hf_ally",
    name = "ALLIES",
    config = "Modloader/config/ally.json",
    root = crate::config::Config
)]
struct AllySettings {
    #[setting(toggle, key = "enabled", label = "ENABLE", restart, default = true, probe = enabled)]
    enabled: (),
    #[setting(toggle, key = "ally_bombers", label = "BOMBER AI", restart, default = true, probe = ally_bombers)]
    bombers: (),
    #[setting(toggle, key = "ally_ai_ammo", label = "ALLY RANDOM AMMO", default = true, probe = ally_ai_ammo, apply = apply_ai_ammo)]
    ai_ammo: (),
    #[setting(keybind, key = "retreat_key", label = "RETREAT KEY", default = "119", probe = retreat_key, apply = apply_retreat_key)]
    retreat_key: (),
    #[setting(keybind, key = "focus_target_key", label = "FOCUS TARGET KEY", default = "90", probe = focus_target_key, apply = apply_focus_target_key)]
    focus_target_key: (),
    #[setting(group, label = "DEBUG OVERLAY", table = DEBUG_ENTRIES)]
    debug_overlay: DebugOverlaySettings,
    #[setting(group, label = "LOGGING", table = LOGGING_ENTRIES)]
    logging: LoggingSettings,
}

#[allow(dead_code)]
#[derive(HfSettingsManifest)]
#[settings(entries = DEBUG_ENTRIES, root = crate::config::Config)]
struct DebugOverlaySettings {
    #[setting(toggle, key = "debug_overlay.enable", label = "ENABLE", default = false, legacy = "debug_overlay;logging.debug_overlay", probe = debug_overlay.enable, apply = apply_overlay_enabled)]
    enabled: (),
    #[setting(toggle, key = "debug_overlay.ai_waypoint", label = "AI WAYPOINT", default = true, probe = debug_overlay.ai_waypoint, apply = apply_overlay_waypoint)]
    waypoint: (),
    #[setting(toggle, key = "debug_overlay.prediction_marker", label = "PREDICTION MARKER", default = false, probe = debug_overlay.prediction_marker, apply = apply_overlay_prediction)]
    prediction: (),
    #[setting(number_list, key = "debug_overlay.circles", label = "CIRCLES", default = "250, 500, 1000", max_len = 64, max_items = 8, digits, dot, comma, min = f32::MIN_POSITIVE, max = f32::MAX, probe = debug_overlay.circles, apply = apply_overlay_circles)]
    circles: (),
    #[setting(number, key = "debug_overlay.pointer_length", label = "POINTER LENGTH", default = "300", max_len = 24, digits, dot, comma, min = 0.0, max = 100000.0, probe = debug_overlay.pointer_length, apply = apply_overlay_pointer)]
    pointer: (),
}

#[allow(dead_code)]
#[derive(HfSettingsManifest)]
#[settings(entries = LOGGING_ENTRIES, root = crate::config::Config)]
struct LoggingSettings {
    #[setting(toggle, key = "logging.debug_log", label = "DEBUG LOG", restart, default = false, legacy = "debug_log", probe = logging.debug_log)]
    debug_log: (),
    #[setting(toggle, key = "logging.gui_inspect", label = "GUI INSPECT", restart, default = false, legacy = "gui_inspect", probe = logging.gui_inspect)]
    gui_inspect: (),
    #[setting(toggle, key = "logging.log_creatures", label = "LOG CREATURES", restart, default = false, legacy = "log_creatures", probe = logging.log_creatures)]
    log_creatures: (),
}

fn apply_ai_ammo(enabled: bool) -> bool {
    crate::ally_ammo::set_enabled(enabled);
    log::info!("hf_ally: MOD SETTINGS ally_ai_ammo set to {enabled}");
    true
}

fn apply_retreat_key(code: u32) -> bool {
    crate::battle::set_retreat_key(code);
    log::info!("hf_ally: MOD SETTINGS retreat_key set to {code}");
    true
}

fn apply_focus_target_key(code: u32) -> bool {
    crate::battle::set_focus_target_key(code);
    log::info!("hf_ally: MOD SETTINGS focus_target_key set to {code}");
    true
}

fn apply_overlay_enabled(enabled: bool) -> bool {
    crate::debug_overlay::set_enabled(enabled);
    true
}

fn apply_overlay_waypoint(enabled: bool) -> bool {
    crate::debug_overlay::set_ai_waypoint(enabled);
    true
}

fn apply_overlay_prediction(enabled: bool) -> bool {
    crate::debug_overlay::set_prediction_marker(enabled);
    true
}

fn apply_overlay_circles(radii: &[f32]) -> bool {
    crate::debug_overlay::set_circles(radii)
}

fn apply_overlay_pointer(length: f32) -> bool {
    crate::debug_overlay::set_pointer_length(length)
}
