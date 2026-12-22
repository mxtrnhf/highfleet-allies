//! Steam 1.163 Modloader adapter: compile the source packs in the game directory and install
//! the dialogue hooks that publish their rows.
//!
//! Multi-pack staging is two-phase (H1/E6): compile each pack in isolation, sort by `load_after`
//! and `pack.id`, then run cross-pack key checks and `vanilla-patches.toml` composition once.

use std::collections::BTreeMap;
use std::ffi::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;

use crate::runtime::DevConfig;

highfleet_mod_api::export_logger!();

static SUPPORTED_GAME: AtomicBool = AtomicBool::new(false);
const CONFIG_PATH: &str = "Modloader/config/hf_events.toml";
const PACKS_PATH: &str = "Modloader/events";
const DIALOGS_PATH: &str = "Data/Dialogs";
/// Default dev hotkey virtual-key code: `VK_F9` (120).
const DEFAULT_TEST_HOTKEY_VK: u32 = 120;

#[derive(serde::Deserialize)]
struct Config {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    test_event: Option<String>,
    #[serde(default)]
    test_hotkey_vk: Option<u32>,
}

#[no_mangle]
unsafe extern "C" fn version(value: *const c_char) -> bool {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if value.is_null() {
            return false;
        }
        // SAFETY: bounded page-checked read (max 63 bytes); never unbounded `CStr::from_ptr`.
        let matches = unsafe { crate::runtime::read_cstr_bounded(value, 64) }
            .is_some_and(|bytes| bytes == b"Steam 1.163");
        SUPPORTED_GAME.store(matches, Ordering::Relaxed);
        matches
    }));
    outcome.unwrap_or(false)
}

#[no_mangle]
extern "C" fn init() -> bool {
    match catch_unwind(AssertUnwindSafe(|| {
        if !SUPPORTED_GAME.load(Ordering::Relaxed) {
            return false;
        }
        match start() {
            Ok(()) => true,
            Err(err) => {
                log::error!("hf_events: {err}");
                false
            }
        }
    })) {
        Ok(result) => result,
        Err(_) => {
            log::error!("hf_events: caught a panic during init; refusing to install runtime hooks");
            false
        }
    }
}

fn start() -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|err| err.to_string())?;
    let game = executable
        .parent()
        .ok_or("game executable has no parent directory")?;
    let Some(config) = load_config(game) else {
        return Ok(());
    };

    // SAFETY: Modloader calls `init` once before the game loop starts, in the verified image.
    let base = unsafe { GetModuleHandleA(std::ptr::null()) } as usize;
    if base != crate::runtime::IMAGE_BASE {
        return Err(format!(
            "unexpected image base {base:#x}; expected {:#x}",
            crate::runtime::IMAGE_BASE
        ));
    }
    crate::runtime::set_game_base(base);
    crate::runtime::set_game_dir(game.to_path_buf());

    let (rows, events, media_scripts) = collect_packs(game)?;

    let test_event = config
        .test_event
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let test_hotkey_vk = match config.test_hotkey_vk {
        None => DEFAULT_TEST_HOTKEY_VK,
        Some(vk) if vk <= 255 => vk,
        Some(vk) => {
            log::warn!(
                "hf_events: test_hotkey_vk {vk} is outside Win32 VK range 0..=255; using {DEFAULT_TEST_HOTKEY_VK} (F9)"
            );
            DEFAULT_TEST_HOTKEY_VK
        }
    };
    let has_dev_test = test_event.is_some();

    if rows.is_empty() && media_scripts.is_empty() && !has_dev_test {
        log::info!(
            "hf_events {}: no dialogue rows or media from {PACKS_PATH}; runtime API only",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    let counts: Vec<String> = rows
        .iter()
        .map(|(language, records)| format!("{language}={}", records.len()))
        .collect();
    let event_count = events.len();
    let media_count = media_scripts.len();
    // SAFETY: the image base is verified and Modloader serializes mod initialization, so no
    // game code runs while the hook spans are patched.
    // SAFETY: the image base is verified and Modloader serializes mod initialization, so no
    // game code runs while the hook spans are patched.
    if let Err(error) = unsafe {
        crate::runtime::install(
            base,
            rows,
            events,
            media_scripts,
            DevConfig {
                test_event: test_event.clone(),
                test_hotkey_vk,
            },
        )
    } {
        // Do not hand out non-null `hf_events_v*` tables when core hooks failed to install.
        crate::runtime::set_game_base(0);
        return Err(error);
    }
    log::info!(
        "hf_events {}: runtime hooks installed; staged rows: {}; events: {event_count}; media scripts: {media_count}",
        env!("CARGO_PKG_VERSION"),
        counts.join(", ")
    );
    if let Some(event) = test_event {
        if test_hotkey_vk == 0 {
            log::warn!(
                "hf_events: test_event `{event}` set but test_hotkey_vk = 0 disables the hotkey"
            );
        } else {
            log::info!(
                "hf_events: dev test_event `{event}` ready; press VK {test_hotkey_vk} (default F9) on the campaign map with no dialogue open to hot-reload its pack and show it"
            );
        }
    }
    Ok(())
}

/// Compiles every source pack under `Modloader/events/<pack>/` in two phases:
/// 1. `compile_source_pack` per pack — a pack that fails to compile is logged in full and skipped.
/// 2. `order_packs` (`load_after` topological order, ties by `pack.id`) and `compose_workspace`
///    once over all valid packs — cross-pack key collision checks and shared vanilla composition.
type CollectedWorkspace = (
    BTreeMap<&'static str, Vec<Vec<u8>>>,
    Vec<crate::compiler::CompiledEventMeta>,
    Vec<String>,
);

fn collect_packs(game: &Path) -> Result<CollectedWorkspace, String> {
    let root = game.join(PACKS_PATH);
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((BTreeMap::new(), Vec::new(), Vec::new()))
        }
        Err(error) => return Err(format!("cannot read {}: {error}", root.display())),
    };
    let dialogs = game.join(DIALOGS_PATH);
    let mut pack_dirs: Vec<std::path::PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {}: {error}", root.display()))?;
        if entry.path().join("pack.toml").is_file() {
            pack_dirs.push(entry.path());
        }
    }
    pack_dirs.sort();

    let mut sources = Vec::new();
    for pack_dir in &pack_dirs {
        match crate::staging::compile_source_pack(pack_dir) {
            Ok(source) => {
                for warning in &source.warnings {
                    log::warn!("hf_events: {}: {warning}", pack_dir.display());
                }
                sources.push(source);
            }
            Err(error) => log::error!("hf_events: skipping pack: {error}"),
        }
    }

    let (ordered, order_warnings) = crate::staging::order_packs(sources);
    for warning in &order_warnings {
        log::warn!("hf_events: {warning}");
    }

    let staged = match crate::staging::compose_workspace(&ordered, &dialogs) {
        Ok(staged) => staged,
        Err(error) => {
            log::error!("hf_events: workspace staging failed: {error}");
            return Ok((BTreeMap::new(), Vec::new(), Vec::new()));
        }
    };
    for warning in &staged.warnings {
        log::warn!("hf_events: {warning}");
    }
    for error in &staged.errors {
        log::error!("hf_events: {error}");
    }

    let mut media_scripts = Vec::new();
    for pack_root in &staged.accepted_roots {
        log::info!(
            "hf_events: staged pack from {} (events composed in workspace)",
            pack_root.display()
        );
        let media = pack_root.join("media.res");
        if media.is_file() {
            let relative = media.strip_prefix(game).unwrap_or(&media);
            media_scripts.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }

    Ok((staged.rows, staged.events, media_scripts))
}

fn load_config(game: &Path) -> Option<Config> {
    let path = game.join(CONFIG_PATH);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            log::warn!("hf_events: cannot read {}: {err}", path.display());
            return None;
        }
    };
    let config: Config = match toml::from_str(&text) {
        Ok(config) => config,
        Err(err) => {
            log::warn!(
                "hf_events: ignoring invalid config {}: {err}",
                path.display()
            );
            return None;
        }
    };
    if !config.enabled {
        log::info!(
            "hf_events {}: disabled; set enabled = true in {CONFIG_PATH} and restart to opt in",
            env!("CARGO_PKG_VERSION")
        );
        return None;
    }
    Some(config)
}
