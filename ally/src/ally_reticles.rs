//! An ally-coloured target box over every enemy an ally is shooting at.
//!
//! The player's yellow square is the `sign_aim` sprite (global `0x14800eab0`, a 62 x 62 white frame with
//! hotspot 31,31). `afterBattleStars??` `0x14029c5c0` draws it around `playerShip+0xb00` (the target
//! node) at that node's world point (`Creature::bounds_center_x/y` plus `+0x240/244`), projected by `0x1401adfc0` with
//! the battle-camera globals, and tinted lime. `combatEvents` calls that function once per battle frame
//! at `0x14029a8c1`.
//!
//! This module wraps that call: after the game's own boxes, it repeats the same projection and draw for
//! the target (`ally+0xb00`) of every living ally, tinted with the configured ally colour. The ally boxes
//! default to 60% of the native 62 x 62 pixels (`ally_reticle_scale: 0.6`); their size is configurable,
//! and a scale of 0 hides them.
//!
//! The same post-pass also hosts the debug overlay (`crate::debug_overlay`) so there is only one detour at
//! this call site: either feature, or both, can use it.

use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::patchy::{PatchSession, ReturnType, Trampoline};

use crate::native_layout::{Creature, NODE_CODE};

/// `afterBattleStars??(player_ship)` draws the player's target/spawn boxes.
const TARGET_BOX_PASS: usize = 0x1_4029_c5c0;
const CALL_SITE: usize = 0x1_4029_a8c1;
const CALL_SITE_BYTES: [u8; 5] = [0xe8, 0xfa, 0x1c, 0x00, 0x00];
const CALL_RESUME: usize = 0x1_4029_a8c6;
/// The white 62 x 62 target frame (hotspot 31,31), created at setup.
const SIGN_AIM: usize = 0x1_4800_eab0;
/// World point -> screen: `(float* point, bool absolute, float scale)`, then floor the result.
const WORLD_TO_SCREEN: usize = 0x1_401a_dfc0;
const FLOOR_POINT: usize = 0x1_402e_51c0;
/// Sprite helpers: colour, scaled draw.
const SET_SPRITE_COLOR: usize = 0x1_4017_2ae0;
const RENDER_EX: usize = 0x1_4017_2aa0;
const SPRITE_BLEND: usize = 0x168;
const SPRITE_SCALE: usize = 0x16c;
/// Battle HUD enable byte; the box pass runs on the combat screen only.
const HUD_ENABLED: usize = 0x1_43a1_1961;
/// World offset the game adds to the target's position for the box centre.
const TARGET_POS_X: usize = offset_of!(Creature, bounds_center_x);
const TARGET_POS_Y: usize = offset_of!(Creature, bounds_center_y);
const TARGET_OFFSET_X: usize = 0x240;
const TARGET_OFFSET_Y: usize = 0x244;
/// Projection zoom handed to the world-to-screen call; the native box pass uses 1.0.
const BOX_PROJECTION_ZOOM: f32 = 1.0;

type WorldToScreenFn = unsafe extern "win64" fn(*mut f32, u8, f32);
type FloorPointFn = unsafe extern "win64" fn(*mut f32);
type SetColorFn = unsafe extern "win64" fn(usize, u32, i32);
type RenderExFn = unsafe extern "win64" fn(usize, f32, f32, f32, f32, f32);

static ALLY_COLOR: AtomicU32 = AtomicU32::new(0xff00_e4ff);
static ALLY_RETICLE_SCALE: AtomicU32 = AtomicU32::new(0.8_f32.to_bits());
/// This module also hosts the per-frame battle overlay hook when only the debug overlay is enabled.
static SHOW_RETICLES: AtomicBool = AtomicBool::new(false);

unsafe fn rd<T: Copy>(address: usize) -> T {
    (address as *const T).read_unaligned()
}

unsafe fn draw_box(point: &mut [f32; 2], sprite: usize, color: u32) {
    let to_screen: WorldToScreenFn = std::mem::transmute(WORLD_TO_SCREEN);
    let floor_point: FloorPointFn = std::mem::transmute(FLOOR_POINT);
    to_screen(point.as_mut_ptr(), 0, BOX_PROJECTION_ZOOM);
    floor_point(point.as_mut_ptr());

    let set_color: SetColorFn = std::mem::transmute(SET_SPRITE_COLOR);
    set_color(sprite, color, -1);
    // native box draw keeps the sprite scale at 1.0; the size comes from the RenderEx extents
    (sprite as *mut f32)
        .byte_add(SPRITE_SCALE)
        .write_unaligned(1.0);
    (sprite as *mut u32)
        .byte_add(SPRITE_BLEND)
        .write_unaligned(0);

    let render: RenderExFn = std::mem::transmute(RENDER_EX);
    // native call: rot 0, scaleY 0 = same as scaleX
    let scale = f32::from_bits(ALLY_RETICLE_SCALE.load(Ordering::Relaxed));
    render(sprite, point[0], point[1], 0.0, scale, 0.0);
}

/// Runs after the game's own target and spawn boxes. The debug overlay uses the same per-frame seam even when
/// ally reticles are off, so this hook is the single owner of the battle HUD call site.
unsafe extern "C" fn draw_battle_overlay() {
    if rd::<u8>(HUD_ENABLED) == 0 {
        return;
    }
    if SHOW_RETICLES.load(Ordering::Relaxed) {
        draw_ally_targets();
    }
    crate::debug_overlay::draw();
}

unsafe fn draw_ally_targets() {
    let sprite = rd::<usize>(SIGN_AIM);
    if sprite == 0 {
        return;
    }
    let color = ALLY_COLOR.load(Ordering::Relaxed) | 0xff00_0000;
    // copy the list out and release the lock first: no native draw call may run while it is held
    let allies: Vec<usize> = match crate::battle::allies() {
        Some(allies) => allies.iter().copied().collect(),
        None => return,
    };

    for ally in allies {
        if !crate::native::live_ship(ally) {
            continue;
        }
        // side > 0 without mode 1: a friendly AI ship, not the ship the player flies
        if rd::<f32>(ally + crate::native::OFF_SIDE) <= 0.0
            || rd::<i32>(ally + crate::native::OFF_MODE_D70) == 1
        {
            continue;
        }
        let target = rd::<usize>(ally + crate::native::OFF_TARGET);
        // the cached target is a creature, not a part: it must have the creature class bits
        if !crate::native::plausible(target) || rd::<u8>(target + NODE_CODE) & 0x2f != 0x2f {
            continue;
        }
        // only mark foes; side > 0 would be a friendly ship
        if rd::<f32>(target + crate::native::OFF_SIDE) >= 0.0 {
            continue;
        }
        let mut point = [
            rd::<f32>(target + TARGET_POS_X) + rd::<f32>(target + TARGET_OFFSET_X),
            rd::<f32>(target + TARGET_POS_Y) + rd::<f32>(target + TARGET_OFFSET_Y),
        ];
        draw_box(&mut point, sprite, color);
    }
}

/// Ally boxes are off at exactly 0. Positive finite scales are the box size; negative or non-finite
/// values fall back to the 0.6 default.
fn normalize_scale(scale: f32) -> (f32, bool) {
    if scale == 0.0 {
        return (0.0, false);
    }
    if scale.is_finite() && scale > 0.0 {
        return (scale, true);
    }
    log::warn!("hf_ally: invalid ally_reticle_scale {scale}; using 0.6");
    (0.6, true)
}

/// Installs the single battle HUD post-pass. `scale` selects the ally box size and `overlay` the debug
/// overlay settings; the hook is needed when either feature is on.
pub unsafe fn install(
    session: &mut PatchSession,
    argb: u32,
    scale: f32,
    overlay: &crate::config::DebugOverlayConfig,
) {
    let (scale, reticles) = normalize_scale(scale);
    ALLY_COLOR.store(argb & 0x00ff_ffff, Ordering::Relaxed);
    SHOW_RETICLES.store(reticles, Ordering::Relaxed);
    crate::debug_overlay::configure(overlay);
    // Install the pointer wrapper even when the overlay starts off; draw_aim_ray
    // forwards the stock arguments while disabled so MOD SETTINGS can enable it live.
    crate::debug_overlay::install_pointer(session);
    ALLY_RETICLE_SCALE.store(scale.to_bits(), Ordering::Relaxed);

    let found = std::slice::from_raw_parts(CALL_SITE as *const u8, CALL_SITE_BYTES.len());
    if found != CALL_SITE_BYTES {
        log::warn!("hf_ally: battle HUD post-pass not installed, bytes at {CALL_SITE:#x} differ ({found:02x?})");
        return;
    }

    // call the game's target/spawn box pass first, then the reticle/debug overlay post-pass
    let mut trampoline = Trampoline::new();
    trampoline.absolute_call(TARGET_BOX_PASS as *const ());
    trampoline.preserved_call(draw_battle_overlay as *const (), &[], &[], ReturnType::None);
    trampoline.relative_jump(CALL_RESUME);
    if let Err(error) = session.detour_trampoline(CALL_SITE, CALL_SITE_BYTES.len(), trampoline) {
        log::warn!("hf_ally: battle HUD post-pass failed: {error}");
        return;
    }
    log::info!(
        "hf_ally: battle HUD post-pass installed (reticles {}, debug overlay {})",
        reticles,
        overlay.enable
    );
}
