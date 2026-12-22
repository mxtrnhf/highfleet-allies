use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicU32, Ordering},
        OnceLock,
    },
};

use patchy::{PatchSession, Result, ReturnType};

static MIN_ZOOM: AtomicU32 = AtomicU32::new(3);
static MAX_ZOOM: AtomicU32 = AtomicU32::new(3);
static ZOOM_LEVELS: OnceLock<Vec<f32>> = OnceLock::new();

#[cfg(feature = "1_151")]
static MIN_ZOOM_ADDR: usize = 0x143942538;
#[cfg(feature = "1_151")]
static MAX_ZOOM_ADDR: usize = 0x140391160;
#[cfg(feature = "1_151")]
static ZOOM_LEVEL_ADDR: usize = 0x14039115c;

#[cfg(any(feature = "1_163", not(any(feature = "1_151", feature = "1_163"))))]
static MIN_ZOOM_ADDR: usize = 0x143a119a4;
#[cfg(any(feature = "1_163", not(any(feature = "1_151", feature = "1_163"))))]
static MAX_ZOOM_ADDR: usize = 0x1403c11d0;
#[cfg(any(feature = "1_163", not(any(feature = "1_151", feature = "1_163"))))]
static ZOOM_LEVEL_ADDR: usize = 0x1403c11cc;

pub unsafe fn patch_zoom(session: &mut PatchSession, min_zoom: u32, max_zoom: u32) -> Result {
    MAX_ZOOM.store(max_zoom, Ordering::Relaxed);
    MIN_ZOOM.store(min_zoom, Ordering::Relaxed);

    let address;
    if cfg!(feature = "1_151") {
        address = 0x1401adf72;
    } else if cfg!(feature = "1_163") {
        address = 0x1402C31C9;
    } else {
        // Default to 1.163
        address = 0x1402C31C9;
    }

    // Default to 1.163
    let mut override_count = 14;
    if cfg!(feature = "1_151") {
        override_count = 20;
    }

    session.patch_call(
        address,
        set_zoom_level as *const (),
        override_count,
        false,
        ReturnType::None,
    )?;
    Ok(())
}

pub unsafe fn patch_levels(session: &mut PatchSession, zoom_levels: Vec<f32>) -> Result {
    // Written once at init before the patch is installed; keep the first list on repeat calls.
    let _ = ZOOM_LEVELS.set(zoom_levels);

    let address;
    if cfg!(feature = "1_151") {
        address = 0x140249371;
    } else if cfg!(feature = "1_163") {
        address = 0x14026b03f;
    } else {
        // Default to 1.163
        address = 0x14026b03f;
    }

    session.patch_call(
        address,
        calc_zoom_value as *const (),
        5,
        false,
        ReturnType::Xmm0,
    )?;
    Ok(())
}

unsafe extern "C" fn set_zoom_level() {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let max = MAX_ZOOM.load(Ordering::Relaxed);
        let min = MIN_ZOOM.load(Ordering::Relaxed);

        // SAFETY: fixed native zoom globals for the selected game version.
        let max_level = MAX_ZOOM_ADDR as *mut u32;
        max_level.write_volatile(max);

        let min_level = MIN_ZOOM_ADDR as *mut u32;
        min_level.write_volatile(min);
    }));
}

#[cfg(feature = "1_151")]
static IS_IN_ARCADE: usize = 0x147eed995;
#[cfg(feature = "1_151")]
static REAL_CALC_ZOOM: usize = 0x14022da90;

#[cfg(any(feature = "1_163", not(any(feature = "1_151", feature = "1_163"))))]
static IS_IN_ARCADE: usize = 0x147fc6fb7;
#[cfg(any(feature = "1_163", not(any(feature = "1_151", feature = "1_163"))))]
static REAL_CALC_ZOOM: usize = 0x14024f170;

unsafe extern "C" fn calc_zoom_value() -> f32 {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: fixed native flag byte; read as u8 so a non-0/1 byte is never a Rust `bool`.
        let is_in_arcade = (IS_IN_ARCADE as *const u8).read_volatile() != 0;

        if !is_in_arcade {
            // SAFETY: original native zoom calculator address for this build; C ABI on x64 MSVC.
            let func: extern "C" fn() -> f32 = std::mem::transmute(REAL_CALC_ZOOM as *const ());
            return func();
        }

        // SAFETY: fixed native zoom-level index global.
        let zoom_value = (ZOOM_LEVEL_ADDR as *const u32).read_volatile();

        ZOOM_LEVELS
            .get()
            .and_then(|levels| levels.get(zoom_value as usize).copied())
            .unwrap_or(1.0)
    }))
    .unwrap_or(1.0)
}
