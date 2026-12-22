//! Per-round strategic shell flight and impact rendering.
//!
//! The campaign firing plan supplies the effective-hit results. This module only displays them.
//!
//! Drawing uses the game's native `Gfx_DrawWorldLine` (`0x140248ba0`) in world-coordinate mode and
//! its `Gfx_DrawCircleClipped` (`0x140244b00`) in screen-coordinate mode. The earlier font-marker
//! overlay submitted no visible geometry on the campaign map. Native world lines perform the
//! game's own campaign projection and clipping and need no font or sprite state.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{c_char, CStr},
    mem::offset_of,
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::{
    memory::rd,
    native::{plausible, read},
    native_layout::Body,
};

use super::estimate::{flight_seconds, round_roll};

/// Bound on the map-only launch-time delay as a fraction of the nominal interval. Delays stay
/// non-negative so a map round never visually launches before the campaign schedule records it,
/// and below `1.0` so the jittered schedule stays strictly increasing.
const LAUNCH_TIME_JITTER_SHARE: f64 = 0.35;
const LAUNCH_TIME_SALT: u64 = 0x6c8e_9cf4_3a71_b5d2;

/// Map-only launch time of round `index`, in seconds from the start of the barrage. The first
/// round leaves at time zero; later rounds are delayed around their nominal tick by a seeded
/// deterministic jitter.
fn map_launch_time(seed: u64, period: f64, index: u32) -> f64 {
    if index == 0 {
        return 0.0;
    }
    let roll = round_roll(seed ^ LAUNCH_TIME_SALT, index);
    let unit = (roll >> 40) as f64 / f64::from(1u32 << 24);
    period * (f64::from(index) + unit * LAUNCH_TIME_JITTER_SHARE)
}

/// 2D Gaussian dispersion radius (one sigma, in world units) before the magazine weight scale.
/// Rounds are truncated at three sigma, matching the old scatter envelope without a grid.
const SCATTER_SIGMA_WORLD: f32 = 5.0;
/// Gaussian dispersion of the cosmetic lateral arc bow, in world units, truncated at three sigma.
const SPREAD_SIGMA_WORLD: f32 = 5.5;
const GAUSSIAN_TRUNCATION_SIGMA: f32 = 3.0;
const SCATTER_SALT: u64 = 0x2f1d_9a6c_4b83_e705;
const MAX_GAUSSIAN_ATTEMPTS: usize = 8;

/// Upper bound on individually rendered shells in one frame. All rounds remain simulated; at
/// extreme cadence the drawn rounds are sampled across the entire route instead of at the muzzle.
pub const MAX_SHELLS: usize = 24;
/// Upper bound on impact bursts drawn in one frame.
pub const MAX_IMPACTS: usize = 24;

const DRAW_WORLD_LINE: usize = 0x1_4024_8ba0;
/// `Gfx_DrawCircleClipped(centre*, radius, ARGB, zoom_scale, dashed, style, width, clip_min*,
/// clip_max*)` (`0x140244b00`): draws a circle of `radius` around `centre` from `Gfx_DrawWorldLine`
/// segments, scaled by the map's `ZOOM_LEVEL` when `zoom_scale` is set, and clipped to the given
/// world rect. `Hud_DrawMissileRangeIndicator` (`0x14027c170`) draws the strategic missile launch
/// radius with it, at `0x14027c69e`, centred on `Player_GetAimPoint` (`0x1400f4fd0`).
const DRAW_CIRCLE_CLIPPED: usize = 0x1_4024_4b00;
/// The map's zoom multiplier: `Gfx_DrawCircleClipped` scales a world radius by the float at
/// `0x1403c11c4` when its zoom-scale flag is set. `ZOOM_LEVEL` (`0x1403c11cc`) is the mode int the
/// projections test against 1.
const MAP_ZOOM_SCALE: usize = 0x1_403c_11c4;
/// The escadra's list of per-ship map bodies: sentinel head at `+0x288`, count at `+0x290`,
/// walked by `UpdateStrategicFleet` (`0x140113c30`) and `Player_GetAimPoint` (`0x1400f4fd0`).
const FLEET_MAP_BODIES: usize = 0x288;
const FLEET_MAP_BODY_COUNT: usize = 0x290;
const LIST_NEXT: usize = 0x0;
const LIST_DATA: usize = 0x10;
/// `MapShip + 0x50`: the linked `MapShipBody` (a `Body`) whose position `MapShipBody_FollowRoute`
/// steers.
const MAP_SHIP_BODY: usize = 0x50;
/// `MapShipBody` grid cell coordinates; `Player_GetAimPoint` selects the lead `(0, 0)` entry.
const MAP_SHIP_CELL_X: usize = 0x90;
const MAP_SHIP_CELL_Y: usize = 0x94;
const MAX_MAP_BODIES: usize = 64;
/// The escadra's own map position, the same `+0x150` the fleet icon body is moved to every frame.
const FLEET_POSITION: usize = 0x150;
/// The line style matches the missile radius (`style = 3`, solid, zoom-scaled); CCU uses a
/// thinner 2 px stroke than the native 5 px missile ring so the range circle stays unobtrusive.
const RING_STYLE: u32 = 3;
const RING_WIDTH: i32 = 2;
/// The missile radius's own colours: `0xffdd2727` while the target is out of reach, `0xffffffff`
/// once it is inside the launch range.
const RING_OUT_OF_RANGE: u32 = 0xffdd_2727;
const RING_IN_RANGE: u32 = 0xffff_ffff;
/// The clip rect the missile radius passes: no clipping at all, `-FLT_MAX` to `+FLT_MAX`.
const CLIP_MIN: f32 = f32::from_bits(0xff7f_ffff);
const CLIP_MAX: f32 = f32::from_bits(0x7f7f_ffff);
const WORLD_TO_SCREEN: usize = 0x1_401a_dfc0;
const MAP_ZOOM_MODE: usize = 0x1_403c_11cc;
const CURSOR_BODY: usize = 0x1_403c_0d40;
const VIEW_CENTER: usize = 0x1_4801_fd10;
const FAST_SHAKE: usize = 0x1_4807_5cf0;
const SLOW_SHAKE: usize = 0x1_4807_5cf8;
const PLAYER_ESCADRA: usize = 0x1_43a1_3eb0;
const FLEET_ALTITUDE: usize = 0x168;
const GRAPHICS_FRAME_WIDTH: usize = 0x1_43a1_58fc;
const GRAPHICS_FRAME_HEIGHT: usize = 0x1_43a1_3e5c;
/// Maximum altitude in world units, used by the native high-zoom marker parallax.
const MAX_ALTITUDE: f32 = 9000.0;
/// Parallax depth factor in `Gfx_WorldToScreenShaken`.
const PARALLAX_FACTOR: f32 = 0.3;
/// Map post-process fisheye scale (`ps_fisheye`: `tex *= 0.9`).
const FISHEYE_SCALE: f32 = 0.9;
const AIM_COLOR: u32 = 0xffff_ffff;
/// Match the native missile arrow stroke: one screen pixel thin.
const AIM_LINE_WIDTH: f32 = 1.0;
const AIM_HEAD_LENGTH: f32 = 18.0;
const BURST_FRACTION: f64 = 0.06;
const MIN_BURST_SECONDS: f64 = 15.0;
/// Give the last bursts a visible fade even when the final campaign tick jumps.
const BURST_TAIL: Duration = Duration::from_millis(650);
/// A shell is a small filled round dot. `Gfx_DrawCircleClipped` draws a ring from straight
/// segments and clamps its segment count to six below a 6 px radius, so concentric thin rings
/// close into a compact ~3.4 px disc instead of an asterisk or oversized blob.
const SHELL_DOT_RINGS_PX: [f32; 2] = [0.5, 1.2];
const SHELL_DOT_WIDTH: i32 = 1;
const SHELL_COLOR: u32 = 0xffff_f2a0;
/// Shockwave rings expand from this fraction of their final radius to the full one as the burst
/// ages, so a landing reads as a wave leaving the city rather than a static mark.
const SHOCKWAVE_START: f32 = 0.35;
/// Final screen radius of an effective hit's shockwave, before the cannon's burst scale.
const SHOCKWAVE_HIT_PX: f32 = 16.0;
/// Final screen radius of a miss's shockwave, before the cannon's burst scale.
const SHOCKWAVE_MISS_PX: f32 = 8.0;
const SHOCKWAVE_WIDTH: i32 = 2;
/// Shared HGE font helpers and fields. The VCR bitmap fonts index CP1251 bytes and are shared
/// mutable objects, so their style is saved and restored around our draw.
const GET_FONT: usize = 0x1_4017_03e0;
const STYLE_FONT: usize = 0x1_401a_8710;
const FONT_RENDER: usize = 0x1_4016_eb40;
const MEDIA_RES: usize = 0x1_43a1_19e8;
const FONT_SCALE: usize = 0x100c;
const FONT_COLOR: usize = 0x1020;
const FONT_BLEND: usize = 0x1028;
/// A VCR face from `Media/Fnt/fonts.res`; its glyph table covers CP1251 uppercase Cyrillic.
const SPEED_WARNING_FONT: &CStr = c"vcr_16";
const SPEED_WARNING_COLOR: u32 = 0xffff_0000;
/// Game yellow label tone (`0xFFE9D329`, the stock pre-combat yellow label) for `ВНЕ РАДИУСА`.
const OUT_OF_RANGE_COLOR: u32 = 0xffe9_d329;
/// Native `coreLanguage` global (`0x1403c0e1c`): 1 = Russian, 2 = English (read by
/// `Localization_FindEntry` and written by the options language button in `GUI_ClickFunc` at
/// `0x140131b0b`, matching the `native_sound` radio helper). Read live on each draw so an options
/// language switch applies without restart; Russian is selected only for `1`, with English as
/// the safe fallback for every other value.
const CORE_LANGUAGE: usize = 0x1_403c_0e1c;
const LANGUAGE_RUSSIAN: i32 = 1;

/// Warning strings replacing the estimate on the target card's hit line. Cyrillic uses single-byte
/// CP1251 glyph codes (`0xC0..0xFF`), never UTF-8: VCR bitmap fonts index glyphs by CP1251 byte and
/// `Text_DrawRotatedLabel` (`0x14016eb40`) draws byte per byte. `render_text` NUL-terminates into
/// its own stack buffer.
const TOO_FAST_TEXT_EN: &[u8] = b"TOO FAST";
/// `СЛИШКОМ БЫСТРО` in CP1251.
const TOO_FAST_TEXT_RU: &[u8] = b"\xD1\xCB\xC8\xD8\xCA\xCE\xCC\x20\xC1\xDB\xD1\xD2\xD0\xCE";
const OUT_OF_RANGE_TEXT_EN: &[u8] = b"OUT OF RANGE";
/// `ВНЕ РАДИУСА` in CP1251.
const OUT_OF_RANGE_TEXT_RU: &[u8] = b"\xC2\xCD\xC5\x20\xD0\xC0\xC4\xC8\xD3\xD1\xC0";
/// Barrage-interrupted banner passed directly to `Text_DrawRotatedLabel`, so each variant is a
/// static NUL-terminated byte slice (CP1251 `ОБСТРЕЛ ПРЕРВАН` / ASCII `BARRAGE INTERRUPTED`).
const INTERRUPTED_WARNING_TEXT_EN: &[u8] = b"BARRAGE INTERRUPTED\0";
const INTERRUPTED_WARNING_TEXT_RU: &[u8] =
    b"\xCE\xC1\xD1\xD2\xD0\xC5\xCB\x20\xCF\xD0\xC5\xD0\xC2\xC0\xCD\x00";
/// Gap between the target card's top border and the centered vcr_16 warning above it.
const SPEED_WARNING_GAP: f32 = 6.0;
const SPEED_WARNING_LINE_HEIGHT: f32 = 18.0;
/// Warning blink half-period: visible for this long, hidden for the same span.
const SPEED_WARNING_BLINK_SECONDS: f32 = 0.4;
const SCREEN_WIDTH: f32 = 1920.0;
const SCREEN_HEIGHT: f32 = 1080.0;
/// Target-city terminal card: anchored beside the selected city on the strategic map. It has no
/// border box and starts revealing the `EST.HIT` / `CIV.DMG` lines one character at a time as
/// soon as it is visible. Its animation clock only advances while the card is visible (the two
/// closest map zoom levels), so selecting a city while zoomed out starts the text on the first
/// visible frame after zooming in.
const TARGET_CARD_WIDTH: f32 = 184.0;
const TARGET_CARD_HEIGHT: f32 = 60.0;
const TARGET_CARD_GAP: f32 = 38.0;
const TARGET_CARD_MARGIN: f32 = 8.0;
const TARGET_CARD_TYPE_INTERVAL: f32 = 0.055;
const TARGET_CARD_PADDING_X: f32 = 10.0;
const TARGET_CARD_PADDING_Y: f32 = 13.0;
const TARGET_CARD_LINE_HEIGHT: f32 = 20.0;
const TARGET_CARD_COLOR: u32 = 0xffff_ffff;
/// `Media/Fnt/fonts.res` VCR face: the terminal/CRT look for the target card. Full-layout CP1251
/// font (ASCII plus Cyrillic `0xC0..0xFF`); render with left alignment at whole-pixel coordinates.
const TARGET_CARD_FONT: &CStr = c"vcr_14";
const TARGET_CARD_HIT_PREFIX_EN: &[u8] = b"EST.HIT:";
/// `В ЦЕЛЬ:` in CP1251.
const TARGET_CARD_HIT_PREFIX_RU: &[u8] = b"\xC2\x20\xD6\xC5\xCB\xDC\x3A";
const TARGET_CARD_CIV_LABEL_EN: &[u8] = b"CIV.DMG:";
/// `УЩЕРБ:` in CP1251.
const TARGET_CARD_CIV_LABEL_RU: &[u8] = b"\xD3\xD9\xC5\xD0\xC1\x3A";
/// The sad-face animation from `Media/Tex/Midground2.res` (rect 4056,2545, 28x28,
/// hotspot 14,14); `sign_angry` is the white terminal-style face shown as the damage icon.
const TARGET_CARD_FACE: &CStr = c"sign_angry";
const TARGET_CARD_FACE_SCALE: f32 = 0.5;
/// One sad-face icon cell (14 px icon plus a 2 px gap).
const TARGET_CARD_FACE_ADVANCE: f32 = 16.0;
/// Face row spacing below `CIV.DMG:`; faces sit on the first row at the text line's centre.
const TARGET_CARD_FACE_ROW_ADVANCE: f32 = 16.0;
const TARGET_CARD_FACE_CENTER_Y: f32 = 7.0;
const TARGET_CARD_FACES_PER_ROW: usize = 5;
/// At most 63 rows fit between the screen margins at 16 px each.
const TARGET_CARD_MAX_ROWS: usize = 63;
const TARGET_CARD_MAX_FACES: usize = TARGET_CARD_MAX_ROWS * TARGET_CARD_FACES_PER_ROW;
/// A face slot first lumbers through random decode glyphs like a tape load, then snaps in at
/// full size.
const TARGET_CARD_FACE_DECODE_SECONDS: f32 = 0.75;
const TARGET_CARD_FACE_STAGGER_SECONDS: f32 = 0.20;
const TARGET_CARD_DECODE_GLYPHS: &[u8] = b"#%&@?*+=<>/\\|^{}[]01XYZ";
/// Slow decode glyph cadence in nanoseconds (about 160 ms per character change).
const DECODE_GLYPH_SLOT_NANOS: u128 = 160_000_000;
/// Reverse animation when the CIV.DMG row drops below 1000 planned shells: text/faces are
/// replaced by random decode glyphs right-to-left, then disappear. Uses the same per-slot
/// decode lifetime as the spawning faces with a short stagger between adjacent cells.
const TARGET_CARD_CIV_ERASE_DECODE_SECONDS: f32 = TARGET_CARD_FACE_DECODE_SECONDS;
const TARGET_CARD_CIV_ERASE_STAGGER_SECONDS: f32 = 0.06;
/// Resource getter and sprite helpers: `GetAnimation(manager, name)` (`0x140170230`),
/// `SetColor(sprite, ARGB, index)` (`0x140172ae0`), `RenderEx(sprite, x, y, rot, sx, sy)`
/// (`0x140172aa0`). Sprites are shared objects: save and restore the tint and blend byte.
const GET_ANIMATION: usize = 0x1_4017_0230;
const SET_SPRITE_COLOR: usize = 0x1_4017_2ae0;
const RENDER_SPRITE_EX: usize = 0x1_4017_2aa0;
const SPRITE_VERTEX_COLOR: usize = 0x18;
const SPRITE_BLEND: usize = 0x168;

type GetFontFn = unsafe extern "win64" fn(*mut u8, *const c_char) -> *mut u8;
type GetAnimationFn = unsafe extern "win64" fn(*mut u8, *const c_char) -> *mut u8;
type SetSpriteColorFn = unsafe extern "win64" fn(usize, u32, i32);
type RenderSpriteExFn = unsafe extern "win64" fn(usize, f32, f32, f32, f32, f32);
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

type DrawWorldLineFn =
    unsafe extern "win64" fn(NativeVec2, NativeVec2, f32, u32, u32, u8, f32, u32, f32);

/// The 180 mm family firing the barrage, inferred from sustained rounds per mount per minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cannon {
    Single180,
    Sarmat180,
    Squall180,
}

impl Cannon {
    pub fn from_rounds_per_mount_per_minute(rate: f64) -> Self {
        if rate <= 14.0 {
            Self::Single180
        } else if rate <= 30.0 {
            Self::Sarmat180
        } else {
            Self::Squall180
        }
    }

    fn burst_scale(self) -> f32 {
        match self {
            Self::Single180 => 1.0,
            Self::Sarmat180 => 1.2,
            Self::Squall180 => 1.5,
        }
    }
}

/// Borrowed-by-value battery summary. No game pointers are retained.
#[derive(Clone, Copy, Debug)]
pub struct Composition {
    pub mounts: u32,
    pub rounds: u32,
    pub magazine_weight: u32,
    pub cannon: Cannon,
}

impl Composition {
    pub fn new(mounts: u32, rounds: u32, magazine_weight: u32, duration_seconds: f64) -> Self {
        let cannon = if mounts == 0 || !duration_seconds.is_finite() || duration_seconds <= 0.0 {
            Cannon::Single180
        } else {
            let minutes = duration_seconds / 60.0;
            let rate = f64::from(rounds) / f64::from(mounts) / minutes;
            Cannon::from_rounds_per_mount_per_minute(rate)
        };
        Self {
            mounts,
            rounds,
            magazine_weight,
            cannon,
        }
    }
}

/// One round's precomputed visual sample: jittered launch time, truncated Gaussian impact
/// scatter and lateral arc spread. Generated once from the barrage seed so every frame and the
/// campaign firing schedule agree on the same sequence.
#[derive(Clone, Copy, Debug, Default)]
struct RoundSample {
    launch_seconds: f64,
    scatter: [f32; 2],
    spread: f32,
}

/// Small splitmix64 stream used only to build the visual samples.
struct SampleRng(u64);

impl SampleRng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn next_unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Two independent standard normal samples via Box-Muller, truncated to a radius of
    /// `GAUSSIAN_TRUNCATION_SIGMA` sigmas by rejection.
    fn truncated_gaussian_pair(&mut self, sigma: f32) -> [f32; 2] {
        for _ in 0..MAX_GAUSSIAN_ATTEMPTS {
            let u1 = self.next_unit().max(f64::EPSILON);
            let u2 = self.next_unit();
            let radius = (-2.0 * u1.ln()).sqrt();
            let angle = std::f64::consts::TAU * u2;
            let x = radius * angle.cos();
            let y = radius * angle.sin();
            let limit = f64::from(GAUSSIAN_TRUNCATION_SIGMA);
            if x * x + y * y <= limit * limit {
                return [(x as f32) * sigma, (y as f32) * sigma];
            }
        }
        self.gaussian_pair_clamped(sigma)
    }

    fn gaussian_pair_clamped(&mut self, sigma: f32) -> [f32; 2] {
        let u1 = self.next_unit().max(f64::EPSILON);
        let u2 = self.next_unit();
        let radius = (-2.0 * u1.ln()).sqrt();
        let angle = std::f64::consts::TAU * u2;
        let limit = f64::from(GAUSSIAN_TRUNCATION_SIGMA);
        let mut x = radius * angle.cos();
        let mut y = radius * angle.sin();
        let length = (x * x + y * y).sqrt();
        if length > limit {
            x *= limit / length;
            y *= limit / length;
        }
        [(x as f32) * sigma, (y as f32) * sigma]
    }

    fn truncated_gaussian(&mut self, sigma: f32) -> f32 {
        for _ in 0..MAX_GAUSSIAN_ATTEMPTS {
            let u1 = self.next_unit().max(f64::EPSILON);
            let u2 = self.next_unit();
            let value = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
            if value.abs() <= f64::from(GAUSSIAN_TRUNCATION_SIGMA) {
                return (value as f32) * sigma;
            }
        }
        self.gaussian_pair_clamped(sigma)[0]
    }
}

/// Fixed arrival schedule and hit results, plus launch origins sampled from the moving battery.
#[derive(Clone, Debug)]
pub struct Plan {
    target: [f32; 2],
    last_observation: (f64, [f32; 2]),
    tracer_origins: Vec<[f32; 2]>,
    tracer_stride: u32,
    start_clock: f64,
    end_seconds: f64,
    flight_seconds: f64,
    period_seconds: f64,
    rounds: u32,
    burst_lifetime: f64,
    cannon: Cannon,
    mounts: u32,
    samples: Vec<RoundSample>,
    effective_hits: Vec<u32>,
}

impl Plan {
    pub fn new(
        origin: [f32; 2],
        target: [f32; 2],
        start_clock: f64,
        duration_seconds: f64,
        composition: Composition,
        seed: u64,
    ) -> Option<Self> {
        let finite = origin
            .iter()
            .chain(target.iter())
            .all(|value| value.is_finite());
        if !finite
            || !start_clock.is_finite()
            || !duration_seconds.is_finite()
            || duration_seconds <= 0.0
            || composition.rounds == 0
        {
            return None;
        }
        let flight_seconds = flight_seconds((target[0] - origin[0]).hypot(target[1] - origin[1]));
        let rounds = composition.rounds;
        let period_seconds = duration_seconds / f64::from(rounds);
        // Keep the same indices throughout the barrage; motion cannot change which rounds draw.
        let peak_airborne = (flight_seconds / period_seconds).ceil() as u32;
        let tracer_stride = peak_airborne.min(rounds).max(1).div_ceil(MAX_SHELLS as u32);
        let mut tracer_origins = Vec::with_capacity(rounds.div_ceil(tracer_stride) as usize);
        tracer_origins.push(origin);
        let scatter_scale = 1.0 + composition.magazine_weight.min(96) as f32 * 0.006;
        let mut rng = SampleRng::new(seed ^ SCATTER_SALT);
        let mut samples = Vec::with_capacity(rounds as usize);
        for index in 0..rounds {
            let scatter = rng.truncated_gaussian_pair(SCATTER_SIGMA_WORLD * scatter_scale);
            samples.push(RoundSample {
                launch_seconds: map_launch_time(seed, period_seconds, index),
                scatter,
                spread: rng.truncated_gaussian(SPREAD_SIGMA_WORLD),
            });
        }
        Some(Self {
            target,
            last_observation: (0.0, origin),
            tracer_origins,
            tracer_stride,
            start_clock,
            end_seconds: duration_seconds + flight_seconds,
            flight_seconds,
            period_seconds,
            rounds,
            burst_lifetime: (duration_seconds * BURST_FRACTION).max(MIN_BURST_SECONDS),
            cannon: composition.cannon,
            mounts: composition.mounts,
            samples,
            effective_hits: Vec::new(),
        })
    }

    pub fn elapsed(&self, clock: f64) -> Option<f64> {
        if !clock.is_finite() || clock < self.start_clock {
            return None;
        }
        Some((clock - self.start_clock) * 3_600.0)
    }

    pub fn active_at(&self, elapsed: f64) -> bool {
        elapsed >= 0.0
            && elapsed <= self.end_seconds + self.burst_lifetime
            && self.period_seconds > 0.0
            && self.flight_seconds > 0.0
    }

    fn launch_time(&self, index: u32) -> f64 {
        self.samples
            .get(index as usize)
            .map_or(f64::INFINITY, |sample| sample.launch_seconds)
    }

    /// Number of rounds whose launch time is at or before `time`.
    fn launches_at_or_before(&self, time: f64) -> u32 {
        let mut low = 0_u32;
        let mut high = self.rounds;
        while low < high {
            let mid = low + (high - low) / 2;
            if self.launch_time(mid) <= time {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    /// First round index whose launch time is at or after `time`.
    fn first_launch_at_or_after(&self, time: f64) -> u32 {
        let mut low = 0_u32;
        let mut high = self.rounds;
        while low < high {
            let mid = low + (high - low) / 2;
            if self.launch_time(mid) < time {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    fn last_launched(&self, elapsed: f64) -> u32 {
        self.launches_at_or_before(elapsed).saturating_sub(1)
    }

    /// Seal the origins of newly launched tracers. Interpolate during a map-time jump, but
    /// never overwrite a previous launch when the fleet turns, moves, or is deselected.
    fn record_launches(&mut self, elapsed: f64, observed: Option<[f32; 2]>) {
        let (previous_time, previous) = self.last_observation;
        if elapsed < previous_time {
            return;
        }
        let position = observed.unwrap_or(previous);
        let last = self.last_launched(elapsed) / self.tracer_stride;
        while self.tracer_origins.len() <= last as usize {
            let index = self.tracer_origins.len() as u32 * self.tracer_stride;
            let fraction = if elapsed > previous_time {
                ((self.launch_time(index) - previous_time) / (elapsed - previous_time))
                    .clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            self.tracer_origins.push([
                previous[0] + (position[0] - previous[0]) * fraction,
                previous[1] + (position[1] - previous[1]) * fraction,
            ]);
        }
        self.last_observation = (elapsed, position);
    }

    fn is_effective_hit(&self, index: u32) -> bool {
        self.effective_hits.binary_search(&index).is_ok()
    }

    fn shell_spread(&self, index: u32) -> f32 {
        self.samples
            .get(index as usize)
            .map_or(0.0, |sample| sample.spread)
    }

    fn impact_scatter(&self, index: u32) -> [f32; 2] {
        self.samples
            .get(index as usize)
            .map_or([0.0, 0.0], |sample| sample.scatter)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShellPosition {
    pub world: [f32; 2],
    /// Frozen world launch origin for this round's tracer.
    pub launch_origin: [f32; 2],
    pub progress: f32,
    pub rotation: f32,
    pub spread: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Impact {
    pub world: [f32; 2],
    pub age_fraction: f32,
    pub scatter: [f32; 2],
    pub effective: bool,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub shells: [ShellPosition; MAX_SHELLS],
    pub shell_count: usize,
    pub impacts: [Impact; MAX_IMPACTS],
    pub impact_count: usize,
    pub cannon: Cannon,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            shells: [ShellPosition::default(); MAX_SHELLS],
            shell_count: 0,
            impacts: [Impact::default(); MAX_IMPACTS],
            impact_count: 0,
            cannon: Cannon::Single180,
        }
    }
}

/// Derives visible rounds and bursts from the per-round simulation without native calls.
pub fn sample_frame(plan: &Plan, elapsed: f64) -> Frame {
    let mut frame = Frame::default();
    if !plan.active_at(elapsed) {
        return frame;
    }
    frame.cannon = plan.cannon;
    // Pin the visible subset to whole-barrage indices. A sliding stride/phase
    // swaps dots out mid-flight and looks like sparkles instead of movement.
    let stride = plan.tracer_stride;
    let last_index = plan.last_launched(elapsed);
    let first_index = plan.launches_at_or_before(elapsed - plan.flight_seconds);
    if first_index <= last_index {
        let first_visible = first_index.div_ceil(stride) * stride;
        for index in (first_visible..=last_index).step_by(stride as usize) {
            let since_launch = elapsed - plan.launch_time(index);
            if !(0.0..plan.flight_seconds).contains(&since_launch)
                || frame.shell_count >= MAX_SHELLS
            {
                continue;
            }
            let Some(&origin) = plan.tracer_origins.get((index / stride) as usize) else {
                continue;
            };
            let fraction = (since_launch / plan.flight_seconds) as f32;
            let [scatter_x, scatter_y] = plan.impact_scatter(index);
            let direction = [
                plan.target[0] + scatter_x - origin[0],
                plan.target[1] + scatter_y - origin[1],
            ];
            frame.shells[frame.shell_count] = ShellPosition {
                world: [
                    origin[0] + direction[0] * fraction,
                    origin[1] + direction[1] * fraction,
                ],
                launch_origin: origin,
                progress: fraction,
                rotation: direction[1].atan2(direction[0]),
                spread: plan.shell_spread(index) * (1.0 + plan.mounts.min(32) as f32 * 0.02),
            };
            frame.shell_count += 1;
        }
    }

    let landed = plan.launches_at_or_before(elapsed - plan.flight_seconds);
    if landed > 0 {
        let oldest = u64::from(
            plan.first_launch_at_or_after(elapsed - plan.flight_seconds - plan.burst_lifetime),
        );
        let newest = u64::from(landed - 1).min(u64::from(plan.rounds.saturating_sub(1)));
        for index in (oldest..=newest).rev() {
            if frame.impact_count >= MAX_IMPACTS {
                break;
            }
            // Only the rounds that had a dot on the map leave a shockwave: a burst belongs to the
            // shell the player watched arrive, never to one of the unsampled rounds in between.
            if index % u64::from(stride) != 0
                || plan
                    .tracer_origins
                    .get((index / u64::from(stride)) as usize)
                    .is_none()
            {
                continue;
            }
            let age = elapsed - plan.launch_time(index as u32) - plan.flight_seconds;
            if !(0.0..=plan.burst_lifetime).contains(&age) {
                continue;
            }
            frame.impacts[frame.impact_count] = Impact {
                world: plan.target,
                age_fraction: (age / plan.burst_lifetime) as f32,
                scatter: plan.impact_scatter(index as u32),
                effective: plan.is_effective_hit(index as u32),
            };
            frame.impact_count += 1;
        }
    }
    frame
}

struct PlanState {
    plan: Plan,
    elapsed: f64,
    finished_at: Option<Instant>,
    draw_logged: bool,
}

struct State {
    plans: std::collections::BTreeMap<super::FleetId, PlanState>,
}

impl State {
    const fn new() -> Self {
        Self {
            plans: std::collections::BTreeMap::new(),
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());

/// Visible-time clock for the selected target's card. Time only accumulates while the two
/// closest map zoom levels are active, so a click made while zoomed out begins typing on the
/// first visible frame after zooming in. A new selection token resets the clock.
struct TargetCardClock {
    token: Option<Instant>,
    elapsed: f32,
    last_tick: Option<Instant>,
    /// Card-clock start time for each visible upset-face slot (NaN/inf when not present).
    face_starts: [f32; TARGET_CARD_MAX_FACES],
    faces: usize,
    /// Card time when `CIV.DMG:` was first allowed to render; `None` while hidden.
    civ_started_at: Option<f32>,
    /// Card time when the reverse erase animation began after dropping below 1000 shells.
    civ_erase_started_at: Option<f32>,
    /// Number of typed CIV.DMG prefix characters captured for the current erase animation.
    civ_erasing_chars: usize,
    /// Number of sad faces captured for the current erase animation.
    civ_erasing_faces: usize,
}

impl TargetCardClock {
    const fn new() -> Self {
        Self {
            token: None,
            elapsed: 0.0,
            last_tick: None,
            face_starts: [f32::INFINITY; TARGET_CARD_MAX_FACES],
            faces: 0,
            civ_started_at: None,
            civ_erase_started_at: None,
            civ_erasing_chars: 0,
            civ_erasing_faces: 0,
        }
    }
}

static TARGET_CARD_CLOCK: Mutex<TargetCardClock> = Mutex::new(TargetCardClock::new());

/// Visible-time clock for the blinking `СЛИШКОМ БЫСТРО` line inside the target card. It resets
/// whenever the warning changes or the card is hidden, then reveals one CP1251 character per card
/// type step.
struct SpeedWarningClock {
    elapsed: f32,
    last_tick: Option<Instant>,
}

impl SpeedWarningClock {
    const fn new() -> Self {
        Self {
            elapsed: 0.0,
            last_tick: None,
        }
    }
}

static SPEED_WARNING_CLOCK: Mutex<SpeedWarningClock> = Mutex::new(SpeedWarningClock::new());

/// Which warning replaces the target card's `EST.HIT` line, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CardWarning {
    None,
    /// Firing fleet is at or above the 100 km/h limit while the target is in range.
    TooFast,
    /// Target is beyond the 100 km shelling envelope.
    OutOfRange,
}

/// How long the blinking `ОБСТРЕЛ ПРЕРВАН` warning lingers after interruption/visualization.
const INTERRUPTED_WARNING_LINGER_SECONDS: f32 = 2.5;

/// Blink clock and short-lived post-interruption state for one fleet's red `ОБСТРЕЛ ПРЕРВАН`
/// notice. While its target card is visible it draws the warning and records its anchor; after
/// the campaign visualization/raid returns (or when the card is gone) the warning lingers at that
/// anchor for [`INTERRUPTED_WARNING_LINGER_SECONDS`] with the same blink cadence.
struct InterruptedWarning {
    elapsed: f32,
    last_tick: Option<Instant>,
    armed: bool,
    linger_until: Option<Instant>,
    return_pending: bool,
    city: Option<[f32; 2]>,
    /// Screen offset from the interrupted city's projected position to the warning anchor.
    city_offset: Option<[f32; 2]>,
    anchor: Option<(f32, f32)>,
    drew_card_this_frame: bool,
}

impl InterruptedWarning {
    const fn new() -> Self {
        Self {
            elapsed: 0.0,
            last_tick: None,
            armed: false,
            linger_until: None,
            return_pending: false,
            city: None,
            city_offset: None,
            anchor: None,
            drew_card_this_frame: false,
        }
    }
}

static INTERRUPTED_WARNINGS: Mutex<BTreeMap<super::FleetId, InterruptedWarning>> =
    Mutex::new(BTreeMap::new());

pub(crate) fn begin(
    fleet: super::FleetId,
    origin: [f32; 2],
    target: [f32; 2],
    start_clock: f64,
    duration_seconds: f64,
    composition: Composition,
    seed: u64,
) {
    let Some(plan) = Plan::new(
        origin,
        target,
        start_clock,
        duration_seconds,
        composition,
        seed,
    ) else {
        return;
    };
    if let Ok(mut state) = STATE.try_lock() {
        state.plans.insert(
            fleet,
            PlanState {
                plan,
                elapsed: 0.0,
                finished_at: None,
                draw_logged: false,
            },
        );
    }
}

/// Records one launched round that resolved as an effective map hit. Rounds arrive in launch
/// order as `charge_launched` debits them, so the hit list stays sorted for impact lookups.
pub(crate) fn record_round(fleet: super::FleetId, index: u32, effective: bool) {
    if !effective {
        return;
    }
    let Ok(mut state) = STATE.try_lock() else {
        return;
    };
    let Some(entry) = state.plans.get_mut(&fleet) else {
        return;
    };
    match entry.plan.effective_hits.binary_search(&index) {
        Ok(_) => {}
        Err(position) => entry.plan.effective_hits.insert(position, index),
    }
}

pub(crate) fn clear(fleet: super::FleetId) {
    if let Ok(mut state) = STATE.try_lock() {
        state.plans.remove(&fleet);
    }
}

pub(crate) fn clear_all() {
    if let Ok(mut state) = STATE.try_lock() {
        state.plans.clear();
    }
}

pub(crate) fn active_fleets() -> Vec<super::FleetId> {
    STATE
        .try_lock()
        .map(|state| state.plans.keys().copied().collect())
        .unwrap_or_default()
}

/// Freezes one barrage plan to only the rounds that have already launched. Their launch times,
/// flight paths, tracer origins and recorded hit results are preserved, while no further rounds
/// are scheduled.
pub(crate) fn truncate(fleet: super::FleetId, rounds: u32) {
    let Ok(mut state) = STATE.try_lock() else {
        return;
    };
    if rounds == 0 {
        state.plans.remove(&fleet);
        return;
    }
    let Some(entry) = state.plans.get_mut(&fleet) else {
        return;
    };
    let plan = &mut entry.plan;
    if rounds < plan.rounds {
        plan.rounds = rounds;
        plan.end_seconds = plan.period_seconds * f64::from(rounds) + plan.flight_seconds;
        plan.samples.truncate(rounds as usize);
        let needed = ((rounds - 1) / plan.tracer_stride + 1) as usize;
        plan.tracer_origins.truncate(needed);
    }
    plan.effective_hits.retain(|&hit| hit < rounds);
}

fn sample(fleet: super::FleetId, clock: f64, origin: Option<[f32; 2]>) -> bool {
    let Ok(mut state) = STATE.try_lock() else {
        return false;
    };
    let remove = {
        let Some(entry) = state.plans.get_mut(&fleet) else {
            return false;
        };
        let Some(elapsed) = entry.plan.elapsed(clock) else {
            return false;
        };
        entry.plan.record_launches(elapsed, origin);
        let (duration, lifetime) = (entry.plan.end_seconds, entry.plan.burst_lifetime);
        if elapsed < duration {
            entry.elapsed = elapsed;
            false
        } else {
            let now = Instant::now();
            let finished = *entry.finished_at.get_or_insert(now);
            let tail = now.duration_since(finished).as_secs_f64() / BURST_TAIL.as_secs_f64();
            entry.elapsed = duration + tail * lifetime;
            tail >= 1.0
        }
    };
    if remove {
        state.plans.remove(&fleet);
        false
    } else {
        true
    }
}

/// Submits one native circle around a screen-space centre, built from the same zoom-scaled,
/// unclipped `Gfx_DrawCircleClipped` segments the game uses for its missile launch radius.
///
/// # Safety
/// Call only on the Steam 1.163 campaign render seam. The native call writes only the mod-owned
/// points it is given.
unsafe fn screen_circle(centre: [f32; 2], radius: f32, color: u32, width: i32) {
    let draw: unsafe extern "win64" fn(
        *const f32,
        f32,
        u32,
        u8,
        u8,
        u32,
        i32,
        *const f32,
        *const f32,
    ) = std::mem::transmute(DRAW_CIRCLE_CLIPPED);
    let clip_min = [CLIP_MIN, CLIP_MIN];
    let clip_max = [CLIP_MAX, CLIP_MAX];
    draw(
        centre.as_ptr(),
        radius,
        color,
        1,
        0,
        RING_STYLE,
        width,
        clip_min.as_ptr(),
        clip_max.as_ptr(),
    );
}

/// Draws the shelling radius around a screen centre using the same `Gfx_DrawCircleClipped`
/// primitive as the game's strategic missile launch radius: zoom-scaled, red while the target is
/// out of reach and white once it is inside. The caller supplies the `displayLables` range-circle
/// centre so the ring stays concentric with the native player range circles.
///
/// # Safety
/// Call only on the Steam 1.163 campaign render seam. The native call writes only the mod-owned
/// points it is given.
pub(super) unsafe fn draw_range_ring(centre: [f32; 2], radius: f32, in_range: bool) {
    if !radius.is_finite() || radius <= 0.0 {
        return;
    }
    let divisor = projection_divisor();
    screen_circle(
        centre,
        radius / divisor,
        if in_range {
            RING_IN_RANGE
        } else {
            RING_OUT_OF_RANGE
        },
        RING_WIDTH,
    );
}

/// The campaign map's own world-to-screen projection for one point, as `Gfx_DrawWorldLine` applies
/// it (`0x140248d02`).
///
/// # Safety
/// Call on the game thread; the projection takes only the mod-owned point it is given and reads the
/// fixed 1.163 zoom mode.
unsafe fn project(point: [f32; 2]) -> [f32; 2] {
    project_with_divisor(point, projection_divisor())
}

/// The campaign world-to-screen projection with an explicit zoom divisor.
///
/// # Safety
/// Call on the game thread; the projection takes only the mod-owned point it is given.
unsafe fn project_with_divisor(point: [f32; 2], divisor: f32) -> [f32; 2] {
    let mut point = point;
    let project: unsafe extern "win64" fn(*mut [f32; 2], bool, f32) =
        std::mem::transmute(WORLD_TO_SCREEN);
    project(&mut point, false, divisor);
    point
}

/// The projection divisor `Vec2_WorldToScreen` receives for the current map zoom: `1.3` in high
/// zoom (`MAP_ZOOM_MODE == 1`), `1.0` otherwise. The native strategy-map circles in `displayLables`
/// use the same divisor for both the centre and a projected test point at `anchor + (range, 0)`.
///
/// # Safety
/// Call on the game thread; reads a fixed 1.163 global.
unsafe fn projection_divisor() -> f32 {
    if read::<i32>(MAP_ZOOM_MODE) == 1 {
        1.3
    } else {
        1.0
    }
}

/// Marks the start of one map render frame so a card-drawn warning suppresses the independent
/// lingering overlay for that fleet this frame.
pub(super) fn begin_map_frame() {
    if let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() {
        for warning in warnings.values_mut() {
            warning.drew_card_this_frame = false;
        }
    }
}

/// Whether `fleet` has an armed, on-map `ОБСТРЕЛ ПРЕРВАН` warning that the target card should show.
pub(super) fn interrupted_warning_active(fleet: super::FleetId) -> bool {
    INTERRUPTED_WARNINGS
        .try_lock()
        .ok()
        .and_then(|warnings| {
            warnings
                .get(&fleet)
                .map(|warning| warning.armed && !warning.return_pending)
        })
        .unwrap_or(false)
}

/// Arms the persistent post-interruption warning for `fleet` as soon as its barrage is interrupted.
pub(super) fn arm_interrupted_warning(fleet: super::FleetId, city: Option<[f32; 2]>, now: Instant) {
    if let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() {
        let mut warning = InterruptedWarning::new();
        warning.elapsed = 0.0;
        warning.last_tick = None;
        warning.armed = true;
        warning.linger_until =
            Some(now + Duration::from_secs_f32(INTERRUPTED_WARNING_LINGER_SECONDS));
        warning.return_pending = false;
        warning.city = city;
        warning.city_offset = None;
        warning.anchor = None;
        warning.drew_card_this_frame = false;
        warnings.insert(fleet, warning);
    }
}

/// Keeps every armed warning across a CCU shelling visualization/raid or native combat scene and
/// schedules its linger when the campaign map comes back.
pub(super) fn suspend_interrupted_warning_for_scene() {
    if let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() {
        for warning in warnings.values_mut() {
            if warning.armed {
                warning.return_pending = true;
                warning.linger_until = None;
                warning.last_tick = None;
            }
        }
    }
}

/// Starts the 2.5 s blink linger for every suspended warning when the campaign map comes back.
pub(super) fn resume_interrupted_warning_on_map(now: Instant) {
    if let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() {
        let mut resumed = 0usize;
        for warning in warnings.values_mut() {
            if warning.armed && warning.return_pending {
                warning.return_pending = false;
                warning.linger_until =
                    Some(now + Duration::from_secs_f32(INTERRUPTED_WARNING_LINGER_SECONDS));
                warning.elapsed = 0.0;
                warning.last_tick = None;
                resumed += 1;
            }
        }
        if resumed > 0 {
            log::info!("CCU: ОБСТРЕЛ ПРЕРВАН warning resumed on map ({resumed} fleet(s))");
        }
    }
}

/// Drops each fleet's persistent warning once its own linger window has elapsed and no aborted
/// barrage of that fleet is still landing on the map.
pub(super) fn prune_interrupted_warning(now: Instant, aborted_owners: &BTreeSet<super::FleetId>) {
    if let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() {
        warnings.retain(|fleet, warning| {
            if !warning.armed {
                return false;
            }
            if warning.return_pending || aborted_owners.contains(fleet) {
                return true;
            }
            warning.linger_until.is_some_and(|until| now < until)
        });
    }
}

/// Records one fleet's warning city-relative offset the first time its target card lays it out;
/// later frames re-project the city and add the same offset so the text stays fixed relative to it.
pub(super) fn record_interrupted_anchor(
    fleet: super::FleetId,
    card_city: [f32; 2],
    city_screen: [f32; 2],
    center_x: f32,
    box_top: f32,
) {
    if city_screen.iter().all(|value| value.is_finite())
        && center_x.is_finite()
        && box_top.is_finite()
    {
        if let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() {
            if let Some(warning) = warnings.get_mut(&fleet) {
                let same_city = warning
                    .city
                    .is_none_or(|city| super::same_shelling_city(card_city, city));
                if warning.armed && same_city && warning.city_offset.is_none() {
                    if warning.city.is_none() {
                        warning.city = Some(card_city);
                    }
                    warning.city_offset =
                        Some([center_x - city_screen[0], box_top - city_screen[1]]);
                    warning.anchor = Some((center_x, box_top));
                }
            }
        }
    }
}

unsafe fn draw_interrupted_warning_text(center_x: f32, box_top: f32, elapsed: f32) {
    if !elapsed.is_finite() || elapsed < 0.0 {
        return;
    }
    let visible = ((elapsed / SPEED_WARNING_BLINK_SECONDS).floor() as u32).is_multiple_of(2);
    if !visible {
        return;
    }
    let manager = read::<usize>(MEDIA_RES);
    if manager == 0 {
        return;
    }
    let get_font: GetFontFn = std::mem::transmute(GET_FONT);
    let font = get_font(manager as *mut u8, SPEED_WARNING_FONT.as_ptr());
    if font.is_null() || !plausible(font as usize) {
        return;
    }
    let base = font as usize;
    let (Some(old_scale), Some(old_color), Some(old_blend)) = (
        rd::<f32>(base + FONT_SCALE),
        rd::<u32>(base + FONT_COLOR),
        rd::<i32>(base + FONT_BLEND),
    ) else {
        return;
    };
    let style: StyleFontFn = std::mem::transmute(STYLE_FONT);
    style(SPEED_WARNING_FONT.as_ptr(), 1.0, 2, SPEED_WARNING_COLOR);
    let render: RenderTextFn = std::mem::transmute(FONT_RENDER);
    let x = center_x.round();
    let y = (box_top - SPEED_WARNING_LINE_HEIGHT - SPEED_WARNING_GAP)
        .clamp(0.0, SCREEN_HEIGHT - SPEED_WARNING_LINE_HEIGHT)
        .round();
    let interrupted_text = if is_russian_language() {
        INTERRUPTED_WARNING_TEXT_RU
    } else {
        INTERRUPTED_WARNING_TEXT_EN
    };
    render(
        font,
        x,
        y,
        2,
        interrupted_text.as_ptr().cast(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        0.0,
        0.0,
    );
    style(SPEED_WARNING_FONT.as_ptr(), old_scale, old_blend, old_color);
}

fn advance_interrupted_blink(warning: &mut InterruptedWarning, now: Instant) -> f32 {
    if let Some(last) = warning.last_tick {
        warning.elapsed += now.saturating_duration_since(last).as_secs_f32().min(0.5);
    }
    warning.last_tick = Some(now);
    warning.elapsed
}

/// Draws the blinking red `ОБСТРЕЛ ПРЕРВАН` warning for `fleet` at its city-relative anchor and
/// records that the target card owns this fleet's warning draw for this frame.
///
/// # Safety
/// Call on the game thread at the post-`ps_main` campaign render seam, with the HGE resource
/// manager and native renderer live.
pub(super) unsafe fn draw_interrupted_warning(
    fleet: super::FleetId,
    card_city: [f32; 2],
    city_screen: [f32; 2],
    center_x: f32,
    box_top: f32,
) {
    let (anchor, elapsed) = {
        let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() else {
            return;
        };
        let Some(warning) = warnings.get_mut(&fleet) else {
            return;
        };
        if !warning.armed || warning.return_pending {
            return;
        }
        if let Some(city) = warning.city {
            if !super::same_shelling_city(card_city, city) {
                return;
            }
        } else {
            warning.city = Some(card_city);
        }
        warning.drew_card_this_frame = true;
        if city_screen.iter().all(|value| value.is_finite())
            && center_x.is_finite()
            && box_top.is_finite()
            && warning.city_offset.is_none()
        {
            warning.city_offset = Some([center_x - city_screen[0], box_top - city_screen[1]]);
        }
        let anchor = warning
            .city_offset
            .filter(|_| city_screen.iter().all(|value| value.is_finite()))
            .map(|offset| (city_screen[0] + offset[0], city_screen[1] + offset[1]))
            .or(warning.anchor)
            .unwrap_or((center_x, box_top));
        warning.anchor = Some(anchor);
        let elapsed = advance_interrupted_blink(warning, Instant::now());
        (anchor, elapsed)
    };
    draw_interrupted_warning_text(anchor.0, anchor.1, elapsed);
}

/// Draws every independent lingering warning whose target card is not drawing it, de-duplicating
/// fleets interrupted on the same city.
///
/// # Safety
/// Same render-seam contract as [`draw_interrupted_warning`].
pub(super) unsafe fn draw_lingering_interrupted_warning() {
    let draws = {
        let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() else {
            return;
        };
        let now = Instant::now();
        let card_drawn_cities: Vec<[f32; 2]> = warnings
            .values()
            .filter(|warning| warning.drew_card_this_frame)
            .filter_map(|warning| warning.city)
            .collect();
        let mut drawn_cities: Vec<[f32; 2]> = Vec::new();
        let mut draws = Vec::new();
        for warning in warnings.values_mut() {
            if !warning.armed || warning.drew_card_this_frame || warning.return_pending {
                continue;
            }
            if !warning.linger_until.is_some_and(|until| now < until) {
                continue;
            }
            if let Some(city) = warning.city {
                if card_drawn_cities
                    .iter()
                    .any(|&drawn| super::same_shelling_city(drawn, city))
                    || drawn_cities
                        .iter()
                        .any(|&drawn| super::same_shelling_city(drawn, city))
                {
                    continue;
                }
            }
            if warning.city_offset.is_none() {
                // No card layout was observed before the transition: derive a default
                // city-relative offset once from the target card geometry.
                if let Some(city) = warning.city {
                    let screen = project(city);
                    if screen.iter().all(|value| value.is_finite()) {
                        let layout = target_card_layout(screen, 0.0, 0, 0, 0);
                        let center_x = layout.left + TARGET_CARD_WIDTH * 0.5;
                        warning.city_offset = Some([center_x - screen[0], layout.top - screen[1]]);
                    }
                }
            }
            let anchor = warning
                .city
                .zip(warning.city_offset)
                .and_then(|(city, offset)| {
                    let screen = project(city);
                    screen
                        .iter()
                        .all(|value| value.is_finite())
                        .then_some((screen[0] + offset[0], screen[1] + offset[1]))
                })
                .or(warning.anchor);
            if let Some(position) = anchor {
                warning.anchor = Some(position);
            }
            if let Some(city) = warning.city {
                drawn_cities.push(city);
            }
            let elapsed = advance_interrupted_blink(warning, now);
            draws.push((anchor, elapsed));
        }
        draws
    };
    for (anchor, elapsed) in draws {
        let (center_x, box_top) = anchor.unwrap_or((SCREEN_WIDTH * 0.5, SCREEN_HEIGHT * 0.25));
        draw_interrupted_warning_text(center_x, box_top, elapsed);
    }
}

/// Fully resets every fleet's `ОБСТРЕЛ ПРЕРВАН` warning state (normal off-map exit / campaign reload).
pub(super) fn clear_interrupted_warning() {
    if let Ok(mut warnings) = INTERRUPTED_WARNINGS.try_lock() {
        warnings.clear();
    }
}

/// Submits one native world-space line. Width and colour are screen-space HGE quad properties.
pub(super) unsafe fn world_line(from: [f32; 2], to: [f32; 2], width: f32, color: u32) {
    let draw: DrawWorldLineFn = std::mem::transmute(DRAW_WORLD_LINE);
    draw(from.into(), to.into(), width, color, 0, 0, 0.0, 1, 0.0);
}

/// Submits one native screen-space line into the same pre-fisheye batch the targeting arrow
/// uses. The endpoints are already the map's projected screen coordinates.
pub(super) unsafe fn screen_line(from: [f32; 2], to: [f32; 2], width: f32, color: u32) {
    let draw: DrawWorldLineFn = std::mem::transmute(DRAW_WORLD_LINE);
    draw(from.into(), to.into(), width, color, 0, 1, 0.0, 1, 0.0);
}

/// Renders one text slice at a whole-pixel position using the already-styled VCR font and
/// optionally returns its rendered width for placing the dynamic `N` or face icons after it.
unsafe fn render_ascii(font: *mut u8, x: f32, y: f32, bytes: &[u8], width_out: Option<&mut f32>) {
    render_text(font, x, y, 0, bytes, width_out);
}

/// Renders one text slice with an explicit HGE alignment (0 left, 1 right, 2 centre) using the
/// already-styled VCR font.
unsafe fn render_text(
    font: *mut u8,
    x: f32,
    y: f32,
    align: u32,
    bytes: &[u8],
    width_out: Option<&mut f32>,
) {
    if bytes.is_empty() {
        if let Some(width) = width_out {
            *width = 0.0;
        }
        return;
    }
    let mut buffer = [0u8; 48];
    let length = bytes.len().min(buffer.len() - 1);
    buffer[..length].copy_from_slice(&bytes[..length]);
    let render: RenderTextFn = std::mem::transmute(FONT_RENDER);
    let width_ptr = width_out.map_or(std::ptr::null_mut(), |width| width as *mut f32);
    render(
        font,
        x.round(),
        y.round(),
        align,
        buffer.as_ptr().cast(),
        width_ptr,
        std::ptr::null_mut(),
        0.0,
        0.0,
    );
}

/// Draws the `Midground2` `sign_angry` sad-face animation at the given screen positions.
/// The animation is a shared object, so its tint and blend byte are restored afterward.
unsafe fn draw_sad_faces(manager: *mut u8, centres: &[[f32; 2]]) {
    if centres.is_empty() {
        return;
    }
    let get_animation: GetAnimationFn = std::mem::transmute(GET_ANIMATION);
    let sprite = get_animation(manager, TARGET_CARD_FACE.as_ptr());
    if sprite.is_null() || !plausible(sprite as usize) {
        return;
    }
    let base = sprite as usize;
    let (Some(old_color), Some(old_blend)) = (
        rd::<u32>(base + SPRITE_VERTEX_COLOR),
        rd::<u32>(base + SPRITE_BLEND),
    ) else {
        return;
    };
    let set_color: SetSpriteColorFn = std::mem::transmute(SET_SPRITE_COLOR);
    set_color(base, TARGET_CARD_COLOR, -1);
    (base as *mut u32).byte_add(SPRITE_BLEND).write_unaligned(0);
    let render_ex: RenderSpriteExFn = std::mem::transmute(RENDER_SPRITE_EX);
    for &[cx, cy] in centres {
        render_ex(
            base,
            cx.round(),
            cy.round(),
            0.0,
            TARGET_CARD_FACE_SCALE,
            TARGET_CARD_FACE_SCALE,
        );
    }
    set_color(base, old_color, -1);
    (base as *mut u32)
        .byte_add(SPRITE_BLEND)
        .write_unaligned(old_blend);
}

/// Formats expected hits in tenths as a decimal string (`24` -> `"2.4"`).
fn expected_hits_digits(tenths: u32, buffer: &mut [u8; 8]) -> &[u8] {
    let value = tenths.min(999_999);
    let mut whole = value / 10;
    let fraction = (value % 10) as u8;
    let mut start = buffer.len();
    start -= 1;
    buffer[start] = b'0' + fraction;
    start -= 1;
    buffer[start] = b'.';
    loop {
        start -= 1;
        buffer[start] = b'0' + (whole % 10) as u8;
        whole /= 10;
        if whole == 0 {
            break;
        }
    }
    &buffer[start..]
}

/// True when the active game language is Russian (`coreLanguage == 1`); English is the fallback.
unsafe fn is_russian_language() -> bool {
    read::<i32>(CORE_LANGUAGE) == LANGUAGE_RUSSIAN
}

fn target_card_hit_prefix(russian: bool) -> &'static [u8] {
    if russian {
        TARGET_CARD_HIT_PREFIX_RU
    } else {
        TARGET_CARD_HIT_PREFIX_EN
    }
}

fn target_card_civ_label(russian: bool) -> &'static [u8] {
    if russian {
        TARGET_CARD_CIV_LABEL_RU
    } else {
        TARGET_CARD_CIV_LABEL_EN
    }
}

/// Builds the full line-2 reveal prefix (the exact `CIV.DMG:` / `УЩЕРБ:` label plus one trailing
/// space) in caller scratch space so the face row keeps its original space slot, pixel offset and
/// typewriter/erase timing.
fn target_card_civ_prefix(russian: bool, scratch: &mut [u8; 16]) -> &[u8] {
    let label = target_card_civ_label(russian);
    let len = label.len();
    scratch[..len].copy_from_slice(label);
    scratch[len] = b' ';
    &scratch[..len + 1]
}

/// One random decode/erase glyph from the shared glyph alphabet for a slot and clock tick.
fn decode_glyph(decode_slot: u64, index: usize) -> u8 {
    let mut mixed = decode_slot ^ (index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    mixed ^= mixed >> 30;
    mixed = mixed.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed ^= mixed >> 27;
    mixed = mixed.wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^= mixed >> 31;
    TARGET_CARD_DECODE_GLYPHS[(mixed as usize) % TARGET_CARD_DECODE_GLYPHS.len()]
}

/// Draws the selected artillery target's terminal card beside its city on the strategic map.
///
/// The card is only shown on the two closest strategic-map zoom levels (`MAP_ZOOM_MODE` 1 and
/// 2). It has no border box: text starts typing one cell at a time immediately, beginning with
/// `EST.HIT:<decimal>` (or `В ЦЕЛЬ:<decimal>` in Russian). The `CIV.DMG:` (`УЩЕРБ:` in Russian)
/// line and its every-full-1000-shells `Midground2`
/// `sign_angry` upset faces (0-999 none, 1000-1999 one, ...) are rendered only while `faces` is
/// `Some` (target in firing range and at least 1000 planned shells); their typewriter/decode
/// animation starts when that condition first becomes true. Faces wrap five
/// per row and add a 16 px row, with each new slot first flickering through random decode glyphs
/// and then snapping in at full size. When the condition turns false after the row was visible
/// (for example 1000 -> 990 shells), the row and its faces run the decode animation in reverse
/// right-to-left before disappearing. The animation clock only advances while the card is
/// visible; a later change to the estimate only changes the numeric field, and the static labels
/// do not retype. Because this is the immediate-mode map seam, all visible primitives are
/// resubmitted each frame, but only the estimate string is rebuilt from the live firing solution.
///
/// # Safety
/// Call on the game thread at the Steam 1.163 campaign render seam (`on_map_frame`), with the
/// map renderer active and `city` finite world coordinates.
struct TargetCardFrame {
    elapsed: f32,
    face_starts: [f32; TARGET_CARD_MAX_FACES],
    civ_started_at: Option<f32>,
    civ_erase_started_at: Option<f32>,
    civ_erasing_chars: usize,
    civ_erasing_faces: usize,
    label_reveal_end: f32,
}

fn advance_target_card_clock(
    now: Instant,
    selected_at: Instant,
    line1_len: usize,
    civ_prefix_len: usize,
    show_civ_damage: bool,
    face_count: usize,
) -> Option<TargetCardFrame> {
    let Ok(mut clock) = TARGET_CARD_CLOCK.try_lock() else {
        return None;
    };
    if clock.token != Some(selected_at) {
        clock.token = Some(selected_at);
        clock.elapsed = 0.0;
        clock.last_tick = None;
        clock.faces = 0;
        clock.face_starts.fill(f32::INFINITY);
        clock.civ_started_at = None;
        clock.civ_erase_started_at = None;
        clock.civ_erasing_chars = 0;
        clock.civ_erasing_faces = 0;
    }
    if let Some(last) = clock.last_tick {
        clock.elapsed += now.saturating_duration_since(last).as_secs_f32().min(0.5);
    }
    clock.last_tick = Some(now);
    let line1_end = line1_len as f32 * TARGET_CARD_TYPE_INTERVAL;
    if show_civ_damage {
        // Back at 1000+ shells: cancel any reverse erase in progress.
        clock.civ_erase_started_at = None;
        clock.civ_erasing_chars = 0;
        clock.civ_erasing_faces = 0;
    } else if clock.civ_erase_started_at.is_none() {
        let visible_chars = clock.civ_started_at.map_or(0, |start| {
            if clock.elapsed >= start {
                (((clock.elapsed - start) / TARGET_CARD_TYPE_INTERVAL).floor() as usize + 1)
                    .min(civ_prefix_len)
            } else {
                0
            }
        });
        let visible_faces = clock.faces.min(TARGET_CARD_MAX_FACES);
        if visible_chars != 0 || visible_faces != 0 {
            clock.civ_erase_started_at = Some(clock.elapsed);
            clock.civ_erasing_chars = visible_chars;
            clock.civ_erasing_faces = visible_faces;
        }
    }
    if let Some(start) = clock.civ_erase_started_at {
        let slots = clock.civ_erasing_chars + clock.civ_erasing_faces;
        let duration = if slots == 0 {
            0.0
        } else {
            slots.saturating_sub(1) as f32 * TARGET_CARD_CIV_ERASE_STAGGER_SECONDS
                + TARGET_CARD_CIV_ERASE_DECODE_SECONDS
        };
        if clock.elapsed - start >= duration {
            clock.civ_erase_started_at = None;
            clock.civ_erasing_chars = 0;
            clock.civ_erasing_faces = 0;
        }
    }
    let civ_started_at = if show_civ_damage {
        match clock.civ_started_at {
            Some(start) => Some(start),
            None => {
                let start = clock.elapsed.max(line1_end);
                clock.civ_started_at = Some(start);
                Some(start)
            }
        }
    } else {
        clock.civ_started_at = None;
        None
    };
    let erase_end = clock.civ_erase_started_at.map(|start| {
        let slots = clock.civ_erasing_chars + clock.civ_erasing_faces;
        if slots == 0 {
            start
        } else {
            start
                + slots.saturating_sub(1) as f32 * TARGET_CARD_CIV_ERASE_STAGGER_SECONDS
                + TARGET_CARD_CIV_ERASE_DECODE_SECONDS
        }
    });
    let label_reveal_end = match civ_started_at {
        Some(start) => start + civ_prefix_len as f32 * TARGET_CARD_TYPE_INTERVAL,
        None => erase_end.map_or(line1_end, |end| line1_end.max(end)),
    };
    let old_faces = clock.faces;
    if face_count < old_faces {
        for slot in &mut clock.face_starts[face_count..old_faces] {
            *slot = f32::INFINITY;
        }
    } else if face_count > old_faces {
        let wave_start = clock.elapsed.max(label_reveal_end);
        for index in old_faces..face_count {
            clock.face_starts[index] =
                wave_start + (index - old_faces) as f32 * TARGET_CARD_FACE_STAGGER_SECONDS;
        }
    }
    clock.faces = face_count;
    Some(TargetCardFrame {
        elapsed: clock.elapsed,
        face_starts: clock.face_starts,
        civ_started_at,
        civ_erase_started_at: clock.civ_erase_started_at,
        civ_erasing_chars: clock.civ_erasing_chars,
        civ_erasing_faces: clock.civ_erasing_faces,
        label_reveal_end,
    })
}

struct TargetCardLayout {
    left: f32,
    top: f32,
    face_rows: usize,
    reveal: usize,
}

fn target_card_layout(
    screen: [f32; 2],
    elapsed: f32,
    line1_len: usize,
    face_count: usize,
    erasing_faces: usize,
) -> TargetCardLayout {
    let layout_faces = face_count.max(erasing_faces);
    let face_rows = if layout_faces == 0 {
        1
    } else {
        layout_faces.div_ceil(TARGET_CARD_FACES_PER_ROW)
    };
    let card_height =
        TARGET_CARD_HEIGHT + face_rows.saturating_sub(1) as f32 * TARGET_CARD_FACE_ROW_ADVANCE;
    let mut left = screen[0] + TARGET_CARD_GAP;
    if left + TARGET_CARD_WIDTH > SCREEN_WIDTH - TARGET_CARD_MARGIN {
        left = screen[0] - TARGET_CARD_GAP - TARGET_CARD_WIDTH;
    }
    let max_left = SCREEN_WIDTH - TARGET_CARD_WIDTH - TARGET_CARD_MARGIN;
    let left = left.clamp(TARGET_CARD_MARGIN, max_left.max(TARGET_CARD_MARGIN));
    let max_top = SCREEN_HEIGHT - card_height - TARGET_CARD_MARGIN;
    let top =
        (screen[1] - card_height * 0.5).clamp(TARGET_CARD_MARGIN, max_top.max(TARGET_CARD_MARGIN));
    let reveal = ((elapsed / TARGET_CARD_TYPE_INTERVAL).floor() as usize + 1).min(line1_len);
    TargetCardLayout {
        left,
        top,
        face_rows,
        reveal,
    }
}

struct CardFont {
    manager: usize,
    font: *mut u8,
    old_scale: f32,
    old_color: u32,
    old_blend: i32,
}

unsafe fn acquire_card_font() -> Option<CardFont> {
    let manager = read::<usize>(MEDIA_RES);
    if manager == 0 {
        return None;
    }
    let get_font: GetFontFn = std::mem::transmute(GET_FONT);
    let font = get_font(manager as *mut u8, TARGET_CARD_FONT.as_ptr());
    if font.is_null() || !plausible(font as usize) {
        return None;
    }
    let base = font as usize;
    let (Some(old_scale), Some(old_color), Some(old_blend)) = (
        rd::<f32>(base + FONT_SCALE),
        rd::<u32>(base + FONT_COLOR),
        rd::<i32>(base + FONT_BLEND),
    ) else {
        return None;
    };
    Some(CardFont {
        manager,
        font,
        old_scale,
        old_color,
        old_blend,
    })
}

unsafe fn target_card_warning_visible(warning: CardWarning, card_complete: bool) -> Option<bool> {
    match warning {
        CardWarning::TooFast => {
            if !card_complete {
                return Some(true);
            }
            let now = Instant::now();
            let Ok(mut warning) = SPEED_WARNING_CLOCK.try_lock() else {
                return None;
            };
            if let Some(last) = warning.last_tick {
                warning.elapsed += now.saturating_duration_since(last).as_secs_f32().min(0.5);
            }
            warning.last_tick = Some(now);
            let warning_elapsed = warning.elapsed;
            Some(
                warning_elapsed.is_finite()
                    && warning_elapsed >= 0.0
                    && ((warning_elapsed / SPEED_WARNING_BLINK_SECONDS).floor() as u32)
                        .is_multiple_of(2),
            )
        }
        CardWarning::OutOfRange | CardWarning::None => {
            clear_speed_warning();
            Some(true)
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "target-card line rendering keeps font, animation, and reveal state explicit"
)]
unsafe fn draw_target_card_line1(
    font: *mut u8,
    text_x: f32,
    line1_y: f32,
    warning: CardWarning,
    warning_text: Option<&'static [u8]>,
    warning_visible: bool,
    reveal: usize,
    line1_len: usize,
    hit_prefix: &[u8],
    digits: &[u8],
    estimate_retyped_at: Option<Instant>,
    style: StyleFontFn,
) {
    if let Some(bytes) = warning_text {
        if warning_visible {
            let shown = reveal.min(bytes.len());
            if shown > 0 {
                let color = match warning {
                    CardWarning::OutOfRange => OUT_OF_RANGE_COLOR,
                    CardWarning::TooFast | CardWarning::None => SPEED_WARNING_COLOR,
                };
                style(TARGET_CARD_FONT.as_ptr(), 1.0, 2, color);
                render_ascii(font, text_x, line1_y, &bytes[..shown], None);
                style(TARGET_CARD_FONT.as_ptr(), 1.0, 2, TARGET_CARD_COLOR);
            }
        }
        return;
    }
    let shown = reveal.min(line1_len);
    if shown < hit_prefix.len() {
        render_ascii(font, text_x, line1_y, &hit_prefix[..shown], None);
        return;
    }
    let mut prefix_width = 0.0f32;
    render_ascii(font, text_x, line1_y, hit_prefix, Some(&mut prefix_width));
    let line1_complete = reveal >= line1_len;
    let digits_shown = if line1_complete {
        match estimate_retyped_at {
            Some(retyped_at) => {
                let elapsed = Instant::now()
                    .saturating_duration_since(retyped_at)
                    .as_secs_f32();
                if elapsed.is_finite() && elapsed >= 0.0 {
                    ((elapsed / TARGET_CARD_TYPE_INTERVAL).floor() as usize).min(digits.len())
                } else {
                    digits.len()
                }
            }
            None => digits.len(),
        }
    } else {
        (shown - hit_prefix.len()).min(digits.len())
    };
    if digits_shown > 0 {
        render_ascii(
            font,
            text_x + prefix_width,
            line1_y,
            &digits[..digits_shown],
            None,
        );
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "target-card damage row rendering keeps font, animation, and face state explicit"
)]
unsafe fn draw_target_card_civ_damage(
    font: *mut u8,
    manager: usize,
    text_x: f32,
    line1_y: f32,
    elapsed: f32,
    civ_started_at: f32,
    civ_prefix: &[u8],
    face_starts: &[f32; TARGET_CARD_MAX_FACES],
    face_count: usize,
    face_rows: usize,
    decode_slot: u64,
) {
    if elapsed < civ_started_at {
        return;
    }
    let reveal = (((elapsed - civ_started_at) / TARGET_CARD_TYPE_INTERVAL).floor() as usize + 1)
        .min(civ_prefix.len());
    if reveal == 0 {
        return;
    }
    let line2_y = line1_y + TARGET_CARD_LINE_HEIGHT;
    if reveal < civ_prefix.len() {
        render_ascii(font, text_x, line2_y, &civ_prefix[..reveal], None);
        return;
    }
    let mut prefix_width = 0.0f32;
    render_ascii(font, text_x, line2_y, civ_prefix, Some(&mut prefix_width));
    let face_start_x = text_x + prefix_width;
    let face_start_y = line2_y + TARGET_CARD_FACE_CENTER_Y;
    for row in 0..face_rows {
        let mut batch = [[0.0f32; 2]; TARGET_CARD_FACES_PER_ROW];
        let mut ready = 0;
        for column in 0..TARGET_CARD_FACES_PER_ROW {
            let index = row * TARGET_CARD_FACES_PER_ROW + column;
            if index >= face_count {
                break;
            }
            let started_at = face_starts[index];
            if !started_at.is_finite() {
                continue;
            }
            let face_time = elapsed - started_at;
            if face_time < 0.0 {
                continue;
            }
            let centre = [
                face_start_x + TARGET_CARD_FACE_ADVANCE * (column as f32 + 0.5),
                face_start_y + row as f32 * TARGET_CARD_FACE_ROW_ADVANCE,
            ];
            if face_time < TARGET_CARD_FACE_DECODE_SECONDS {
                let glyph = decode_glyph(decode_slot, index);
                render_text(font, centre[0], line2_y, 2, &[glyph], None);
            } else {
                batch[ready] = centre;
                ready += 1;
            }
        }
        if ready > 0 {
            draw_sad_faces(manager as *mut u8, &batch[..ready]);
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "target-card erase rendering keeps font, animation, and slot state explicit"
)]
unsafe fn draw_target_card_civ_erase(
    font: *mut u8,
    manager: usize,
    text_x: f32,
    line1_y: f32,
    elapsed: f32,
    erase_started_at: f32,
    erasing_chars: usize,
    erasing_faces: usize,
    civ_prefix: &[u8],
    face_rows: usize,
    decode_slot: u64,
) {
    let erase_elapsed = elapsed - erase_started_at;
    if erase_elapsed < 0.0 {
        return;
    }
    let characters = erasing_chars.min(civ_prefix.len());
    let faces = erasing_faces.min(TARGET_CARD_MAX_FACES);
    let slots = characters + faces;
    if slots == 0 {
        return;
    }
    let line2_y = line1_y + TARGET_CARD_LINE_HEIGHT;
    let mut prefix_buffer = [0u8; 32];
    let mut prefix_shown = 0usize;
    let mut prefix_gone = false;
    for (index, &byte) in civ_prefix.iter().enumerate().take(characters) {
        let start = (slots - 1 - index) as f32 * TARGET_CARD_CIV_ERASE_STAGGER_SECONDS;
        let elapsed_for_slot = erase_elapsed - start;
        if elapsed_for_slot < 0.0 {
            prefix_buffer[prefix_shown] = byte;
            prefix_shown += 1;
        } else if elapsed_for_slot < TARGET_CARD_CIV_ERASE_DECODE_SECONDS {
            prefix_buffer[prefix_shown] = decode_glyph(decode_slot, index);
            prefix_shown += 1;
        } else {
            prefix_gone = true;
            break;
        }
    }
    let mut prefix_width = 0.0f32;
    if prefix_shown != 0 {
        render_ascii(
            font,
            text_x,
            line2_y,
            &prefix_buffer[..prefix_shown],
            Some(&mut prefix_width),
        );
    }
    if faces == 0 || prefix_gone {
        return;
    }
    let face_start_x = text_x + prefix_width;
    let face_start_y = line2_y + TARGET_CARD_FACE_CENTER_Y;
    for row in 0..face_rows {
        let mut batch = [[0.0f32; 2]; TARGET_CARD_FACES_PER_ROW];
        let mut ready = 0;
        for column in 0..TARGET_CARD_FACES_PER_ROW {
            let index = row * TARGET_CARD_FACES_PER_ROW + column;
            if index >= faces {
                break;
            }
            let slot = characters + index;
            let start = (slots - 1 - slot) as f32 * TARGET_CARD_CIV_ERASE_STAGGER_SECONDS;
            let elapsed_for_slot = erase_elapsed - start;
            let centre = [
                face_start_x + TARGET_CARD_FACE_ADVANCE * (column as f32 + 0.5),
                face_start_y + row as f32 * TARGET_CARD_FACE_ROW_ADVANCE,
            ];
            if elapsed_for_slot < 0.0 {
                batch[ready] = centre;
                ready += 1;
            } else if elapsed_for_slot < TARGET_CARD_CIV_ERASE_DECODE_SECONDS {
                let glyph = decode_glyph(decode_slot, slot);
                render_text(font, centre[0], line2_y, 2, &[glyph], None);
            }
        }
        if ready > 0 {
            draw_sad_faces(manager as *mut u8, &batch[..ready]);
        }
    }
}

pub(super) unsafe fn draw_target_card(
    fleet: super::FleetId,
    city: [f32; 2],
    selected_at: Instant,
    estimated_hits_tenths: u32,
    estimate_retyped_at: Option<Instant>,
    faces: Option<u32>,
    warning: CardWarning,
    interrupted: bool,
) {
    let reset_warnings = || {
        if let Ok(mut warning) = SPEED_WARNING_CLOCK.try_lock() {
            warning.elapsed = 0.0;
            warning.last_tick = None;
        }
    };
    let visible = matches!(read::<i32>(MAP_ZOOM_MODE), 1 | 2);
    if !visible {
        if let Ok(mut clock) = TARGET_CARD_CLOCK.try_lock() {
            clock.last_tick = None;
        }
        reset_warnings();
        return;
    }
    let screen = project(city);
    if !screen.iter().all(|value| value.is_finite()) {
        reset_warnings();
        return;
    }
    let russian = is_russian_language();
    let hit_prefix = target_card_hit_prefix(russian);
    let mut civ_prefix_scratch = [0u8; 16];
    let civ_prefix = target_card_civ_prefix(russian, &mut civ_prefix_scratch);
    let mut digits_buffer = [0u8; 8];
    let digits = expected_hits_digits(estimated_hits_tenths, &mut digits_buffer);
    let warning_text = match warning {
        CardWarning::None => None,
        CardWarning::TooFast => Some(if russian {
            TOO_FAST_TEXT_RU
        } else {
            TOO_FAST_TEXT_EN
        }),
        CardWarning::OutOfRange => Some(if russian {
            OUT_OF_RANGE_TEXT_RU
        } else {
            OUT_OF_RANGE_TEXT_EN
        }),
    };
    let line1_len = warning_text.map_or(hit_prefix.len() + digits.len(), |bytes| bytes.len());
    let (show_civ_damage, face_count) = match faces {
        Some(faces) => (
            true,
            usize::try_from(faces)
                .unwrap_or(usize::MAX)
                .min(TARGET_CARD_MAX_FACES),
        ),
        None => (false, 0),
    };
    let now = Instant::now();
    let Some(frame) = advance_target_card_clock(
        now,
        selected_at,
        line1_len,
        civ_prefix.len(),
        show_civ_damage,
        face_count,
    ) else {
        return;
    };
    if !frame.elapsed.is_finite() || frame.elapsed < 0.0 {
        return;
    }
    let layout = target_card_layout(
        screen,
        frame.elapsed,
        line1_len,
        face_count,
        frame.civ_erasing_faces,
    );
    let center_x = layout.left + TARGET_CARD_WIDTH * 0.5;
    if interrupted {
        record_interrupted_anchor(fleet, city, screen, center_x, layout.top);
    }
    let Some(card_font) = acquire_card_font() else {
        reset_warnings();
        return;
    };
    let style: StyleFontFn = std::mem::transmute(STYLE_FONT);
    style(TARGET_CARD_FONT.as_ptr(), 1.0, 2, TARGET_CARD_COLOR);

    let text_x = layout.left + TARGET_CARD_PADDING_X;
    let line1_y = layout.top + TARGET_CARD_PADDING_Y;
    let decode_slot = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| (time.as_nanos() / DECODE_GLYPH_SLOT_NANOS) as u64)
        .unwrap_or(0);
    let face_animation_end = if face_count == 0 {
        0.0
    } else {
        let last_start = frame.face_starts[..face_count]
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .fold(0.0f32, f32::max);
        last_start + TARGET_CARD_FACE_DECODE_SECONDS
    };
    let card_complete = frame.elapsed >= frame.label_reveal_end.max(face_animation_end);
    let Some(warning_visible) = target_card_warning_visible(warning, card_complete) else {
        return;
    };
    draw_target_card_line1(
        card_font.font,
        text_x,
        line1_y,
        warning,
        warning_text,
        warning_visible,
        layout.reveal,
        line1_len,
        hit_prefix,
        digits,
        estimate_retyped_at,
        style,
    );
    if let Some(civ_started_at) = frame.civ_started_at {
        draw_target_card_civ_damage(
            card_font.font,
            card_font.manager,
            text_x,
            line1_y,
            frame.elapsed,
            civ_started_at,
            civ_prefix,
            &frame.face_starts,
            face_count,
            layout.face_rows,
            decode_slot,
        );
    }
    if let Some(erase_started_at) = frame.civ_erase_started_at {
        draw_target_card_civ_erase(
            card_font.font,
            card_font.manager,
            text_x,
            line1_y,
            frame.elapsed,
            erase_started_at,
            frame.civ_erasing_chars,
            frame.civ_erasing_faces,
            civ_prefix,
            layout.face_rows,
            decode_slot,
        );
    }
    style(
        TARGET_CARD_FONT.as_ptr(),
        card_font.old_scale,
        card_font.old_blend,
        card_font.old_color,
    );

    if !card_complete {
        reset_warnings();
        return;
    }
    if interrupted {
        clear_speed_warning();
        draw_interrupted_warning(fleet, city, screen, center_x, layout.top);
    }
}

fn clear_speed_warning() {
    if let Ok(mut warning) = SPEED_WARNING_CLOCK.try_lock() {
        warning.elapsed = 0.0;
        warning.last_tick = None;
    }
}

/// The lead `(0, 0)` per-ship map body of `fleet`, matching `Player_GetAimPoint` (`0x1400f4fd0`).
///
/// # Safety
/// Call with `fleet` a live escadra revalidated in this callback; every pointer is read once and
/// never retained.
unsafe fn flagship_map_body(fleet: usize) -> Option<usize> {
    if rd::<usize>(fleet + FLEET_MAP_BODY_COUNT)? == 0 {
        return None;
    }
    let head = rd::<usize>(fleet + FLEET_MAP_BODIES)?;
    if !plausible(head) {
        return None;
    }
    let mut node = rd::<usize>(head + LIST_NEXT)?;
    let mut fallback = None;
    for _ in 0..MAX_MAP_BODIES {
        if node == head || !plausible(node) {
            break;
        }
        if let Some(map_ship) = rd::<usize>(node + LIST_DATA).filter(|&ptr| plausible(ptr)) {
            if let Some(body) = rd::<usize>(map_ship + MAP_SHIP_BODY).filter(|&ptr| plausible(ptr))
            {
                if fallback.is_none() {
                    fallback = Some(body);
                }
                let cell_x = rd::<i32>(map_ship + MAP_SHIP_CELL_X).unwrap_or(1);
                let cell_y = rd::<i32>(map_ship + MAP_SHIP_CELL_Y).unwrap_or(1);
                if cell_x == 0 && cell_y == 0 {
                    return Some(body);
                }
            }
        }
        node = rd::<usize>(node + LIST_NEXT)?;
    }
    fallback
}

/// A live fleet's drawn map marker in world coordinates plus the camera depth the high-zoom
/// marker path passes to `Gfx_WorldToScreenShaken`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FleetMarker {
    pub(super) world: [f32; 2],
    pub(super) camera_depth: f32,
}

/// Where a fleet is drawn on the map, in world coordinates, with the high-zoom marker depth.
///
/// Mirrors `Player_GetAimPoint`: zoomed out, the fleet is drawn as the escadra circle at its
/// logical position (`+0x150`). In high zoom the game draws the lead `(0, 0)` per-ship
/// `MapShipBody` steered by `MapShip_FollowRoute` (`0x1401186a0`), so that body is followed.
///
/// # Safety
/// Call with `fleet` a live escadra revalidated in this callback; every pointer is read once and
/// never retained.
pub(super) unsafe fn drawn_fleet_marker(fleet: usize) -> Option<FleetMarker> {
    if read::<i32>(MAP_ZOOM_MODE) == 1 {
        if let Some(body) = flagship_map_body(fleet) {
            if let Some(position) = rd::<[f32; 2]>(body + offset_of!(Body, position_x))
                .filter(|pos| pos.iter().all(|value| value.is_finite()))
            {
                let camera_depth = map_ship_camera_depth(body);
                return Some(FleetMarker {
                    world: position,
                    camera_depth,
                });
            }
        }
    }
    let world = rd::<[f32; 2]>(fleet + FLEET_POSITION)
        .filter(|pos| pos.iter().all(|value| value.is_finite()))?;
    Some(FleetMarker {
        world,
        camera_depth: 1.0,
    })
}

/// Where a fleet is drawn on the map, in world coordinates.
///
/// # Safety
/// Call with `fleet` a live escadra revalidated in this callback; every pointer is read once and
/// never retained.
pub(super) unsafe fn drawn_fleet_position(fleet: usize) -> Option<[f32; 2]> {
    drawn_fleet_marker(fleet).map(|marker| marker.world)
}

/// `MapShipBody_GetAdjustedDepth` (`0x1400f5200`, vtable slot `+0x1d0`): the body's depth minus
/// the linked escadra's altitude term. Falls back to `1.0` when the depth cannot be read.
///
/// # Safety
/// `body` is a live `MapShipBody` pointer read from the fleet's map-body list on the game thread.
unsafe fn map_ship_camera_depth(body: usize) -> f32 {
    // Body.z is at +0x90c; the mark Link node pointer is at +0xa50 and its altitude at +0x168.
    let z = rd::<f32>(body + 0x90c).filter(|value| value.is_finite());
    let Some(z) = z else {
        return 1.0;
    };
    let node = rd::<usize>(body + 0xa50).unwrap_or(0);
    if node != 0 {
        if let Some(altitude) = rd::<f32>(node + FLEET_ALTITUDE).filter(|value| value.is_finite()) {
            let adjusted = z - (altitude / MAX_ALTITUDE) * PARALLAX_FACTOR;
            if adjusted.is_finite() {
                return adjusted;
            }
        }
    }
    z
}

/// `Gfx_WorldToScreenShaken` (`0x140216bb0`): offset added to an already-projected point for
/// the high-zoom marker parallax. `camera_distance` is `MapShipBody_GetAdjustedDepth`.
///
/// # Safety
/// Call on the game thread; reads fixed 1.163 globals and the live player escadra altitude.
unsafe fn shaken_offset(screen: [f32; 2], camera_distance: f32) -> Option<[f32; 2]> {
    if !camera_distance.is_finite() {
        return None;
    }
    let s = (1.0 - camera_distance).max(0.0).sqrt();
    let player: usize = read(PLAYER_ESCADRA);
    let altitude = if player != 0 {
        rd::<f32>(player + FLEET_ALTITUDE)
            .filter(|value| value.is_finite())
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let depth = camera_distance + (altitude / MAX_ALTITUDE) * PARALLAX_FACTOR;
    if !depth.is_finite() || depth.abs() <= f32::EPSILON {
        return None;
    }
    let zoom = rd::<f32>(MAP_ZOOM_SCALE)?;
    let view = rd::<[f32; 2]>(VIEW_CENTER)?;
    let fast = rd::<[f32; 2]>(FAST_SHAKE)?;
    let slow = rd::<[f32; 2]>(SLOW_SHAKE)?;
    if !zoom.is_finite()
        || !view.iter().all(|value| value.is_finite())
        || !fast.iter().all(|value| value.is_finite())
        || !slow.iter().all(|value| value.is_finite())
    {
        return None;
    }
    let centre = [
        view[0] - (fast[0] + slow[0]) * zoom,
        view[1] - (fast[1] + slow[1]) * zoom,
    ];
    let factor = PARALLAX_FACTOR * s / depth;
    let offset = [
        (screen[0] - centre[0]) * factor,
        (screen[1] - centre[1]) * factor,
    ];
    offset
        .iter()
        .all(|value| value.is_finite())
        .then_some(offset)
}

/// Screen space centre of the native `displayLables` range circles around a fleet.
///
/// `displayLables` (`0x14010a980`) centres the white radar/FCR circle and the player range
/// circle on the raw fleet anchor (`fleet + 0x150`) projected with the current zoom divisor
/// (`1.3` in high zoom, `1.0` otherwise), never on the lead `MapShipBody` cache and without
/// the high-zoom `Gfx_WorldToScreenShaken` parallax offset. The artillery range ring follows
/// the same centre so it stays concentric with the native player range circles at every zoom.
///
/// # Safety
/// Call only on the Steam 1.163 campaign render seam, with `fleet` a live escadra revalidated in
/// this callback.
pub(super) unsafe fn range_circle_centre(fleet: usize) -> Option<[f32; 2]> {
    let world = rd::<[f32; 2]>(fleet + FLEET_POSITION)
        .filter(|pos| pos.iter().all(|value| value.is_finite()))?;
    let screen = project_with_divisor(world, projection_divisor());
    screen
        .iter()
        .all(|value| value.is_finite())
        .then_some(screen)
}

/// Screen space of the drawn white fleet marker in the map's pre-fisheye target, matching the
/// native missile-arrow origin (`Player_GetAimPoint`/`Hud_MissileRangeIndicator`). At high zoom
/// this includes the `1.3` projection divisor and the altitude-dependent parallax offset.
///
/// # Safety
/// Call only on the Steam 1.163 campaign render seam, with `fleet` a live escadra revalidated in
/// this callback.
pub(super) unsafe fn marker_screen_position(fleet: usize) -> Option<[f32; 2]> {
    let marker = drawn_fleet_marker(fleet)?;
    let screen = project_with_divisor(marker.world, projection_divisor());
    if !screen.iter().all(|value| value.is_finite()) {
        return None;
    }
    let screen = if read::<i32>(MAP_ZOOM_MODE) == 1 {
        let offset = shaken_offset(screen, marker.camera_depth).unwrap_or([0.0, 0.0]);
        [screen[0] + offset[0], screen[1] + offset[1]]
    } else {
        screen
    };
    screen
        .iter()
        .all(|value| value.is_finite())
        .then_some(screen)
}

/// Pre-fisheye screen space of a world point (e.g. a selected target city), matching the native
/// missile-arrow target projection: divisor `1.3` in high zoom, else `1.0`.
///
/// # Safety
/// Call on the Steam 1.163 campaign render seam; the projection takes only the mod-owned point.
pub(super) unsafe fn target_screen_position(point: [f32; 2]) -> Option<[f32; 2]> {
    if !point.iter().all(|value| value.is_finite()) {
        return None;
    }
    let projected = project_with_divisor(point, projection_divisor());
    projected
        .iter()
        .all(|value| value.is_finite())
        .then_some(projected)
}

/// Whether a pre-fisheye screen point lies inside the ring `draw_range_ring` draws around
/// `centre`: the same world radius, scaled by the same zoom multiplier the circle primitive
/// applies.
///
/// # Safety
/// Call on the game thread; the zoom multiplier is a fixed 1.163 global.
pub(super) unsafe fn ring_contains(centre: [f32; 2], radius: f32, point: [f32; 2]) -> bool {
    let scale = read::<f32>(MAP_ZOOM_SCALE) / projection_divisor();
    if !scale.is_finite() || !radius.is_finite() || scale <= 0.0 {
        return false;
    }
    (point[0] - centre[0]).hypot(point[1] - centre[1]) <= radius * scale
}

/// The cursor in post-`ps_main` raw screen space (top-left origin).
///
/// # Safety
/// Call only on the Steam 1.163 campaign render seam, with the live cursor owned by the game thread.
pub(super) unsafe fn cursor_tip() -> Option<[f32; 2]> {
    // Input_HandleMouseMove (0x140187260) keeps this cursor body's position centered on the view.
    let cursor: usize = read(CURSOR_BODY);
    if !plausible(cursor) {
        return None;
    }
    let [cursor_x, cursor_y] = rd::<[f32; 2]>(cursor + offset_of!(Body, position_x))?;
    let [center_x, center_y]: [f32; 2] = read(VIEW_CENTER);
    let tip = [cursor_x + center_x, cursor_y + center_y];
    tip.iter().all(|value| value.is_finite()).then_some(tip)
}

/// Maps a post-`ps_main` raw cursor pixel back into the pre-fisheye source position that
/// `ps_fisheye` maps to that pixel, so a pre-fisheye line can end exactly on the cursor.
///
/// # Safety
/// Call on the game thread with the map post-processing globals live.
unsafe fn inverse_fisheye(point: [f32; 2]) -> Option<[f32; 2]> {
    let width = read::<i32>(GRAPHICS_FRAME_WIDTH);
    let height = read::<i32>(GRAPHICS_FRAME_HEIGHT);
    let (width, height) = if width > 0 && height > 0 {
        (width as f32, height as f32)
    } else {
        (SCREEN_WIDTH, SCREEN_HEIGHT)
    };
    let nx = (point[0] / width - 0.5) * 2.0 * FISHEYE_SCALE;
    let ny = (point[1] / height - 0.5) * 2.0 * FISHEYE_SCALE;
    let tx = nx * (1.0 + ny * ny / 9.0);
    let ty = ny * (1.0 + nx * nx / 9.0);
    let source = [(tx * 0.5 + 0.5) * width, (ty * 0.5 + 0.5) * height];
    source
        .iter()
        .all(|value| value.is_finite())
        .then_some(source)
}

/// The live cursor in the pre-fisheye map target, for arrows drawn before `ps_fisheye`.
///
/// # Safety
/// Call only on the Steam 1.163 campaign render seam, with the live cursor owned by the game thread.
pub(super) unsafe fn cursor_pre_fisheye_tip() -> Option<[f32; 2]> {
    inverse_fisheye(cursor_tip()?)
}

/// Draws a fleet-to-cursor arrow in the map's pre-fisheye target. `origin` is the drawn white
/// marker screen position from [`marker_screen_position`], and the tip is the cursor mapped back
/// through `ps_fisheye` so it lands exactly on the unwarped cursor after the post pass.
///
/// # Safety
/// Call only at the pre-fisheye map seam, with the live cursor owned by the game thread.
pub(super) unsafe fn draw_targeting_arrow(origin: [f32; 2]) {
    let Some(tip) = cursor_pre_fisheye_tip() else {
        return;
    };
    draw_arrow(origin, tip);
}

/// Draws the same 1 px ship arrow to an explicit pre-fisheye screen-space tip.
///
/// # Safety
/// Call only at the pre-fisheye map seam with finite screen-space points.
pub(super) unsafe fn draw_arrow(origin: [f32; 2], tip: [f32; 2]) {
    if !origin
        .iter()
        .chain(tip.iter())
        .all(|value| value.is_finite())
    {
        return;
    }
    let dx = tip[0] - origin[0];
    let dy = tip[1] - origin[1];
    let length = dx.hypot(dy);
    if !length.is_finite() || length < 1.0 {
        return;
    }
    let head = AIM_HEAD_LENGTH.min(length * 0.5) / length;
    let back = [tip[0] - dx * head, tip[1] - dy * head];
    let side = [-dy * head * 0.5, dx * head * 0.5];
    let draw: DrawWorldLineFn = std::mem::transmute(DRAW_WORLD_LINE);
    for (from, to) in [
        (origin, tip),
        (tip, [back[0] + side[0], back[1] + side[1]]),
        (tip, [back[0] - side[0], back[1] - side[1]]),
    ] {
        draw(
            from.into(),
            to.into(),
            AIM_LINE_WIDTH,
            AIM_COLOR,
            0,
            1,
            0.0,
            1,
            0.0,
        );
    }
}

/// Draws each airborne round as one filled disc: a dot, nothing else. The circle primitive takes a
/// screen centre and scales its radius by the map's zoom multiplier, so the screen-pixel radii are
/// divided by that multiplier here.
///
/// # Safety
/// Call on the Steam 1.163 campaign render seam with the native line renderer live.
unsafe fn draw_shells(frame: &Frame, camera_depth: f32) {
    let zoom_scale: f32 = read(MAP_ZOOM_SCALE);
    if !zoom_scale.is_finite() || zoom_scale <= 0.0 {
        return;
    }
    let high_zoom = read::<i32>(MAP_ZOOM_MODE) == 1;
    let divisor = projection_divisor();
    for shell in frame.shells.iter().take(frame.shell_count) {
        let direction = [shell.rotation.cos(), shell.rotation.sin()];
        let side = [-direction[1], direction[0]];
        let curvature = (std::f32::consts::PI * shell.progress).sin();
        let spread = shell.spread * 0.35 * curvature;
        let arc = curvature * 1.5;
        let mut centre = project_with_divisor(
            [
                shell.world[0] + side[0] * spread,
                shell.world[1] + side[1] * spread - arc,
            ],
            divisor,
        );
        if !centre.iter().all(|value| value.is_finite()) {
            continue;
        }
        // High-zoom markers carry the altitude-dependent parallax offset; fade the launch-point
        // offset out along the flight so the round starts on the drawn white marker and lands on
        // the plain city projection.
        if high_zoom {
            let origin_screen = project_with_divisor(shell.launch_origin, divisor);
            if origin_screen.iter().all(|value| value.is_finite()) {
                let offset = shaken_offset(origin_screen, camera_depth).unwrap_or([0.0, 0.0]);
                let remaining = (1.0 - shell.progress).clamp(0.0, 1.0);
                centre[0] += offset[0] * remaining;
                centre[1] += offset[1] * remaining;
            }
        }
        for radius in SHELL_DOT_RINGS_PX {
            screen_circle(centre, radius / zoom_scale, SHELL_COLOR, SHELL_DOT_WIDTH);
        }
    }
}

/// Draws each landed round as a shockwave: one ring that expands from the landing point and fades.
/// The circle primitive takes a screen centre and scales its radius by the map's zoom multiplier,
/// so a screen-pixel radius is divided by that multiplier here.
unsafe fn draw_impacts(frame: &Frame) {
    let zoom_scale: f32 = read(MAP_ZOOM_SCALE);
    if !zoom_scale.is_finite() || zoom_scale <= 0.0 {
        return;
    }
    for impact in frame.impacts.iter().take(frame.impact_count) {
        let centre = project([
            impact.world[0] + impact.scatter[0],
            impact.world[1] + impact.scatter[1],
        ]);
        if !centre.iter().all(|value| value.is_finite()) {
            continue;
        }
        let age = impact.age_fraction.clamp(0.0, 1.0);
        let fade = (1.0 - age).clamp(0.2, 1.0);
        let alpha = (fade * if impact.effective { 255.0 } else { 120.0 }) as u32;
        let color = (alpha << 24)
            | if impact.effective {
                0x00ff_7838
            } else {
                0x00ff_d0a0
            };
        let radius_px = frame.cannon.burst_scale()
            * if impact.effective {
                SHOCKWAVE_HIT_PX
            } else {
                SHOCKWAVE_MISS_PX
            }
            * (SHOCKWAVE_START + age * (1.0 - SHOCKWAVE_START));
        screen_circle(centre, radius_px / zoom_scale, color, SHOCKWAVE_WIDTH);
    }
}

/// Draws one barrage's current per-round simulation at the parent's native map-render seam.
unsafe fn draw(fleet: super::FleetId, camera_depth: f32) {
    let (frame, rounds, effective_hits, origin, target, newly_logged) = {
        let Ok(mut state) = STATE.try_lock() else {
            return;
        };
        let Some(entry) = state.plans.get_mut(&fleet) else {
            return;
        };
        if !entry.plan.active_at(entry.elapsed) {
            return;
        }
        let newly_logged = !entry.draw_logged;
        entry.draw_logged = true;
        (
            sample_frame(&entry.plan, entry.elapsed),
            entry.plan.rounds,
            entry.plan.effective_hits.len(),
            entry.plan.last_observation.1,
            entry.plan.target,
            newly_logged,
        )
    };
    if newly_logged {
        log::info!(
            "CCU: shelling native-line frame: {} airborne, {} bursts, {rounds} simulated rounds, {effective_hits} effective hits, origin={origin:?}, target={target:?}",
            frame.shell_count,
            frame.impact_count,
        );
    }
    draw_shells(&frame, camera_depth);
    draw_impacts(&frame);
}

pub(crate) unsafe fn draw_with_clock_for(
    fleet: super::FleetId,
    clock: f64,
    marker: Option<FleetMarker>,
) {
    let origin = marker.map(|marker| marker.world);
    let camera_depth = marker.map_or(1.0, |marker| marker.camera_depth);
    if sample(fleet, clock, origin) {
        draw(fleet, camera_depth);
    }
}
