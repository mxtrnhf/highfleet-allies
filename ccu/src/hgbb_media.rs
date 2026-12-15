//! Shop and map-lamp art installed next to the game's extra textures.
//!
//! The ammo record itself now comes from ammo_extended's configuration, so this
//! module carries the extra images and their `Animation` blocks:
//!
//! * `HGBB_ICON` is the record's `sign_ammo`, drawn by the native ammo tooltip.
//! * `HGBB_BLANK` is kept for installs that still reference it as a shelf art;
//!   the current config uses an empty `shop_art`, where ammo_extended hides the
//!   shared crate sprite instead.
//! * `CCU_LAMP_GLOW` is the orange glow cropped from `Mapmode2.png`'s
//!   `ecm_alarm` art (sheet rect 2526,3970,123,93; 32x32 crop around the lamp at
//!   2587,4016 with a circular alpha fade and a brightness boost) and reused
//!   over the map-fleet contact lamp at sheet (3857, 3860).
//!
//! `Media/Tex_Extra` is a plain 2D texture folder (not the 4096 atlas scan), and
//! `Extra.res` is already included from `media.res` line 1.

const HGBB_ICON_PNG_PATH: &str = "Media/Tex_Extra/HGBB_ICON.png";
const HGBB_EXTRA_RES_PATH: &str = "Media/Tex_Extra/Extra.res";
const HGBB_ICON_RES: &[u8] = include_bytes!("../media/HGBB.res");
const HGBB_ICON_PNG: &[u8] = include_bytes!("../media/HGBB_ICON.png");
const HGBB_ICON_MARKER: &[u8] = b"Animation HGBB_ICON";
const HGBB_BLANK_RES: &[u8] = include_bytes!("../media/HGBB_BLANK.res");
const HGBB_BLANK_PNG: &[u8] = include_bytes!("../media/HGBB_BLANK.png");
const HGBB_BLANK_PNG_PATH: &str = "Media/Tex_Extra/HGBB_BLANK.png";
const HGBB_BLANK_MARKER: &[u8] = b"Animation HGBB_BLANK";
const LAMP_GLOW_RES: &[u8] = include_bytes!("../media/CCU_LAMP_GLOW.res");
const LAMP_GLOW_PNG: &[u8] = include_bytes!("../media/CCU_LAMP_GLOW.png");
const LAMP_GLOW_PNG_PATH: &str = "Media/Tex_Extra/CCU_LAMP_GLOW.png";
const LAMP_GLOW_MARKER: &[u8] = b"Animation CCU_LAMP_GLOW";

/// Install the shop art.
///
/// The release pack may already ship the files; writing them from the DLL keeps
/// a DLL-only install self-contained. A failed write only costs the art, so it
/// is logged and ignored.
pub(crate) fn install_media() {
    install_png(HGBB_ICON_PNG_PATH, HGBB_ICON_PNG);
    install_png(HGBB_BLANK_PNG_PATH, HGBB_BLANK_PNG);
    install_owned_png(LAMP_GLOW_PNG_PATH, LAMP_GLOW_PNG);
    install_res_block(HGBB_ICON_MARKER, HGBB_ICON_RES, "HGBB_ICON");
    install_res_block(HGBB_BLANK_MARKER, HGBB_BLANK_RES, "HGBB_BLANK");
    install_res_block(LAMP_GLOW_MARKER, LAMP_GLOW_RES, "CCU_LAMP_GLOW");
}

/// Write one mod-owned PNG, updating an older copy with different bytes.
fn install_owned_png(path: &str, content: &[u8]) {
    match std::fs::read(path) {
        Ok(existing) if existing == content => {}
        Ok(_) => match std::fs::write(path, content) {
            Ok(()) => log::info!("CCU: updated {path}"),
            Err(error) => log::warn!("CCU: could not update {path}: {error}"),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::write(path, content) {
                Ok(()) => log::info!("CCU: installed {path}"),
                Err(error) => log::warn!("CCU: could not install {path}: {error}"),
            }
        }
        Err(error) => log::warn!("CCU: could not read {path}: {error}"),
    }
}

/// Write one PNG next to the game's extra textures if it is missing.
fn install_png(path: &str, content: &[u8]) {
    match std::fs::read(path) {
        Ok(existing) if existing == content => {}
        Ok(_) => log::warn!("CCU: {path} exists with different content"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::write(path, content) {
                Ok(()) => log::info!("CCU: installed {path}"),
                Err(error) => log::warn!("CCU: could not install {path}: {error}"),
            }
        }
        Err(error) => log::warn!("CCU: could not read {path}: {error}"),
    }
}

/// Append one resource block to `Extra.res` unless its marker is present.
fn install_res_block(marker: &[u8], block: &[u8], name: &str) {
    let existing = std::fs::read(HGBB_EXTRA_RES_PATH).unwrap_or_default();
    if existing
        .windows(marker.len())
        .any(|window| window == marker)
    {
        return;
    }
    let mut merged = existing;
    if !merged.is_empty() && !merged.ends_with(b"\n") {
        merged.push(b'\n');
    }
    merged.extend_from_slice(block);
    match std::fs::write(HGBB_EXTRA_RES_PATH, &merged) {
        Ok(()) => log::info!("CCU: appended {name} to {HGBB_EXTRA_RES_PATH}"),
        Err(error) => log::warn!("CCU: could not append {name}: {error}"),
    }
}
