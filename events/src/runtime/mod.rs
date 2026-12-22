//! Native dialogue-table injection and runtime API for Steam 1.163.
//!
//! Module layout (split from the former monolithic `runtime.rs`):
//! - `memory`: `VirtualQuery` span checks, bounded C-string reads, `EscadraString` helpers.
//! - `hooks`: Patchy detour installation, trampolines, dialogue-table injection, media mounting.
//! - `actions`: `HFE_*` and `NO_REFUEL` choice action handlers, native city effects.
//! - `state`: armed/active city event state keyed by `(location, node_id, city_name)`, campaign
//!   reset handling, `city_arrival` rolling, and dev `test_event` hot-reload trigger.
//! - `api`: `hf_events_v1`/`hf_events_v2` (unchanged layouts) and additive versioned `hf_events_v3`
//!   (`abi_version` + `struct_size`) C ABI exports. Every export catches panics.
//!
//! Borrowed memory only: game-owned strings/containers/objects are never copied into owning
//! wrappers or dropped by Rust. Every callback and C ABI function catches panics so Rust never
//! unwinds into HighFleet.

mod actions;
mod api;
mod hooks;
mod memory;
mod state;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use crate::compiler::CompiledEventMeta;

/// Preferred image base of the Steam 1.163 executable.
pub const IMAGE_BASE: usize = 0x1_4000_0000;

/// `Location` readable/writable span used by the city-effect API (`0x280` covers service fields).
pub(crate) const LOCATION_SPAN: usize = 0x280;

static GAME_BASE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static GAME_DIR: OnceLock<PathBuf> = OnceLock::new();
static DEV_CONFIG: RwLock<Option<DevConfig>> = RwLock::new(None);

#[derive(Debug, Clone)]
pub struct DevConfig {
    pub test_event: Option<String>,
    pub test_hotkey_vk: u32,
}

pub fn set_game_base(base: usize) {
    GAME_BASE.store(base, std::sync::atomic::Ordering::Relaxed);
}

pub fn game_base() -> usize {
    GAME_BASE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_game_dir(game_dir: PathBuf) {
    let _ = GAME_DIR.set(game_dir);
}

pub fn game_dir() -> Option<PathBuf> {
    GAME_DIR.get().cloned().or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    })
}

pub fn set_dev_config(config: DevConfig) {
    if let Ok(mut slot) = DEV_CONFIG.write() {
        *slot = Some(config);
    }
}

pub fn with_dev_config<R>(f: impl FnOnce(&DevConfig) -> R) -> Option<R> {
    let slot = DEV_CONFIG.read().ok()?;
    slot.as_ref().map(f)
}

pub(crate) use memory::read_cstr_bounded;

/// Installs runtime hooks and publishes staged pack rows/events/media to the runtime.
///
/// # Safety
/// `base` must be the verified runtime base of Steam 1.163, and Modloader must serialize mod
/// initialization so no game code is executing concurrently during installation.
pub unsafe fn install(
    base: usize,
    rows: BTreeMap<&'static str, Vec<Vec<u8>>>,
    events: Vec<CompiledEventMeta>,
    media_scripts: Vec<String>,
    dev_config: DevConfig,
) -> Result<(), String> {
    // SAFETY: forwarded contract from the caller (`modloader::start`).
    unsafe { hooks::install(base, rows, events, media_scripts, dev_config) }
}
