//! Tactical combat HUD additions drawn with the game's native text renderer.
//!
//! Gated as a whole by `tactical_battle_adjustments` in `ccu.json` (default true).
//!
//! Two features share the per-frame battle HUD seam already owned by CCU (the
//! `combatEvents` call wrapper in `shelling/encounter.rs`, site `0x1403093fa`):
//!
//! * `ALT <metres>M` on the own-ship panel in the vanilla panel face (`vcr_30` scale 0.5). Altitude is the vertical world distance above the
//!   live tactical terrain (`Landscape_GroundHeightAt` `0x1402ee0c0`); one world
//!   unit is treated as one metre, the same convention used by CCU shelling.
//! * FCR off-screen guide labels: when the flown ship carries a live, enabled,
//!   powered fire-control radar (a part with `m_mdl_tracking` `Stats+0x110 > 0`),
//!   every hostile ship whose projected hull centre lies outside the battle
//!   viewport gets a red edge label with its design name, altitude, `DST`, a
//!   ballistic aim estimate (ported from the allies debug overlay's lead solver)
//!   and occasional weapon-state / velocity flavour text. Primary readouts use
//!   `vcr_14` with a thick black outline; tactical/flavour lines use
//!   `flash_large_shadow`. Text is revealed character by character like a
//!   terminal; there are no fake decode glyphs. A small circle with an arrow
//!   shows the enemy's velocity when its velocity line is shown.
//!
//! All font objects are shared and mutable; scale/colour/blend are saved and
//! restored around each feature. Native text coordinates are the 1920x1080
//! virtual frame, top-left origin.

use std::{
    ffi::{c_char, CStr},
    fmt::Write as _,
    mem::{offset_of, size_of},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    time::{Duration, Instant},
};

use crate::{
    memory::{native_string, rd, readable_span},
    native::{live_ship, plausible, read, IN_COMBAT},
    native_layout::{Ammo, Body, Creature, Link, NODE_OWNER},
    patchy::PatchSession,
};

const MEDIA_RES: usize = 0x1_43a1_19e8;
const GET_FONT: usize = 0x1_4017_03e0;
const STYLE_FONT: usize = 0x1_401a_8710;
const FONT_RENDER: usize = 0x1_4016_eb40;
const FONT_SCALE: usize = 0x100c;
const FONT_COLOR: usize = 0x1020;
const FONT_BLEND: usize = 0x1028;

const WORLD_TO_SCREEN: usize = 0x1_401a_dfc0;
const GROUND_HEIGHT_AT: usize = 0x1_402e_e0c0;
const GROUND_POINT_COUNT: usize = 0x1_4800_ee1c;
const GET_STATS: usize = 0x1_4028_1e00;
const GET_WORLD_POSITION: usize = 0x1_4004_8b60;
const DRAW_CIRCLE: usize = 0x1_4024_4b00;
const DRAW_WORLD_LINE: usize = 0x1_4024_8ba0;
/// Native target-box sprite (62 x 62 white frame, hotspot 31,31); reused for the aim square.
const SIGN_AIM: usize = 0x1_4800_eab0;
const SET_SPRITE_COLOR: usize = 0x1_4017_2ae0;
const RENDER_SPRITE_EX: usize = 0x1_4017_2aa0;
const SPRITE_BLEND: usize = 0x168;
const SPRITE_SCALE: usize = 0x16c;
const FLOOR_POINT: usize = 0x1_402e_51c0;

const HUD_ENABLED: usize = 0x1_43a1_1961;
/// Battle branch also draws the city/supplies screens; skip those.
const IN_CITY: usize = 0x1_47fc_6fc8;
const IN_SHOP: usize = 0x1_47fc_6fc9;
/// Right-hand panel hidden flag (dialogue/end screen overlays).
const RIGHT_PANEL_HIDDEN: usize = 0x1_47fc_6fca;

const SCREEN_WIDTH: f32 = 1920.0;
const SCREEN_HEIGHT: f32 = 1080.0;
const SCREEN_CENTER: [f32; 2] = [SCREEN_WIDTH * 0.5, SCREEN_HEIGHT * 0.5];

/// Allies PLAYER-label face and recipe (debug overlay/precombat marker text), used by the FCR
/// guide's tactical/flavour lines.
const HUD_FONT: &CStr = c"flash_large_shadow";
const HUD_FONT_SCALE: f32 = 1.0;
const HUD_LINE_HEIGHT: f32 = 15.0;
/// VCR face for the FCR guide's primary readouts (SHIPNAME / ALT / DST).
const GUIDE_FONT: &CStr = c"vcr_14";
const GUIDE_FONT_SCALE: f32 = 1.0;
const GUIDE_SHADOW_COLOR: u32 = 0xff00_0000;

/// Own-ship panel is a 350 x 300 target at (0, H - 300); the text sits below the
/// native OPC/time block and above the ON FIRE row.
const PANEL_X: f32 = 30.0;
const PANEL_ALT_Y: f32 = SCREEN_HEIGHT - 300.0 + 48.0;
const PANEL_TEXT_COLOR: u32 = 0xffff_ffff;
/// Vanilla `DrawBattleShipPanel` face (350 x 300 panel target): `vcr_30` at scale 0.5, white.
const PANEL_FONT: &CStr = c"vcr_30";
const PANEL_FONT_SCALE: f32 = 0.5;
const GUIDE_DROP_SHADOW_OFFSETS: [[f32; 2]; 5] =
    [[1.0, 1.0], [2.0, 2.0], [3.0, 3.0], [2.0, 3.0], [3.0, 2.0]];

const GUIDE_TEXT_COLOR: u32 = 0xffa0_0000;
const GUIDE_EDGE_MARGIN: f32 = 18.0;
const GUIDE_MARGIN_LEFT: f32 = GUIDE_EDGE_MARGIN;
const GUIDE_MARGIN_RIGHT: f32 = SCREEN_WIDTH - GUIDE_EDGE_MARGIN;
const GUIDE_MARGIN_TOP: f32 = GUIDE_EDGE_MARGIN;
const GUIDE_MARGIN_BOTTOM: f32 = SCREEN_HEIGHT - GUIDE_EDGE_MARGIN;
const GUIDE_MAX_LABELS: usize = 8;
const GUIDE_MAX_SHIPS: usize = 256;
const MAX_LINE_BYTES: usize = 72;
const MAX_LABEL_LINES: usize = 6;
const REVEAL_CHARS_PER_SECOND: f32 = 32.0;
const MAX_REVEAL_STEP_SECONDS: f32 = 0.2;
const VELOCITY_CYCLE_SECONDS: f32 = 10.0;
const VELOCITY_SHOW_SECONDS: f32 = 4.5;
const FLAVOR_SECONDS: f32 = 2.8;

const LINE_NAME: usize = 0;
const LINE_ALT: usize = 1;
const LINE_DISTANCE: usize = 2;
const LINE_AIM: usize = 3;
const LINE_FLAVOR: usize = 4;
const LINE_VELOCITY: usize = 5;

const MAIN_BATTERY_TEXT: &[u8] = b"MAIN BATTERY FIRING";
const SECONDARY_BATTERY_TEXT: &[u8] = b"SECONDARY BATTERY ENGAGED";
const ASM_TEXT: &[u8] = b"ASM LAUNCHED";
const AAM_TEXT: &[u8] = b"AAM LAUNCHED";

const AIM_MARKER_COLOR: u32 = 0xffff_dd27;
const AIM_SHADOW_COLOR: u32 = 0xd000_0000;
const AIM_SHADOW_OFFSET: f32 = 4.0;
const AIM_SQUARE_SCALE: f32 = 0.9;
const AIM_SQUARE_MARGIN: f32 = 46.0;
/// Sprite blend byte: clear bit 1 = additive; set bit 1 = ordinary alpha (sprite-blend-byte.md).
const SPRITE_BLEND_ALPHA: u32 = 2;

const CREATURE_CLASS_MASK: u8 = 0x2f;
const CREATURE_CLASS: u8 = 0x2f;
const OFF_CREATURE_RADIUS: usize = offset_of!(Creature, bounding_radius);
const SHIP_DESIGN_NAME: usize = 0xa90;
const PART_ENABLED: usize = 0x80c;
const PART_POWER: usize = 0x818;
const PART_LOADED: usize = offset_of!(Body, weapon_ammo_loaded);
const PART_ACTIVE: usize = crate::native::OFF_ACTIVE;
const STAT_TRACKING: usize = 0x110;
const MAX_PARTS: usize = 4096;
const MAX_TRACKING_RANGE: f32 = 100_000.0;
const OFF_MASTER: usize = offset_of!(highfleet::general::Node, master) + offset_of!(Link, target);
const ROOT_WALK_LIMIT: usize = 64;
const OFF_GUN_GROUP_0: usize = offset_of!(Creature, gun_group_0);
const OFF_GUN_GROUP_1: usize = offset_of!(Creature, gun_group_1);
const MAX_GUNS_PER_GROUP: usize = 64;
const AMMO_LIST: usize = 0x1_43a1_3be0;
const AMMO_LIST_LIMIT: usize = 10_000;
const LAUNCH_SPEED_MIN: usize = 0x1_4035_4740;
const LAUNCH_SPEED_MAX: usize = 0x1_4035_4758;
const AP_LIFETIME_OVERRIDE: usize = 0x1_4005_2af2;
const OFF_ASM_COOLDOWN: usize = 0xd60;
const OFF_AAM_COOLDOWN: usize = 0xd64;
const OFF_AA_LAUNCH_COUNT: usize = 0xc98;

const _: () = {
    assert!(
        SHIP_DESIGN_NAME + size_of::<highfleet::general::EscadraString>() <= size_of::<Creature>()
    );
    assert!(offset_of!(Body, health) + size_of::<f32>() <= size_of::<Body>());
    assert!(offset_of!(Creature, parts) + 3 * size_of::<usize>() <= size_of::<Creature>());
    assert!(OFF_CREATURE_RADIUS + size_of::<f32>() <= size_of::<Creature>());
    assert!(OFF_MASTER == 0x88);
    assert!(OFF_ASM_COOLDOWN + size_of::<f32>() <= size_of::<Creature>());
    assert!(OFF_AAM_COOLDOWN + size_of::<f32>() <= size_of::<Creature>());
    assert!(OFF_AA_LAUNCH_COUNT + size_of::<i32>() <= size_of::<Creature>());
    assert!(PART_LOADED + size_of::<f32>() <= size_of::<Body>());
};

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeVec2 {
    x: f32,
    y: f32,
}

impl From<[f32; 2]> for NativeVec2 {
    fn from([x, y]: [f32; 2]) -> Self {
        Self { x, y }
    }
}

type GetFontFn = unsafe extern "win64" fn(*mut u8, *const c_char) -> *mut u8;
type StyleFontFn = unsafe extern "win64" fn(*const c_char, f32, i32, u32) -> *mut u8;
type RenderTextFn = unsafe extern "win64" fn(
    *mut u8,
    f32,
    f32,
    u32,
    *const c_char,
    *mut f32,
    *mut f32,
    f32,
    f32,
) -> i32;
type DrawCircleFn =
    unsafe extern "win64" fn(*const f32, f32, u32, u8, u8, u32, i32, *const f32, *const f32);
type DrawWorldLineFn =
    unsafe extern "win64" fn(NativeVec2, NativeVec2, f32, u32, u32, u8, f32, u32, f32);
type SetSpriteColorFn = unsafe extern "win64" fn(usize, u32, i32);
type RenderSpriteExFn = unsafe extern "win64" fn(usize, f32, f32, f32, f32, f32);
type FloorPointFn = unsafe extern "win64" fn(*mut f32);

struct FontStyle {
    font: *mut u8,
    old_scale: f32,
    old_color: u32,
    old_blend: i32,
}

unsafe fn acquire_font(name: &CStr, scale: f32, blend: i32, color: u32) -> Option<FontStyle> {
    let manager = read::<usize>(MEDIA_RES) as *mut u8;
    if manager.is_null() {
        return None;
    }
    let get_font: GetFontFn = std::mem::transmute(GET_FONT);
    let font = get_font(manager, name.as_ptr());
    if font.is_null() || !plausible(font as usize) {
        return None;
    }
    let base = font as usize;
    let old_scale = rd::<f32>(base + FONT_SCALE)?;
    let old_color = rd::<u32>(base + FONT_COLOR)?;
    let old_blend = rd::<i32>(base + FONT_BLEND)?;
    let style: StyleFontFn = std::mem::transmute(STYLE_FONT);
    style(name.as_ptr(), scale, blend, color);
    Some(FontStyle {
        font,
        old_scale,
        old_color,
        old_blend,
    })
}

unsafe fn restore_font(name: &CStr, style: FontStyle) {
    let style_fn: StyleFontFn = std::mem::transmute(STYLE_FONT);
    style_fn(
        name.as_ptr(),
        style.old_scale,
        style.old_blend,
        style.old_color,
    );
}

unsafe fn render_bytes(font: *mut u8, x: f32, y: f32, align: u32, bytes: &[u8]) {
    if bytes.is_empty() || !x.is_finite() || !y.is_finite() {
        return;
    }
    let mut buffer = [0u8; MAX_LINE_BYTES + 8];
    let length = bytes.len().min(MAX_LINE_BYTES);
    buffer[..length].copy_from_slice(&bytes[..length]);
    let render: RenderTextFn = std::mem::transmute(FONT_RENDER);
    render(
        font,
        x.round(),
        y.round(),
        align,
        buffer.as_ptr().cast(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        0.0,
        0.0,
    );
}

struct LineBuf {
    bytes: [u8; MAX_LINE_BYTES],
    len: usize,
}

impl LineBuf {
    fn new() -> Self {
        Self {
            bytes: [0; MAX_LINE_BYTES],
            len: 0,
        }
    }

    unsafe fn from_native_string(address: usize) -> Self {
        let mut line = Self::new();
        if let Some(text) = native_string(address) {
            for &byte in text.as_bytes() {
                if line.len + 1 >= line.bytes.len() {
                    break;
                }
                line.bytes[line.len] = byte;
                line.len += 1;
            }
        }
        if line.len == 0 {
            for &byte in b"ENEMY" {
                line.bytes[line.len] = byte;
                line.len += 1;
            }
        }
        line
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        let mut line = Self::new();
        let length = bytes.len().min(line.bytes.len() - 1);
        line.bytes[..length].copy_from_slice(&bytes[..length]);
        line.len = length;
        line
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl std::fmt::Write for LineBuf {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        for byte in text.bytes() {
            if self.len + 1 >= self.bytes.len() {
                return Ok(());
            }
            if byte.is_ascii_graphic() || byte == b' ' {
                self.bytes[self.len] = byte;
                self.len += 1;
            }
        }
        Ok(())
    }
}

unsafe fn live_ships() -> ([usize; GUIDE_MAX_SHIPS], usize) {
    let begin = read::<usize>(crate::native::CREATURES_BEGIN);
    let end = read::<usize>(crate::native::CREATURES_END);
    let mut ships = [0usize; GUIDE_MAX_SHIPS];
    let mut count = 0;
    if begin == 0 || end <= begin {
        return (ships, 0);
    }
    let entries = ((end - begin) / crate::native::LINK_STRIDE)
        .min(crate::native::CREATURE_LIST_LIMIT)
        .min(GUIDE_MAX_SHIPS);
    for index in 0..entries {
        let entry = begin + index * crate::native::LINK_STRIDE;
        let ship = read::<usize>(entry + offset_of!(Link, target));
        if !live_ship(ship) {
            continue;
        }
        ships[count] = ship;
        count += 1;
    }
    (ships, count)
}

unsafe fn project(point: [f32; 2]) -> Option<[f32; 2]> {
    let mut point = point;
    let to_screen: unsafe extern "win64" fn(*mut [f32; 2], u8, f32) =
        std::mem::transmute(WORLD_TO_SCREEN);
    to_screen(&mut point, 0, 1.0);
    (point[0].is_finite() && point[1].is_finite()).then_some(point)
}

unsafe fn world_center(ship: usize) -> Option<[f32; 2]> {
    let x = read::<f32>(ship + offset_of!(Creature, bounds_center_x));
    let y = read::<f32>(ship + offset_of!(Creature, bounds_center_y));
    (x.is_finite() && y.is_finite()).then_some([x, y])
}

unsafe fn altitude_above_ground(ship: usize) -> Option<f32> {
    let x = read::<f32>(ship + offset_of!(Creature, bounds_center_x));
    let y = read::<f32>(ship + offset_of!(Creature, bounds_center_y));
    if !x.is_finite() || !y.is_finite() || read::<i32>(GROUND_POINT_COUNT) <= 0 {
        return None;
    }
    let ground_at: unsafe extern "win64" fn(
        *mut [f32; 2],
        *const [f32; 2],
        *mut i32,
    ) -> *mut [f32; 2] = std::mem::transmute(GROUND_HEIGHT_AT);
    let mut ground = [0.0, f32::NAN];
    ground_at(&mut ground, &[x, 0.0], std::ptr::null_mut());
    if !ground[1].is_finite() {
        return None;
    }
    Some((ground[1] - y).max(0.0))
}

unsafe fn part_tracking(part: usize, ship: usize) -> Option<f32> {
    if !plausible(part)
        || !readable_span(part, size_of::<Body>())
        || read::<usize>(part + NODE_OWNER) != ship
    {
        return None;
    }
    if read::<i32>(part + PART_ACTIVE) == 0 {
        return None;
    }
    let health = read::<f32>(part + offset_of!(Body, health));
    if !health.is_finite() || health <= 0.0 {
        return None;
    }
    let enabled = read::<f32>(part + PART_ENABLED);
    let power = read::<f32>(part + PART_POWER);
    if enabled == 0.0 || power == 0.0 {
        return None;
    }
    let part_index = read::<i32>(part + offset_of!(Body, part_index));
    if part_index < 0 {
        return None;
    }
    let get_stats: unsafe extern "win64" fn(i32) -> usize = std::mem::transmute(GET_STATS);
    let stats = get_stats(part_index);
    if !plausible(stats) || !readable_span(stats + STAT_TRACKING, size_of::<f32>()) {
        return None;
    }
    let tracking = read::<f32>(stats + STAT_TRACKING);
    (tracking.is_finite() && tracking > 0.0 && tracking <= MAX_TRACKING_RANGE).then_some(tracking)
}

unsafe fn has_fcr(ship: usize) -> bool {
    let header = ship + offset_of!(Creature, parts);
    let begin = read::<usize>(header);
    let end = read::<usize>(header + size_of::<usize>());
    let Some(bytes) = end.checked_sub(begin) else {
        return false;
    };
    if begin == 0
        || bytes == 0
        || !bytes.is_multiple_of(size_of::<Link>())
        || bytes / size_of::<Link>() > MAX_PARTS
        || !readable_span(begin, bytes)
    {
        return false;
    }
    for link in (begin..end).step_by(size_of::<Link>()) {
        let part = read::<usize>(link + offset_of!(Link, target));
        if part_tracking(part, ship).is_some() {
            return true;
        }
    }
    false
}

unsafe fn draw_player_altitude(player: usize) {
    let Some(altitude) = altitude_above_ground(player) else {
        return;
    };
    let Some(style) = acquire_font(PANEL_FONT, PANEL_FONT_SCALE, 2, PANEL_TEXT_COLOR) else {
        return;
    };
    let mut line = LineBuf::new();
    let _ = write!(line, "ALT {:.0}M", altitude);
    render_bytes(style.font, PANEL_X, PANEL_ALT_Y, 0, line.as_bytes());
    restore_font(PANEL_FONT, style);
}

// --- allies debug-overlay lead solver / ballistics -------------------------------------------------

unsafe fn root_part(mut node: usize) -> Option<usize> {
    for _ in 0..ROOT_WALK_LIMIT {
        if !plausible(node) {
            return None;
        }
        let parent = rd::<usize>(node + OFF_MASTER)?;
        if parent == 0 {
            return Some(node);
        }
        if !plausible(parent) {
            return None;
        }
        if rd::<u8>(parent + crate::native::OFF_CODE)? & 0xf != 0xf {
            return Some(node);
        }
        node = parent;
    }
    None
}

fn finite_positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

unsafe fn gun_ballistics(gun: usize) -> Option<(f32, f32, f32)> {
    let index = rd::<i32>(gun + offset_of!(Body, weapon_ammo))?;
    if index < 0 {
        return None;
    }
    let ammo_size = size_of::<Ammo>();
    let begin = rd::<usize>(AMMO_LIST)?;
    let end = rd::<usize>(AMMO_LIST + size_of::<usize>())?;
    if !plausible(begin) || end <= begin || !(end - begin).is_multiple_of(ammo_size) {
        return None;
    }
    let count = (end - begin) / ammo_size;
    if count > AMMO_LIST_LIMIT || index as usize >= count {
        return None;
    }
    let record = begin + index as usize * ammo_size;
    if !readable_span(record, ammo_size) {
        return None;
    }
    let caliber = rd::<i32>(record + offset_of!(Ammo, caliber))?;
    let logic = rd::<i32>(record + offset_of!(Ammo, logic))?;
    if !matches!(caliber, 5 | 10 | 15 | 20 | 25 | 30 | 40)
        || !matches!(logic, 0 | 100 | 160)
        || rd::<f32>(record + offset_of!(Ammo, ap_drag)) != Some(0.0)
    {
        return None;
    }
    let speed = rd::<f32>(record + offset_of!(Ammo, speed))?;
    let mut lifespan = rd::<f32>(record + offset_of!(Ammo, lifespan))?;
    if rd::<f32>(record + offset_of!(Ammo, penetrative_power)) != Some(0.0) {
        if !readable_span(AP_LIFETIME_OVERRIDE, 4) {
            return None;
        }
        let bytes = std::slice::from_raw_parts(AP_LIFETIME_OVERRIDE as *const u8, 4);
        match bytes {
            [0x41, 0x0f, 0x28, 0xca] => lifespan = 1.0,
            [0x90, 0x90, 0x90, 0x90] => {}
            _ => return None,
        }
    }
    if !readable_span(LAUNCH_SPEED_MIN, size_of::<f32>())
        || !readable_span(LAUNCH_SPEED_MAX, size_of::<f32>())
    {
        return None;
    }
    let min_factor = rd::<f32>(LAUNCH_SPEED_MIN)?;
    let max_factor = rd::<f32>(LAUNCH_SPEED_MAX)?;
    if !finite_positive(speed)
        || !finite_positive(lifespan)
        || !finite_positive(min_factor)
        || !max_factor.is_finite()
        || max_factor < min_factor
    {
        return None;
    }
    let mean_speed = speed * (min_factor * 0.5 + max_factor * 0.5);
    let max_speed = speed * max_factor;
    if !mean_speed.is_finite() || !max_speed.is_finite() {
        return None;
    }
    Some((mean_speed, max_speed, lifespan.min(30.0)))
}

struct PlayerGuns {
    origin: [f32; 2],
    velocity: [f32; 2],
    muzzle_speed: f32,
    lifespan: f32,
}

unsafe fn player_guns(player: usize) -> Option<PlayerGuns> {
    let world_position: unsafe extern "win64" fn(usize, *mut f32) -> *mut f32 =
        std::mem::transmute(GET_WORLD_POSITION);
    for group in [OFF_GUN_GROUP_0, OFF_GUN_GROUP_1] {
        let Some(begin) = rd::<usize>(player + group) else {
            continue;
        };
        let Some(end) = rd::<usize>(player + group + size_of::<usize>()) else {
            continue;
        };
        if !plausible(begin)
            || end <= begin
            || !(end - begin).is_multiple_of(size_of::<Link>())
            || (end - begin) / size_of::<Link>() > MAX_GUNS_PER_GROUP
            || !readable_span(begin, end - begin)
        {
            continue;
        }
        for address in (begin..end).step_by(size_of::<Link>()) {
            let Some(gun) = rd::<usize>(address + offset_of!(Link, target)) else {
                continue;
            };
            if !plausible(gun) || !readable_span(gun, size_of::<Body>()) {
                continue;
            }
            if rd::<usize>(gun + NODE_OWNER) != Some(player)
                || rd::<i32>(gun + offset_of!(highfleet::general::Node, state)) == Some(0)
            {
                continue;
            }
            let Some((muzzle_speed, max_muzzle_speed, lifespan)) = gun_ballistics(gun) else {
                continue;
            };
            let Some(root) = root_part(gun) else {
                continue;
            };
            if !readable_span(root, size_of::<Body>()) {
                continue;
            }
            let (Some(velocity_x), Some(velocity_y)) = (
                rd::<f32>(root + offset_of!(Body, velocity_x)),
                rd::<f32>(root + offset_of!(Body, velocity_y)),
            ) else {
                continue;
            };
            let velocity = [velocity_x, velocity_y];
            if max_muzzle_speed + velocity[0].hypot(velocity[1]) >= 2000.0 {
                continue;
            }
            let mut origin = [0.0; 2];
            world_position(gun, origin.as_mut_ptr());
            if ![velocity[0], velocity[1], origin[0], origin[1]]
                .iter()
                .all(|value| value.is_finite())
            {
                continue;
            }
            return Some(PlayerGuns {
                origin,
                velocity,
                muzzle_speed,
                lifespan,
            });
        }
    }
    None
}

unsafe fn aim_estimate(
    guns: &PlayerGuns,
    enemy_center: [f32; 2],
    enemy: usize,
) -> Option<([f32; 2], f32)> {
    let root = root_part(enemy)?;
    if !readable_span(root, size_of::<Body>()) {
        return None;
    }
    let velocity = [
        rd::<f32>(root + offset_of!(Body, velocity_x))?,
        rd::<f32>(root + offset_of!(Body, velocity_y))?,
    ];
    if !velocity[0].is_finite() || !velocity[1].is_finite() {
        return None;
    }
    let solution = crate::aim_math::solve(
        [
            enemy_center[0] - guns.origin[0],
            enemy_center[1] - guns.origin[1],
        ],
        velocity,
        guns.velocity,
        guns.muzzle_speed,
        guns.lifespan,
    )?;
    // Barrel-ray endpoint from the gun origin, not from the hull centre: using the hull
    // centre added the gun->hull parallax offset, which grew visibly with camera zoom.
    let aim = [
        guns.origin[0] + solution.direction[0] * solution.distance,
        guns.origin[1] + solution.direction[1] * solution.distance,
    ];
    (aim[0].is_finite() && aim[1].is_finite()).then_some((aim, solution.flight))
}

unsafe fn root_velocity(ship: usize) -> Option<[f32; 2]> {
    let root = root_part(ship)?;
    if !readable_span(root, size_of::<Body>()) {
        return None;
    }
    let velocity = [
        rd::<f32>(root + offset_of!(Body, velocity_x))?,
        rd::<f32>(root + offset_of!(Body, velocity_y))?,
    ];
    (velocity[0].is_finite() && velocity[1].is_finite()).then_some(velocity)
}

/// Total loaded rounds and live gun count of one gun group.
unsafe fn gun_group_snapshot(ship: usize, group: usize) -> Option<(usize, f32)> {
    let begin = rd::<usize>(ship + group)?;
    let end = rd::<usize>(ship + group + size_of::<usize>())?;
    let bytes = end.checked_sub(begin)?;
    if bytes == 0
        || !bytes.is_multiple_of(size_of::<Link>())
        || bytes / size_of::<Link>() > MAX_GUNS_PER_GROUP
        || !readable_span(begin, bytes)
    {
        return None;
    }
    let mut count = 0;
    let mut loaded = 0.0f32;
    for address in (begin..end).step_by(size_of::<Link>()) {
        let part = rd::<usize>(address + offset_of!(Link, target))?;
        if !plausible(part) || !readable_span(part, size_of::<Body>()) {
            continue;
        }
        if rd::<usize>(part + NODE_OWNER) != Some(ship) || rd::<i32>(part + PART_ACTIVE) == Some(0)
        {
            continue;
        }
        let health = rd::<f32>(part + offset_of!(Body, health)).unwrap_or(0.0);
        if !health.is_finite() || health <= 0.0 {
            continue;
        }
        loaded += rd::<f32>(part + PART_LOADED).unwrap_or(0.0);
        count += 1;
    }
    (count > 0).then_some((count, loaded))
}

// --- reveal state -----------------------------------------------------------------------------

struct RevealLine {
    bytes: [u8; MAX_LINE_BYTES],
    len: usize,
    shown: usize,
    fraction: f32,
}

impl RevealLine {
    const fn new() -> Self {
        Self {
            bytes: [0; MAX_LINE_BYTES],
            len: 0,
            shown: 0,
            fraction: 0.0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
        self.shown = 0;
        self.fraction = 0.0;
    }

    fn set_preserve(&mut self, bytes: &[u8]) {
        let length = bytes.len().min(self.bytes.len());
        if self.len == 0 {
            self.shown = 0;
            self.fraction = 0.0;
        }
        self.bytes[..length].copy_from_slice(&bytes[..length]);
        self.len = length;
        if self.shown > length {
            self.shown = length;
        }
    }

    fn set_restart(&mut self, bytes: &[u8]) {
        let length = bytes.len().min(self.bytes.len());
        let changed = self.len != length || self.bytes[..length] != bytes[..length];
        self.bytes[..length].copy_from_slice(&bytes[..length]);
        self.len = length;
        if changed || length == 0 {
            self.shown = 0;
            self.fraction = 0.0;
        } else if self.shown > length {
            self.shown = length;
        }
    }

    fn advance(&mut self, dt: f32) {
        if self.shown >= self.len {
            return;
        }
        self.fraction += dt * REVEAL_CHARS_PER_SECOND;
        let whole = self.fraction.floor();
        if whole >= 1.0 {
            self.fraction -= whole;
            self.shown = (self.shown + whole as usize).min(self.len);
        }
    }
}

struct EnemyRuntime {
    ship: usize,
    started: Instant,
    last_seen: Instant,
    lines: [RevealLine; MAX_LABEL_LINES],
    prev_gun0: Option<(usize, f32)>,
    prev_gun1: Option<(usize, f32)>,
    prev_asm_cd: Option<f32>,
    prev_aam_cd: Option<f32>,
    prev_aa_count: Option<i32>,
    flavor: Option<&'static [u8]>,
    flavor_until: Option<Instant>,
}

impl EnemyRuntime {
    fn new(ship: usize, now: Instant) -> Self {
        Self {
            ship,
            started: now,
            last_seen: now,
            lines: std::array::from_fn(|_| RevealLine::new()),
            prev_gun0: None,
            prev_gun1: None,
            prev_asm_cd: None,
            prev_aam_cd: None,
            prev_aa_count: None,
            flavor: None,
            flavor_until: None,
        }
    }

    fn reset_after_gap(&mut self, now: Instant) {
        self.started = now;
        for line in &mut self.lines {
            line.clear();
        }
        self.prev_gun0 = None;
        self.prev_gun1 = None;
        self.prev_asm_cd = None;
        self.prev_aam_cd = None;
        self.prev_aa_count = None;
        self.flavor = None;
        self.flavor_until = None;
    }
}

struct GuideRuntime {
    entries: Vec<EnemyRuntime>,
    last_tick: Option<Instant>,
}

static GUIDE_RUNTIME: Mutex<GuideRuntime> = Mutex::new(GuideRuntime {
    entries: Vec::new(),
    last_tick: None,
});

struct EnemyInfo {
    ship: usize,
    projected: [f32; 2],
    altitude: f32,
    distance: f32,
    velocity: [f32; 2],
    aim: Option<([f32; 2], f32)>,
    gun0: Option<(usize, f32)>,
    gun1: Option<(usize, f32)>,
    asm_cd: f32,
    aam_cd: f32,
    aa_count: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineFont {
    Vcr,
    Ally,
}

struct RenderLine {
    bytes: [u8; MAX_LINE_BYTES],
    len: usize,
    shown: usize,
    font: LineFont,
}

struct RenderLabel {
    projected: [f32; 2],
    edge: usize,
    lines: [Option<RenderLine>; MAX_LABEL_LINES],
    velocity_dir: Option<[f32; 2]>,
}

unsafe fn collect_enemy_info(
    player: usize,
    player_guns: Option<&PlayerGuns>,
    ships: &[usize],
    count: usize,
) -> ([Option<EnemyInfo>; GUIDE_MAX_LABELS], usize) {
    let mut infos: [Option<EnemyInfo>; GUIDE_MAX_LABELS] = std::array::from_fn(|_| None);
    let mut info_count = 0;
    let Some(player_center) = world_center(player) else {
        return (infos, 0);
    };
    for &ship in &ships[..count] {
        if ship == player || info_count >= GUIDE_MAX_LABELS {
            continue;
        }
        let side = read::<f32>(ship + crate::native::OFF_SIDE);
        if !(side < 0.0) {
            continue;
        }
        if read::<u8>(ship + crate::native::OFF_CODE) & CREATURE_CLASS_MASK != CREATURE_CLASS {
            continue;
        }
        let Some(center) = world_center(ship) else {
            continue;
        };
        let Some(projected) = project(center) else {
            continue;
        };
        if (0.0..=SCREEN_WIDTH).contains(&projected[0])
            && (0.0..=SCREEN_HEIGHT).contains(&projected[1])
        {
            continue;
        }
        let distance = (center[0] - player_center[0]).hypot(center[1] - player_center[1]);
        if !distance.is_finite() || distance < 0.0 {
            continue;
        }
        let velocity = root_velocity(ship).unwrap_or([0.0, 0.0]);
        let aim = player_guns.and_then(|guns| aim_estimate(guns, center, ship));
        infos[info_count] = Some(EnemyInfo {
            ship,
            projected,
            altitude: altitude_above_ground(ship).unwrap_or(0.0),
            distance,
            velocity,
            aim,
            gun0: gun_group_snapshot(ship, OFF_GUN_GROUP_0),
            gun1: gun_group_snapshot(ship, OFF_GUN_GROUP_1),
            asm_cd: rd::<f32>(ship + OFF_ASM_COOLDOWN).unwrap_or(0.0),
            aam_cd: rd::<f32>(ship + OFF_AAM_COOLDOWN).unwrap_or(0.0),
            aa_count: rd::<i32>(ship + OFF_AA_LAUNCH_COUNT).unwrap_or(0),
        });
        info_count += 1;
    }
    (infos, info_count)
}

fn detect_flavor(
    entry: &mut EnemyRuntime,
    info: &EnemyInfo,
    now: Instant,
) -> Option<&'static [u8]> {
    let mut event = None;
    // Main battery is gun group 1 (`+0x13c0`); group 0 (`+0x13a8`) is the secondary battery.
    if let (Some(prev), Some(cur)) = (entry.prev_gun1, info.gun1) {
        if prev.0 == cur.0 && prev.1 - cur.1 > 0.25 {
            event = Some(MAIN_BATTERY_TEXT);
        }
    }
    if let (Some(prev), Some(cur)) = (entry.prev_gun0, info.gun0) {
        if prev.0 == cur.0 && prev.1 - cur.1 > 0.25 {
            event = Some(SECONDARY_BATTERY_TEXT);
        }
    }
    if let Some(prev) = entry.prev_asm_cd {
        if info.asm_cd > prev + 0.25 {
            event = Some(ASM_TEXT);
        }
    }
    if let Some(prev) = entry.prev_aam_cd {
        if info.aam_cd > prev + 0.15 {
            event = Some(AAM_TEXT);
        }
    }
    if let Some(prev) = entry.prev_aa_count {
        if info.aa_count > prev {
            event = Some(AAM_TEXT);
        }
    }
    entry.prev_gun0 = info.gun0;
    entry.prev_gun1 = info.gun1;
    entry.prev_asm_cd = Some(info.asm_cd);
    entry.prev_aam_cd = Some(info.aam_cd);
    entry.prev_aa_count = Some(info.aa_count);

    if let Some(text) = event {
        entry.flavor = Some(text);
        entry.flavor_until = Some(now + Duration::from_secs_f32(FLAVOR_SECONDS));
    }
    if entry.flavor_until.is_some_and(|until| now >= until) {
        entry.flavor = None;
        entry.flavor_until = None;
    }
    entry.flavor
}

fn velocity_visible(entry: &EnemyRuntime, now: Instant) -> bool {
    let elapsed = now.saturating_duration_since(entry.started).as_secs_f32();
    let phase = (entry.ship % 7) as f32 * 1.3;
    ((elapsed + phase) % VELOCITY_CYCLE_SECONDS) < VELOCITY_SHOW_SECONDS
}

unsafe fn target_ship(player: usize) -> Option<usize> {
    let node = rd::<usize>(player + crate::native::OFF_TARGET)?;
    if node == 0 || !plausible(node) {
        return None;
    }
    if rd::<u8>(node + crate::native::OFF_CODE)
        .is_some_and(|code| code & CREATURE_CLASS_MASK == CREATURE_CLASS)
    {
        return Some(node);
    }
    if let Some(owner) = rd::<usize>(node + NODE_OWNER) {
        if owner != 0
            && plausible(owner)
            && rd::<u8>(owner + crate::native::OFF_CODE)
                .is_some_and(|code| code & CREATURE_CLASS_MASK == CREATURE_CLASS)
        {
            return Some(owner);
        }
    }
    let root = root_part(node)?;
    (rd::<u8>(root + crate::native::OFF_CODE)? & CREATURE_CLASS_MASK == CREATURE_CLASS)
        .then_some(root)
}

unsafe fn draw_aim_square(point: [f32; 2]) {
    let sprite = rd::<usize>(SIGN_AIM).unwrap_or(0);
    if sprite == 0 || !plausible(sprite) {
        return;
    }
    let mut point = point;
    let floor: FloorPointFn = std::mem::transmute(FLOOR_POINT);
    floor(point.as_mut_ptr());
    if !point[0].is_finite() || !point[1].is_finite() {
        return;
    }
    let set_color: SetSpriteColorFn = std::mem::transmute(SET_SPRITE_COLOR);
    (sprite as *mut f32)
        .byte_add(SPRITE_SCALE)
        .write_unaligned(1.0);
    (sprite as *mut u32)
        .byte_add(SPRITE_BLEND)
        .write_unaligned(SPRITE_BLEND_ALPHA);
    let render: RenderSpriteExFn = std::mem::transmute(RENDER_SPRITE_EX);
    // Drop shadow (down-right, ordinary alpha) then the bright yellow square.
    set_color(sprite, AIM_SHADOW_COLOR, -1);
    render(
        sprite,
        point[0] + AIM_SHADOW_OFFSET,
        point[1] + AIM_SHADOW_OFFSET,
        0.0,
        AIM_SQUARE_SCALE,
        0.0,
    );
    set_color(sprite, AIM_MARKER_COLOR, -1);
    render(sprite, point[0], point[1], 0.0, AIM_SQUARE_SCALE, 0.0);
}

/// Yellow native square at the lead point for the player's current ship target:
/// "point the guns here to hit the ship you are currently targeting".
unsafe fn draw_target_aim_square(player: usize, guns: Option<&PlayerGuns>) {
    let Some(guns) = guns else {
        return;
    };
    let Some(target) = target_ship(player) else {
        return;
    };
    if !live_ship(target) {
        return;
    }
    let Some(center) = world_center(target) else {
        return;
    };
    let Some((aim_world, _)) = aim_estimate(guns, center, target) else {
        return;
    };
    let Some(mut screen) = project(aim_world) else {
        return;
    };
    if !screen[0].is_finite() || !screen[1].is_finite() {
        return;
    }
    // Clamp so the square stays visible at the screen edge when the lead point is off-screen.
    screen[0] = screen[0].clamp(AIM_SQUARE_MARGIN, SCREEN_WIDTH - AIM_SQUARE_MARGIN);
    screen[1] = screen[1].clamp(AIM_SQUARE_MARGIN, SCREEN_HEIGHT - AIM_SQUARE_MARGIN);
    draw_aim_square(screen);
}

unsafe fn draw_fcr_guides(player: usize, guns: Option<&PlayerGuns>, ships: &[usize], count: usize) {
    let (infos, info_count) = collect_enemy_info(player, guns, ships, count);
    if info_count == 0 {
        return;
    }

    let now = Instant::now();
    let mut render_labels: [Option<RenderLabel>; GUIDE_MAX_LABELS] = std::array::from_fn(|_| None);
    let mut render_count = 0usize;

    if let Ok(mut runtime) = GUIDE_RUNTIME.try_lock() {
        let dt = runtime
            .last_tick
            .map(|last| {
                now.saturating_duration_since(last)
                    .as_secs_f32()
                    .min(MAX_REVEAL_STEP_SECONDS)
            })
            .unwrap_or(0.0);
        runtime.last_tick = Some(now);

        for info in infos.into_iter().take(info_count).flatten() {
            let index = if let Some(index) = runtime
                .entries
                .iter()
                .position(|entry| entry.ship == info.ship)
            {
                index
            } else {
                runtime.entries.push(EnemyRuntime::new(info.ship, now));
                runtime.entries.len() - 1
            };
            let entry = &mut runtime.entries[index];
            let gap = now.saturating_duration_since(entry.last_seen);
            if gap > Duration::from_millis(750) {
                entry.reset_after_gap(now);
            }
            entry.last_seen = now;

            let flavor = detect_flavor(entry, &info, now);
            // Idle flavour only: velocity/motion line appears when no weapon event is active.
            let show_velocity = flavor.is_none() && velocity_visible(entry, now);
            let speed = info.velocity[0].hypot(info.velocity[1]);

            let mut desired: [LineBuf; MAX_LABEL_LINES] = std::array::from_fn(|_| LineBuf::new());
            let mut present = [false; MAX_LABEL_LINES];
            desired[LINE_NAME] = LineBuf::from_native_string(info.ship + SHIP_DESIGN_NAME);
            present[LINE_NAME] = true;
            let _ = write!(desired[LINE_ALT], "ALT {:.0}M", info.altitude);
            present[LINE_ALT] = true;
            let _ = write!(desired[LINE_DISTANCE], "DST {:.0}M", info.distance);
            present[LINE_DISTANCE] = true;
            if let Some((_, flight)) = info.aim {
                let _ = write!(desired[LINE_AIM], "AIM ~{:.1}S", flight);
                present[LINE_AIM] = true;
            }
            if let Some(text) = flavor {
                desired[LINE_FLAVOR] = LineBuf::from_bytes(text);
                present[LINE_FLAVOR] = true;
            }
            if show_velocity && speed.is_finite() && speed >= 0.5 {
                let _ = write!(desired[LINE_VELOCITY], "VEL {:.0} KM/H MOVING", speed * 3.6);
                present[LINE_VELOCITY] = true;
            }

            for kind in 0..MAX_LABEL_LINES {
                if present[kind] {
                    if kind >= LINE_FLAVOR {
                        entry.lines[kind].set_restart(desired[kind].as_bytes());
                    } else {
                        entry.lines[kind].set_preserve(desired[kind].as_bytes());
                    }
                } else {
                    entry.lines[kind].clear();
                }
            }
            let mut base_open = true;
            for kind in 0..=LINE_AIM {
                if present[kind] {
                    if base_open {
                        entry.lines[kind].advance(dt);
                    }
                    if entry.lines[kind].shown < entry.lines[kind].len {
                        base_open = false;
                    }
                }
            }
            for kind in LINE_FLAVOR..=LINE_VELOCITY {
                if present[kind] {
                    entry.lines[kind].advance(dt);
                }
            }

            let mut render = RenderLabel {
                projected: info.projected,
                edge: edge_for(info.projected),
                lines: std::array::from_fn(|_| None),
                velocity_dir: if show_velocity && speed >= 0.5 {
                    Some([info.velocity[0] / speed, info.velocity[1] / speed])
                } else {
                    None
                },
            };
            let mut slot = 0;
            for kind in 0..MAX_LABEL_LINES {
                let line = &entry.lines[kind];
                if line.len == 0 || slot >= MAX_LABEL_LINES {
                    continue;
                }
                // SHIPNAME / ALT / DST are VCR; AIM / flavour / VEL use the allies face.
                let font = if kind <= LINE_DISTANCE {
                    LineFont::Vcr
                } else {
                    LineFont::Ally
                };
                render.lines[slot] = Some(RenderLine {
                    bytes: line.bytes,
                    len: line.len,
                    shown: line.shown,
                    font,
                });
                slot += 1;
            }
            if slot > 0 {
                render_labels[render_count] = Some(render);
                render_count += 1;
            }
        }
        runtime
            .entries
            .retain(|entry| entry.last_seen.elapsed() < Duration::from_secs(2));
    }

    if render_count == 0 {
        return;
    }
    let vcr_style = acquire_font(GUIDE_FONT, GUIDE_FONT_SCALE, 2, GUIDE_TEXT_COLOR);
    let ally_style = acquire_font(HUD_FONT, HUD_FONT_SCALE, 2, GUIDE_TEXT_COLOR);
    if vcr_style.is_none() && ally_style.is_none() {
        return;
    }
    let style_fn: StyleFontFn = std::mem::transmute(STYLE_FONT);
    let mut edge_counts = [0usize; 4];
    for label in render_labels.into_iter().flatten().take(render_count) {
        let line_count = label.lines.iter().filter(|line| line.is_some()).count();
        let slot = edge_counts[label.edge];
        edge_counts[label.edge] = slot.saturating_add(1);
        let (x, y, align, block_height) =
            label_anchor(&label.projected, label.edge, slot, line_count);

        for (index, line) in label
            .lines
            .iter()
            .filter_map(|line| line.as_ref())
            .enumerate()
        {
            if line.shown == 0 {
                continue;
            }
            let bytes = &line.bytes[..line.shown.min(line.len)];
            let line_y = y + index as f32 * HUD_LINE_HEIGHT;
            match line.font {
                LineFont::Vcr => {
                    if let Some(style) = vcr_style.as_ref() {
                        // Down-right drop shadow so the deep-red VCR readouts read over bright sky.
                        style_fn(GUIDE_FONT.as_ptr(), GUIDE_FONT_SCALE, 2, GUIDE_SHADOW_COLOR);
                        for [ox, oy] in GUIDE_DROP_SHADOW_OFFSETS {
                            render_bytes(style.font, x + ox, line_y + oy, align, bytes);
                        }
                        style_fn(GUIDE_FONT.as_ptr(), GUIDE_FONT_SCALE, 2, GUIDE_TEXT_COLOR);
                        render_bytes(style.font, x, line_y, align, bytes);
                    }
                }
                LineFont::Ally => {
                    if let Some(style) = ally_style.as_ref() {
                        // `flash_large_shadow` has its own shadow; add a down-right drop shadow too.
                        style_fn(HUD_FONT.as_ptr(), HUD_FONT_SCALE, 2, GUIDE_SHADOW_COLOR);
                        for [ox, oy] in [[2.0, 2.0], [3.0, 3.0]] {
                            render_bytes(style.font, x + ox, line_y + oy, align, bytes);
                        }
                        style_fn(HUD_FONT.as_ptr(), HUD_FONT_SCALE, 2, GUIDE_TEXT_COLOR);
                        render_bytes(style.font, x, line_y, align, bytes);
                    }
                }
            }
        }
        if let Some(direction) = label.velocity_dir {
            let icon = motion_icon_center(x, y, align, block_height, label.edge);
            draw_motion_icon(icon, direction, GUIDE_TEXT_COLOR);
        }
    }
    if let Some(style) = vcr_style {
        restore_font(GUIDE_FONT, style);
    }
    if let Some(style) = ally_style {
        restore_font(HUD_FONT, style);
    }
}

fn edge_for(point: [f32; 2]) -> usize {
    let dx = point[0] - SCREEN_CENTER[0];
    let dy = point[1] - SCREEN_CENTER[1];
    let mut best_t = f32::INFINITY;
    let mut edge = 0usize;
    if dx < 0.0 {
        let t = (SCREEN_CENTER[0] - GUIDE_MARGIN_LEFT) / -dx;
        if t < best_t {
            best_t = t;
            edge = 0; // left
        }
    } else if dx > 0.0 {
        let t = (GUIDE_MARGIN_RIGHT - SCREEN_CENTER[0]) / dx;
        if t < best_t {
            best_t = t;
            edge = 1; // right
        }
    }
    if dy < 0.0 {
        let t = (SCREEN_CENTER[1] - GUIDE_MARGIN_TOP) / -dy;
        if t < best_t {
            edge = 2; // top
        }
    } else if dy > 0.0 {
        let t = (GUIDE_MARGIN_BOTTOM - SCREEN_CENTER[1]) / dy;
        if t < best_t {
            edge = 3; // bottom
        }
    }
    edge
}

fn label_anchor(
    projected: &[f32; 2],
    edge: usize,
    slot: usize,
    line_count: usize,
) -> (f32, f32, u32, f32) {
    let px = projected[0] - SCREEN_CENTER[0];
    let py = projected[1] - SCREEN_CENTER[1];
    let block_height = HUD_LINE_HEIGHT * line_count.max(1) as f32;
    let shift = (slot as f32) * (block_height + 8.0);
    match edge {
        0 => {
            let y = (SCREEN_CENTER[1]
                + py * ((SCREEN_CENTER[0] - GUIDE_MARGIN_LEFT) / px.abs().max(1.0))
                - block_height * 0.5
                + shift)
                .clamp(
                    GUIDE_MARGIN_TOP,
                    SCREEN_HEIGHT - GUIDE_EDGE_MARGIN - block_height,
                );
            (GUIDE_MARGIN_LEFT, y, 0, block_height)
        }
        1 => {
            let y = (SCREEN_CENTER[1]
                + py * ((GUIDE_MARGIN_RIGHT - SCREEN_CENTER[0]) / px.abs().max(1.0))
                - block_height * 0.5
                + shift)
                .clamp(
                    GUIDE_MARGIN_TOP,
                    SCREEN_HEIGHT - GUIDE_EDGE_MARGIN - block_height,
                );
            (GUIDE_MARGIN_RIGHT, y, 1, block_height)
        }
        2 => {
            let x = (SCREEN_CENTER[0]
                + px * ((SCREEN_CENTER[1] - GUIDE_MARGIN_TOP) / py.abs().max(1.0))
                + shift * 3.0)
                .clamp(100.0, SCREEN_WIDTH - 100.0);
            (x, GUIDE_MARGIN_TOP, 2, block_height)
        }
        _ => {
            let x = (SCREEN_CENTER[0]
                + px * ((GUIDE_MARGIN_BOTTOM - SCREEN_CENTER[1]) / py.abs().max(1.0))
                - shift * 3.0)
                .clamp(100.0, SCREEN_WIDTH - 100.0);
            (
                x,
                SCREEN_HEIGHT - GUIDE_EDGE_MARGIN - block_height,
                2,
                block_height,
            )
        }
    }
}

fn motion_icon_center(x: f32, y: f32, align: u32, block_height: f32, edge: usize) -> [f32; 2] {
    let center = match edge {
        0 => [GUIDE_MARGIN_LEFT + 16.0, y - 18.0],
        1 => [GUIDE_MARGIN_RIGHT - 16.0, y - 18.0],
        2 => [x + 90.0, y + block_height + 18.0],
        _ => [x - 90.0, y - 18.0],
    };
    let _ = align;
    [
        center[0].clamp(22.0, SCREEN_WIDTH - 22.0),
        center[1].clamp(22.0, SCREEN_HEIGHT - 22.0),
    ]
}

unsafe fn draw_ring(x: f32, y: f32, radius: f32, argb: u32) {
    let centre = [x, y];
    let clip_min = [f32::MIN, f32::MIN];
    let clip_max = [f32::MAX, f32::MAX];
    let draw: DrawCircleFn = std::mem::transmute(DRAW_CIRCLE);
    draw(
        centre.as_ptr(),
        radius,
        argb,
        0,
        0,
        3,
        1,
        clip_min.as_ptr(),
        clip_max.as_ptr(),
    );
}

unsafe fn screen_line(from: [f32; 2], to: [f32; 2], width: f32, color: u32) {
    let draw: DrawWorldLineFn = std::mem::transmute(DRAW_WORLD_LINE);
    draw(from.into(), to.into(), width, color, 0, 1, 0.0, 1, 0.0);
}

unsafe fn draw_motion_icon(center: [f32; 2], direction: [f32; 2], color: u32) {
    draw_ring(center[0], center[1], 12.0, color);
    let tip = [
        center[0] + direction[0] * 8.0,
        center[1] + direction[1] * 8.0,
    ];
    screen_line(center, tip, 1.5, color);
    let perp = [-direction[1], direction[0]];
    let back = [tip[0] - direction[0] * 4.0, tip[1] - direction[1] * 4.0];
    screen_line(
        tip,
        [back[0] + perp[0] * 3.0, back[1] + perp[1] * 3.0],
        1.5,
        color,
    );
    screen_line(
        tip,
        [back[0] - perp[0] * 3.0, back[1] - perp[1] * 3.0],
        1.5,
        color,
    );
}

static TACTICAL_BATTLE_ADJUSTMENTS: AtomicBool = AtomicBool::new(true);

/// Sets whether CCU's tactical-battle HUD additions (`tactical_battle_adjustments`) draw.
pub(crate) fn set_tactical_battle_adjustments(enabled: bool) {
    TACTICAL_BATTLE_ADJUSTMENTS.store(enabled, Relaxed);
}

/// Draw per-frame tactical HUD additions. Call after native `combatEvents` on the
/// battle render seam (the shared CCU callback at `0x1403093fa`).
///
/// # Safety
/// Game thread, inside the native battle render pass. Reads live borrowed creature
/// and part records through bounded walks and restores the shared HUD fonts.
pub(crate) unsafe fn draw() {
    if !TACTICAL_BATTLE_ADJUSTMENTS.load(Relaxed) {
        return;
    }
    if read::<u8>(IN_COMBAT) == 0
        || read::<u8>(HUD_ENABLED) == 0
        || read::<u8>(IN_CITY) != 0
        || read::<u8>(IN_SHOP) != 0
    {
        return;
    }
    let (ships, count) = live_ships();
    let Some(player) = ships[..count]
        .iter()
        .copied()
        .find(|&ship| read::<i32>(ship + crate::native::OFF_MODE_D70) == 1)
    else {
        return;
    };
    draw_player_altitude(player);
    let guns = player_guns(player);
    draw_target_aim_square(player, guns.as_ref());
    if read::<u8>(RIGHT_PANEL_HIDDEN) == 0 && has_fcr(player) {
        draw_fcr_guides(player, guns.as_ref(), &ships, count);
    }
}

/// Unused hook placeholder kept so CCU can later add config if needed.
#[allow(dead_code)]
pub(crate) unsafe fn install(_session: &mut PatchSession) -> Result<(), String> {
    Ok(())
}
