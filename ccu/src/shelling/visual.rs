//! Per-round strategic shell flight and impact rendering.
//!
//! The campaign firing plan supplies the effective-hit results. This module only displays them.
//!
//! Drawing uses the game's native `Gfx_DrawWorldLine` (`0x140248ba0`) in world-coordinate mode and
//! its `Gfx_DrawCircleClipped` (`0x140244b00`) in screen-coordinate mode. The earlier font-marker
//! overlay submitted no visible geometry on the campaign map. Native world lines perform the
//! game's own campaign projection and clipping and need no font or sprite state.

use std::{
    ffi::{c_char, CStr},
    mem::offset_of,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    time::{Duration, Instant},
};

use crate::{
    memory::rd,
    native::{plausible, read},
    native_layout::Body,
};

use super::estimate::flight_seconds;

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
const AIM_COLOR: u32 = 0xffff_ffff;
/// Match the native `MISSILE_MARK` line stroke: one screen pixel thin.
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
/// `СБРОСЬ СКОРОСТЬ` encoded as CP1251 bytes (the byte-indexed HGE glyph table) and
/// NUL-terminated.
const SPEED_WARNING_TEXT: &[u8] =
    b"\xD1\xC1\xD0\xCE\xD1\xDC\x20\xD1\xCA\xCE\xD0\xCE\xD1\xD2\xDC\x00";
/// `ОБСТРЕЛ ПРЕРВАН` ("shelling interrupted") in CP1251 with NUL terminator.
const INTERRUPTED_WARNING_TEXT: &[u8] =
    b"\xCE\xC1\xD1\xD2\xD0\xC5\xCB\x20\xCF\xD0\xC5\xD0\xC2\xC0\xCD\x00";
/// Gap between the target card's top border and the centered vcr_16 warning above it.
const SPEED_WARNING_GAP: f32 = 6.0;
const SPEED_WARNING_LINE_HEIGHT: f32 = 18.0;
/// Warning blink half-period: visible for this long, hidden for the same span.
const SPEED_WARNING_BLINK_SECONDS: f32 = 0.4;
const SCREEN_WIDTH: f32 = 1920.0;
const SCREEN_HEIGHT: f32 = 1080.0;
/// Target-city terminal card: sized like half a desktop context menu, anchored beside the
/// selected city on the strategic map. It is a border-only white rectangle that grows in
/// discrete terminal-like steps, then reveals the `EST.HIT` / `CIV.DMG` lines one character
/// at a time. Its animation clock only advances while the card is visible (the two closest
/// map zoom levels), so selecting a city while zoomed out does not start the build early.
const TARGET_CARD_WIDTH: f32 = 150.0;
const TARGET_CARD_HEIGHT: f32 = 60.0;
const TARGET_CARD_GAP: f32 = 38.0;
const TARGET_CARD_MARGIN: f32 = 8.0;
/// Old-terminal growth: the rectangle holds five discrete size levels rather than easing
/// continuously through every intermediate pixel width/height.
const TARGET_CARD_GROW_STEPS: u32 = 5;
const TARGET_CARD_GROW_STEP_SECONDS: f32 = 0.065;
const TARGET_CARD_TYPE_INTERVAL: f32 = 0.055;
const TARGET_CARD_BORDER_WIDTH: f32 = 2.0;
const TARGET_CARD_PADDING_X: f32 = 12.0;
const TARGET_CARD_PADDING_Y: f32 = 13.0;
const TARGET_CARD_LINE_HEIGHT: f32 = 20.0;
const TARGET_CARD_COLOR: u32 = 0xffff_ffff;
/// `Media/Fnt/fonts.res` VCR face: the terminal/CRT look for the target card. ASCII glyphs
/// cover both lines; render with left alignment at whole-pixel coordinates.
const TARGET_CARD_FONT: &CStr = c"vcr_14";
const TARGET_CARD_HIT_PREFIX: &[u8] = b"EST.HIT:";
const TARGET_CARD_CIV_PREFIX: &[u8] = b"CIV.DMG: ";
/// The sad-face animation from `Media/Tex/Midground2.res` (rect 4056,2545, 28x28,
/// hotspot 14,14); `sign_angry` is the white terminal-style face shown as the damage icon.
const TARGET_CARD_FACE: &CStr = c"sign_angry";
const TARGET_CARD_FACE_SCALE: f32 = 0.5;
/// One sad-face icon cell of the typewriter sequence (14 px icon plus a 2 px gap).
const TARGET_CARD_SKULL_ADVANCE: f32 = 16.0;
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
    magazine_weight: u32,
    effective_hits: Vec<u32>,
}

impl Plan {
    pub fn new(
        origin: [f32; 2],
        target: [f32; 2],
        start_clock: f64,
        duration_seconds: f64,
        composition: Composition,
        effective_hits: Vec<u32>,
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
            magazine_weight: composition.magazine_weight,
            effective_hits,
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
        f64::from(index) * self.period_seconds
    }

    fn last_launched(&self, elapsed: f64) -> u32 {
        super::estimate::launched_rounds(elapsed, self.period_seconds, self.rounds) - 1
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

    fn shell_spread(index: u32) -> f32 {
        ((index.wrapping_mul(37) % 17) as f32 - 8.0) * 2.0
    }

    fn impact_scatter(&self, index: u32) -> [f32; 2] {
        let scale = 1.0 + self.magazine_weight.min(96) as f32 * 0.006;
        [
            ((index.wrapping_mul(29) % 13) as f32 - 6.0) * 2.5 * scale,
            ((index.wrapping_mul(53) % 11) as f32 - 5.0) * 2.5 * scale,
        ]
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShellPosition {
    pub world: [f32; 2],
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
    let first_index =
        (((elapsed - plan.flight_seconds) / plan.period_seconds).floor() as i64 + 1).max(0) as u32;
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
                progress: fraction,
                rotation: direction[1].atan2(direction[0]),
                spread: Plan::shell_spread(index) * (1.0 + plan.mounts.min(32) as f32 * 0.02),
            };
            frame.shell_count += 1;
        }
    }

    let landed_latest = ((elapsed - plan.flight_seconds) / plan.period_seconds).floor() as i64;
    if landed_latest >= 0 {
        let oldest = (((elapsed - plan.flight_seconds - plan.burst_lifetime) / plan.period_seconds)
            .floor() as i64)
            .max(0);
        let newest = (landed_latest as u64).min(u64::from(plan.rounds.saturating_sub(1)));
        for step in 0..newest.saturating_sub(oldest as u64) + 1 {
            if frame.impact_count >= MAX_IMPACTS {
                break;
            }
            let index = newest - step;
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

struct State {
    plan: Option<Plan>,
    elapsed: f64,
    finished_at: Option<Instant>,
}

impl State {
    const fn new() -> Self {
        Self {
            plan: None,
            elapsed: 0.0,
            finished_at: None,
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());
static DRAW_LOGGED: AtomicBool = AtomicBool::new(false);

/// Visible-time clock for the selected target's card. Time only accumulates while the two
/// closest map zoom levels are active, so a click made while zoomed out begins growing on
/// the first visible frame after zooming in. A new selection token resets the clock.
struct TargetCardClock {
    token: Option<Instant>,
    elapsed: f32,
    last_tick: Option<Instant>,
}

impl TargetCardClock {
    const fn new() -> Self {
        Self {
            token: None,
            elapsed: 0.0,
            last_tick: None,
        }
    }
}

static TARGET_CARD_CLOCK: Mutex<TargetCardClock> = Mutex::new(TargetCardClock::new());

/// Visible-time clock for the centered `СБРОСЬ СКОРОСТЬ` warning. It resets whenever the
/// warning or the target card is hidden, then reveals one CP1251 character per card type step.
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

/// Blink clock for the red `ОБСТРЕЛ ПРЕРВАН` notice shown above the shelling status box while an
/// interrupted barrage's launched shells are still resolving.
struct InterruptedWarningClock {
    elapsed: f32,
    last_tick: Option<Instant>,
}

impl InterruptedWarningClock {
    const fn new() -> Self {
        Self {
            elapsed: 0.0,
            last_tick: None,
        }
    }
}

static INTERRUPTED_WARNING_CLOCK: Mutex<InterruptedWarningClock> =
    Mutex::new(InterruptedWarningClock::new());

pub(crate) fn begin(
    origin: [f32; 2],
    target: [f32; 2],
    start_clock: f64,
    duration_seconds: f64,
    composition: Composition,
    effective_hits: Vec<u32>,
) {
    let Some(plan) = Plan::new(
        origin,
        target,
        start_clock,
        duration_seconds,
        composition,
        effective_hits,
    ) else {
        return;
    };
    if let Ok(mut state) = STATE.try_lock() {
        state.plan = Some(plan);
        state.elapsed = 0.0;
        state.finished_at = None;
        DRAW_LOGGED.store(false, Relaxed);
    }
}

pub(crate) fn clear() {
    if let Ok(mut state) = STATE.try_lock() {
        state.plan = None;
        state.elapsed = 0.0;
        state.finished_at = None;
    }
}

/// Freezes the active barrage plan to only the rounds that have already launched. Their launch
/// times, flight paths and tracer origins are preserved, while no further rounds are scheduled.
pub(crate) fn truncate(rounds: u32, effective_hits: Vec<u32>) {
    let Ok(mut state) = STATE.try_lock() else {
        return;
    };
    let Some(plan) = state.plan.as_mut() else {
        return;
    };
    if rounds == 0 {
        state.plan = None;
        state.elapsed = 0.0;
        state.finished_at = None;
        return;
    }
    if rounds < plan.rounds {
        plan.rounds = rounds;
        plan.end_seconds = plan.period_seconds * f64::from(rounds) + plan.flight_seconds;
        let needed = ((rounds - 1) / plan.tracer_stride + 1) as usize;
        plan.tracer_origins.truncate(needed);
    }
    plan.effective_hits = effective_hits;
}

fn sample(clock: f64, origin: Option<[f32; 2]>) -> bool {
    let Ok(mut state) = STATE.try_lock() else {
        return false;
    };
    let Some(plan) = state.plan.as_mut() else {
        return false;
    };
    let Some(elapsed) = plan.elapsed(clock) else {
        return false;
    };
    plan.record_launches(elapsed, origin);
    let (duration, lifetime) = (plan.end_seconds, plan.burst_lifetime);
    if elapsed < duration {
        state.elapsed = elapsed;
        return true;
    }
    let now = Instant::now();
    let finished = *state.finished_at.get_or_insert(now);
    let tail = now.duration_since(finished).as_secs_f64() / BURST_TAIL.as_secs_f64();
    state.elapsed = duration + tail * lifetime;
    tail < 1.0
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

/// Draws the shelling radius around a screen centre the way the game draws its strategic missile
/// launch radius: one `Gfx_DrawCircleClipped` call, zoom-scaled, red while the target is out of
/// reach and white once it is inside.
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
    let mut point = point;
    let project: unsafe extern "win64" fn(*mut [f32; 2], bool, f32) =
        std::mem::transmute(WORLD_TO_SCREEN);
    project(&mut point, false, projection_divisor());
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

/// Draws the blinking red Russian "too fast to shell" warning centered above the target card.
///
/// The message is encoded as CP1251 because `hgeFont::Render` indexes its 256-glyph table by raw
/// byte, and `vcr_16` carries the CP1251 uppercase Cyrillic glyphs. The shared font's scale,
/// colour and blend are restored afterwards.
///
/// # Safety
/// Call on the game thread at the Steam 1.163 campaign render seam (`on_map_frame`), with the
/// HGE resource manager and native renderer live.
unsafe fn draw_speed_warning(center_x: f32, card_top: f32, elapsed: f32) {
    let visible = if elapsed.is_finite() && elapsed >= 0.0 {
        ((elapsed / SPEED_WARNING_BLINK_SECONDS).floor() as u32).is_multiple_of(2)
    } else {
        true
    };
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
    let y = (card_top - SPEED_WARNING_LINE_HEIGHT - SPEED_WARNING_GAP)
        .clamp(0.0, SCREEN_HEIGHT - SPEED_WARNING_LINE_HEIGHT)
        .round();
    render(
        font,
        x,
        y,
        2,
        SPEED_WARNING_TEXT.as_ptr().cast(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        0.0,
        0.0,
    );
    style(SPEED_WARNING_FONT.as_ptr(), old_scale, old_blend, old_color);
}

/// Draws the blinking red `ОБСТРЕЛ ПРЕРВАН` warning centered above the shelling status box.
///
/// # Safety
/// Call on the game thread at the post-`ps_main` campaign render seam, with the HGE resource
/// manager and native renderer live.
pub(super) unsafe fn draw_interrupted_warning(center_x: f32, box_top: f32) {
    let elapsed = {
        let Ok(mut clock) = INTERRUPTED_WARNING_CLOCK.try_lock() else {
            return;
        };
        let now = Instant::now();
        if let Some(last) = clock.last_tick {
            clock.elapsed += now.saturating_duration_since(last).as_secs_f32().min(0.5);
        }
        clock.last_tick = Some(now);
        clock.elapsed
    };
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
    render(
        font,
        x,
        y,
        2,
        INTERRUPTED_WARNING_TEXT.as_ptr().cast(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        0.0,
        0.0,
    );
    style(SPEED_WARNING_FONT.as_ptr(), old_scale, old_blend, old_color);
}

/// Resets the blinking `ОБСТРЕЛ ПРЕРВАН` warning clock when the warning is hidden.
pub(super) fn clear_interrupted_warning() {
    if let Ok(mut clock) = INTERRUPTED_WARNING_CLOCK.try_lock() {
        clock.elapsed = 0.0;
        clock.last_tick = None;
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

/// Draws a white border-only rectangle from four screen-space lines.
unsafe fn draw_border(left: f32, top: f32, width: f32, height: f32) {
    if !(width > 1.0 && height > 1.0) {
        return;
    }
    let right = left + width;
    let bottom = top + height;
    for (from, to) in [
        ([left, top], [right, top]),
        ([right, top], [right, bottom]),
        ([right, bottom], [left, bottom]),
        ([left, bottom], [left, top]),
    ] {
        screen_line(from, to, TARGET_CARD_BORDER_WIDTH, TARGET_CARD_COLOR);
    }
}

/// Renders one ASCII slice at a whole-pixel position using the already-styled VCR font and
/// optionally returns its rendered width for placing the dynamic `N` or skull icons after it.
unsafe fn render_ascii(font: *mut u8, x: f32, y: f32, bytes: &[u8], width_out: Option<&mut f32>) {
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
        0,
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

/// Draws the selected artillery target's terminal card beside its city on the strategic map.
///
/// The card is only shown on the two closest strategic-map zoom levels (`MAP_ZOOM_MODE` 1 and
/// 2). It grows in five discrete terminal-like steps from an empty border to its final size,
/// then types `EST.HIT:<decimal>` and `CIV.DMG: <sad faces>` one cell at a time. The animation
/// clock only advances while the card is visible; a later change to the estimate only changes
/// the numeric field: the border does not regrow, the static labels do not retype, and the
/// random face count stays fixed for the selection. The caller passes zero faces until at least
/// 1000 shells are selected. Because this is the immediate-mode map seam, all visible primitives
/// are resubmitted each frame, but only the estimate string is rebuilt from the live firing
/// solution.
///
/// # Safety
/// Call on the game thread at the Steam 1.163 campaign render seam (`on_map_frame`), with the
/// map renderer active and `city` finite world coordinates.
pub(super) unsafe fn draw_target_card(
    city: [f32; 2],
    selected_at: Instant,
    estimated_hits_tenths: u32,
    estimate_retyped_at: Option<Instant>,
    skulls: u8,
    speed_warning: bool,
    interrupted: bool,
) {
    let reset_warnings = || {
        if let Ok(mut warning) = SPEED_WARNING_CLOCK.try_lock() {
            warning.elapsed = 0.0;
            warning.last_tick = None;
        }
        clear_interrupted_warning();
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
    let now = Instant::now();
    let elapsed = {
        let Ok(mut clock) = TARGET_CARD_CLOCK.try_lock() else {
            return;
        };
        if clock.token != Some(selected_at) {
            clock.token = Some(selected_at);
            clock.elapsed = 0.0;
            clock.last_tick = None;
        }
        if let Some(last) = clock.last_tick {
            clock.elapsed += now.saturating_duration_since(last).as_secs_f32().min(0.5);
        }
        clock.last_tick = Some(now);
        clock.elapsed
    };
    if !elapsed.is_finite() || elapsed < 0.0 {
        return;
    }
    let mut left = screen[0] + TARGET_CARD_GAP;
    if left + TARGET_CARD_WIDTH > SCREEN_WIDTH - TARGET_CARD_MARGIN {
        left = screen[0] - TARGET_CARD_GAP - TARGET_CARD_WIDTH;
    }
    let max_left = SCREEN_WIDTH - TARGET_CARD_WIDTH - TARGET_CARD_MARGIN;
    let left = left.clamp(TARGET_CARD_MARGIN, max_left.max(TARGET_CARD_MARGIN));
    let max_top = SCREEN_HEIGHT - TARGET_CARD_HEIGHT - TARGET_CARD_MARGIN;
    let top = (screen[1] - TARGET_CARD_HEIGHT * 0.5)
        .clamp(TARGET_CARD_MARGIN, max_top.max(TARGET_CARD_MARGIN));
    let grow_step =
        ((elapsed / TARGET_CARD_GROW_STEP_SECONDS).floor() as u32).min(TARGET_CARD_GROW_STEPS);
    if grow_step == 0 {
        reset_warnings();
        return;
    }
    if grow_step < TARGET_CARD_GROW_STEPS {
        let step = grow_step as f32 / TARGET_CARD_GROW_STEPS as f32;
        let width = (TARGET_CARD_WIDTH * step).round();
        let height = (TARGET_CARD_HEIGHT * step).round();
        let left = left + (TARGET_CARD_WIDTH - width) * 0.5;
        let top = top + (TARGET_CARD_HEIGHT - height) * 0.5;
        draw_border(left, top, width, height);
        reset_warnings();
        return;
    }
    draw_border(left, top, TARGET_CARD_WIDTH, TARGET_CARD_HEIGHT);

    let grow_seconds = TARGET_CARD_GROW_STEPS as f32 * TARGET_CARD_GROW_STEP_SECONDS;
    let reveal = ((elapsed - grow_seconds) / TARGET_CARD_TYPE_INTERVAL).floor() as usize;
    if reveal == 0 {
        reset_warnings();
        return;
    }
    let manager = read::<usize>(MEDIA_RES);
    if manager == 0 {
        reset_warnings();
        return;
    }
    let get_font: GetFontFn = std::mem::transmute(GET_FONT);
    let font = get_font(manager as *mut u8, TARGET_CARD_FONT.as_ptr());
    if font.is_null() || !plausible(font as usize) {
        reset_warnings();
        return;
    }
    let base = font as usize;
    let (Some(old_scale), Some(old_color), Some(old_blend)) = (
        rd::<f32>(base + FONT_SCALE),
        rd::<u32>(base + FONT_COLOR),
        rd::<i32>(base + FONT_BLEND),
    ) else {
        reset_warnings();
        return;
    };
    let style: StyleFontFn = std::mem::transmute(STYLE_FONT);
    style(TARGET_CARD_FONT.as_ptr(), 1.0, 2, TARGET_CARD_COLOR);

    let mut digits_buffer = [0u8; 8];
    let digits = expected_hits_digits(estimated_hits_tenths, &mut digits_buffer);
    let text_x = left + TARGET_CARD_PADDING_X;
    let line1_y = top + TARGET_CARD_PADDING_Y;
    let line1_len = TARGET_CARD_HIT_PREFIX.len() + digits.len();
    if reveal > 0 {
        let shown = reveal.min(line1_len);
        if shown < TARGET_CARD_HIT_PREFIX.len() {
            render_ascii(
                font,
                text_x,
                line1_y,
                &TARGET_CARD_HIT_PREFIX[..shown],
                None,
            );
        } else {
            let mut prefix_width = 0.0f32;
            render_ascii(
                font,
                text_x,
                line1_y,
                TARGET_CARD_HIT_PREFIX,
                Some(&mut prefix_width),
            );
            let line1_complete = reveal >= line1_len;
            let digits_shown = if line1_complete {
                match estimate_retyped_at {
                    Some(retyped_at) => {
                        let elapsed = Instant::now()
                            .saturating_duration_since(retyped_at)
                            .as_secs_f32();
                        if elapsed.is_finite() && elapsed >= 0.0 {
                            ((elapsed / TARGET_CARD_TYPE_INTERVAL).floor() as usize)
                                .min(digits.len())
                        } else {
                            digits.len()
                        }
                    }
                    None => digits.len(),
                }
            } else {
                (shown - TARGET_CARD_HIT_PREFIX.len()).min(digits.len())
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
    }
    let reveal2 = reveal.saturating_sub(line1_len);
    if reveal2 > 0 {
        let line2_y = line1_y + TARGET_CARD_LINE_HEIGHT;
        if reveal2 < TARGET_CARD_CIV_PREFIX.len() {
            render_ascii(
                font,
                text_x,
                line2_y,
                &TARGET_CARD_CIV_PREFIX[..reveal2],
                None,
            );
        } else {
            let mut prefix_width = 0.0f32;
            render_ascii(
                font,
                text_x,
                line2_y,
                TARGET_CARD_CIV_PREFIX,
                Some(&mut prefix_width),
            );
            let skulls_shown =
                (reveal2 - TARGET_CARD_CIV_PREFIX.len()).min(usize::from(skulls).min(2));
            let mut centres = [[0.0f32; 2]; 2];
            for (index, centre) in centres[..skulls_shown].iter_mut().enumerate() {
                let cx = text_x + prefix_width + TARGET_CARD_SKULL_ADVANCE * (index as f32 + 0.5);
                let cy = line2_y + TARGET_CARD_LINE_HEIGHT * 0.5;
                *centre = [cx, cy];
            }
            draw_sad_faces(manager as *mut u8, &centres[..skulls_shown]);
        }
    }
    style(TARGET_CARD_FONT.as_ptr(), old_scale, old_blend, old_color);

    let skull_count = usize::from(skulls).min(2);
    let card_complete = reveal >= line1_len + TARGET_CARD_CIV_PREFIX.len() + skull_count;
    if !card_complete {
        reset_warnings();
        return;
    }
    let center_x = left + TARGET_CARD_WIDTH * 0.5;
    if interrupted {
        clear_speed_warning();
        draw_interrupted_warning(center_x, top);
    } else {
        clear_interrupted_warning();
    }
    if speed_warning {
        let now = Instant::now();
        let warning_elapsed = {
            let Ok(mut warning) = SPEED_WARNING_CLOCK.try_lock() else {
                return;
            };
            if let Some(last) = warning.last_tick {
                warning.elapsed += now.saturating_duration_since(last).as_secs_f32().min(0.5);
            }
            warning.last_tick = Some(now);
            warning.elapsed
        };
        draw_speed_warning(center_x, top, warning_elapsed);
    } else {
        clear_speed_warning();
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

/// Where a fleet is drawn on the map, in world coordinates.
///
/// Mirrors `Player_GetAimPoint`: zoomed out, the fleet is drawn as the escadra circle at its
/// logical position (`+0x150`). In high zoom the game draws the lead `(0, 0)` per-ship
/// `MapShipBody` steered by `MapShipBody_FollowRoute` (`0x1401186a0`), so that body is followed.
///
/// # Safety
/// Call with `fleet` a live escadra revalidated in this callback; every pointer is read once and
/// never retained.
pub(super) unsafe fn drawn_fleet_position(fleet: usize) -> Option<[f32; 2]> {
    if read::<i32>(MAP_ZOOM_MODE) == 1 {
        if let Some(body) = flagship_map_body(fleet) {
            if let Some(position) = rd::<[f32; 2]>(body + offset_of!(Body, position_x))
                .filter(|pos| pos.iter().all(|value| value.is_finite()))
            {
                return Some(position);
            }
        }
    }
    rd::<[f32; 2]>(fleet + FLEET_POSITION).filter(|pos| pos.iter().all(|value| value.is_finite()))
}

/// The screen point the native range circles and white fleet marker are centred on, shared by the
/// shelling ring and the targeting arrow origin.
///
/// Mirrors `displayLables` (`0x14010a980`): it projects the escadra's logical map anchor
/// (`fleet + 0x150`) with `Vec2_WorldToScreen` and the current zoom divisor, with no per-ship map
/// body or `Gfx_WorldToScreenShaken` parallax offset.
///
/// # Safety
/// Call only on the Steam 1.163 campaign render seam, with `fleet` a live escadra revalidated in
/// this callback.
pub(super) unsafe fn marker_screen_position(fleet: usize) -> Option<[f32; 2]> {
    let world = rd::<[f32; 2]>(fleet + FLEET_POSITION)
        .filter(|pos| pos.iter().all(|value| value.is_finite()))?;
    let point = project(world);
    point.iter().all(|value| value.is_finite()).then_some(point)
}

/// Whether a screen point lies inside the ring `draw_range_ring` draws around `centre`: the same
/// world radius, scaled by the same zoom multiplier the circle primitive applies.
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

/// Origin of the native `MISSILE_MARK` arrow: `Vec2_WorldToScreen(fleet+0x150, false, 1.0)`.
/// The native GUI-pass arrow always projects the fleet anchor with divisor `1.0` and does not
/// apply the high-zoom `1.3` divisor or the `ps_fisheye` warp; matching that projection is what
/// keeps our arrow's angle identical to vanilla at every map zoom level.
///
/// # Safety
/// Call on the Steam 1.163 campaign render seam with `fleet` a live escadra revalidated in this
/// callback.
pub(super) unsafe fn native_arrow_origin(fleet: usize) -> Option<[f32; 2]> {
    let point = rd::<[f32; 2]>(fleet + FLEET_POSITION)
        .filter(|pos| pos.iter().all(|value| value.is_finite()))?;
    native_arrow_projection(point)
}

/// Raw post-`ps_main` screen projection used by the targeting arrow (divisor `1.0`), also used
/// for a selected target city so the ship-to-city arrow shares the fleet origin's projection.
///
/// # Safety
/// Call on the Steam 1.163 campaign render seam; the projection takes only the mod-owned point.
pub(super) unsafe fn native_arrow_projection(point: [f32; 2]) -> Option<[f32; 2]> {
    if !point.iter().all(|value| value.is_finite()) {
        return None;
    }
    let mut point = point;
    let project: unsafe extern "win64" fn(*mut [f32; 2], bool, f32) =
        std::mem::transmute(WORLD_TO_SCREEN);
    project(&mut point, false, 1.0);
    point.iter().all(|value| value.is_finite()).then_some(point)
}

/// The cursor in the same screen space the arrow and the ring are drawn in.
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

/// Draws a fleet-to-cursor arrow with the same screen-space layout as native `MISSILE_MARK`.
/// `origin` is the native raw fleet projection from [`native_arrow_origin`], and the tip is the
/// raw cursor screen position; both are post-`ps_main` coordinates. The native line calls take
/// only mod-owned points.
///
/// # Safety
/// Call only at the post-`ps_main` map seam, with the live cursor owned by the game thread.
pub(super) unsafe fn draw_targeting_arrow(origin: [f32; 2]) {
    let Some(tip) = cursor_tip() else {
        return;
    };
    draw_arrow(origin, tip);
}

/// Draws the same 1 px ship arrow to an explicit tip, e.g. a selected target city.
///
/// # Safety
/// Call only at the post-`ps_main` map seam with finite screen-space points.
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
unsafe fn draw_shells(frame: &Frame) {
    let zoom_scale: f32 = read(MAP_ZOOM_SCALE);
    if !zoom_scale.is_finite() || zoom_scale <= 0.0 {
        return;
    }
    for shell in frame.shells.iter().take(frame.shell_count) {
        let direction = [shell.rotation.cos(), shell.rotation.sin()];
        let side = [-direction[1], direction[0]];
        let curvature = (std::f32::consts::PI * shell.progress).sin();
        let spread = shell.spread * 0.35 * curvature;
        let arc = curvature * 1.5;
        let centre = project([
            shell.world[0] + side[0] * spread,
            shell.world[1] + side[1] * spread - arc,
        ]);
        if !centre.iter().all(|value| value.is_finite()) {
            continue;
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

/// Draws the current per-round simulation at the parent's native map-render seam.
unsafe fn draw() {
    let (frame, rounds, effective_hits, origin, target) = {
        let Ok(state) = STATE.try_lock() else {
            return;
        };
        let Some(plan) = state.plan.as_ref() else {
            return;
        };
        if !plan.active_at(state.elapsed) {
            return;
        }
        (
            sample_frame(plan, state.elapsed),
            plan.rounds,
            plan.effective_hits.len(),
            plan.last_observation.1,
            plan.target,
        )
    };
    if !DRAW_LOGGED.swap(true, Relaxed) {
        log::info!(
            "CCU: shelling native-line frame: {} airborne, {} bursts, {rounds} simulated rounds, {effective_hits} effective hits, origin={origin:?}, target={target:?}",
            frame.shell_count,
            frame.impact_count,
        );
    }
    draw_shells(&frame);
    draw_impacts(&frame);
}

pub(crate) unsafe fn draw_with_clock(clock: f64, origin: Option<[f32; 2]>) {
    if sample(clock, origin) {
        draw();
    } else if let Ok(mut state) = STATE.try_lock() {
        state.elapsed = 0.0;
    }
}
