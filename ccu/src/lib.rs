//! Standalone Cruisers & Carriers Update: campaign shelling.

use serde::{Deserialize, Serialize};
use std::ffi::c_char;

highfleet_mod_api::export_logger!();
patchy_host::export_patchy!();
hf_mod_support::export_gui_host!();

use hf_mod_support::{
    gui, gui_hooks, memory, native, native_layout, native_sound, patchy, ship_health, standalone,
    time,
};

mod aim_math;
mod hf_events;
mod hgbb_media;
mod hgbb_stock;
mod level_scale;
mod map_overlay;
mod objective_text;
mod settings_provider;
mod shelling;
mod sound;
mod tactical_hud;

const CONFIG_PATH: &str = settings_provider::SETTINGS_CONFIG_PATH;

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Config {
    enable: bool,
    easy_lanyard: bool,
    tactical_battle_adjustments: bool,
    #[serde(default = "default_shells_in_shop")]
    shells_in_shop: serde_json::Value,
    starting_shells: u32,
    load_limit_1_180: u32,
    load_limit_2_180: u32,
    load_limit_squall: u32,
    shake: String,
    combat_level_scaling: CombatLevelScaling,
}

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct CombatLevelScaling {
    enable: bool,
    reference_radius: f32,
    min_scale: f32,
    max_scale: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enable: true,
            easy_lanyard: false,
            tactical_battle_adjustments: true,
            shells_in_shop: default_shells_in_shop(),
            starting_shells: 500,
            load_limit_1_180: 125,
            load_limit_2_180: 250,
            load_limit_squall: 750,
            shake: "low".to_string(),
            combat_level_scaling: CombatLevelScaling::default(),
        }
    }
}

fn default_shells_in_shop() -> serde_json::Value {
    serde_json::json!([100, 300])
}

impl Default for CombatLevelScaling {
    fn default() -> Self {
        Self {
            enable: true,
            reference_radius: 50.0,
            min_scale: 0.6,
            max_scale: 3.0,
        }
    }
}

#[no_mangle]
unsafe extern "C" fn version(version: *const c_char) -> bool {
    standalone::version(version)
}

#[no_mangle]
unsafe extern "C" fn init() -> bool {
    match install() {
        Ok(()) => true,
        Err(error) => {
            log::error!("CCU: {error}");
            false
        }
    }
}

unsafe fn install() -> Result<(), String> {
    standalone::check_game()?;
    let config: Config = standalone::config(CONFIG_PATH)?;
    if let Err(error) = settings_provider::verify_settings_defaults() {
        log::error!("CCU: settings manifest default mismatch: {error}");
    }
    if !config.enable {
        log::info!("CCU: disabled in {CONFIG_PATH}");
        return Ok(());
    }

    sound::configure_shelling(native_sound::verify());
    if !config.tactical_battle_adjustments {
        log::info!(
            "CCU: tactical_battle_adjustments is false; combat map scaling, FCR guides and pre-aim square are disabled"
        );
    }
    level_scale::configure(
        config.tactical_battle_adjustments && config.combat_level_scaling.enable,
        config.combat_level_scaling.reference_radius,
        config.combat_level_scaling.min_scale,
        config.combat_level_scaling.max_scale,
    );
    tactical_hud::set_tactical_battle_adjustments(config.tactical_battle_adjustments);
    shelling::set_easy_lanyard(config.easy_lanyard);
    if !map_overlay::set_shake_mode(&config.shake) {
        log::warn!(
            "CCU: unknown shake mode '{}' in {CONFIG_PATH}, using low",
            config.shake
        );
        map_overlay::set_shake_mode("low");
    }
    shelling::configure_load_limits(
        config.load_limit_1_180,
        config.load_limit_2_180,
        config.load_limit_squall,
    );
    hgbb_stock::configure_starting_shells(config.starting_shells);
    hgbb_stock::configure_shells_in_shop(&config.shells_in_shop, CONFIG_PATH);
    hgbb_media::install_media();
    let mut session = patchy::PatchSession::new().map_err(|e| e.to_string())?;
    hgbb_stock::install(&mut session)?;
    level_scale::install(&mut session)?;
    map_overlay::install(&mut session)?;
    shelling::install(&mut session)?;
    // SAFETY: Modloader serializes init and keeps this DLL alive for the process.
    gui_hooks::commit(
        session,
        gui_hooks::CCU,
        gui_hooks::Callbacks {
            tick,
            click,
            swap_mask: None,
        },
    )?;
    shelling::configure(true);
    log::info!("CCU v{}: hooks installed", env!("CARGO_PKG_VERSION"));
    Ok(())
}

unsafe extern "C" fn tick() {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        map_overlay::tick();
        shelling::tick();
    }))
    .is_err()
    {
        log::error!("CCU: panic caught in GUI tick callback");
    }
}

unsafe extern "C" fn click(_: usize, element: usize, button: usize, _: usize) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let name = gui::cstr(element + gui::GUI_NAME);
        shelling::on_click(&name, element, button) || map_overlay::on_click(&name, element, button)
    }))
    .unwrap_or(false)
}
