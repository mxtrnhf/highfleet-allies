//! Standalone native MOD SETTINGS handler for HighFleet Steam 1.163.

use serde::{Deserialize, Serialize};
use std::ffi::c_char;

highfleet_mod_api::export_logger!();
patchy_host::export_patchy!();
hf_mod_support::export_gui_host!();

use hf_mod_support::{gui, gui_hooks, native_sound, patchy, standalone};

mod manifest;
mod page;

const CONFIG_PATH: &str = "Modloader/config/mod_settings.json";

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Config {
    enable: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { enable: true }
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
            log::error!("MOD SETTINGS: {error}");
            false
        }
    }
}

unsafe fn install() -> Result<(), String> {
    standalone::check_game()?;
    let config: Config = standalone::config(CONFIG_PATH)?;
    if !config.enable {
        log::info!("MOD SETTINGS: disabled in {CONFIG_PATH}");
        return Ok(());
    }

    page::configure_sound(native_sound::verify());
    let mut session = patchy::PatchSession::new().map_err(|e| e.to_string())?;
    page::install(&mut session)?;
    // SAFETY: Modloader serializes init and keeps this DLL alive for the process.
    gui_hooks::commit(
        session,
        gui_hooks::SETTINGS,
        gui_hooks::Callbacks {
            tick,
            click,
            swap_mask: None,
        },
    )?;
    log::info!(
        "MOD SETTINGS v{}: hooks installed",
        env!("CARGO_PKG_VERSION")
    );
    Ok(())
}

unsafe extern "C" fn tick() {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(page::tick)).is_err() {
        log::error!("MOD SETTINGS: panic caught in GUI tick callback");
    }
}

unsafe extern "C" fn click(_: usize, element: usize, button: usize, _: usize) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let name = gui::cstr(element + gui::GUI_NAME);
        page::on_click(&name, button)
    }))
    .unwrap_or(false)
}
