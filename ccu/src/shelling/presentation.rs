//! Spectator raid framing, tracers and native impact effects. See docs/strategic-shelling.md.
//! Presentation takes copied world coordinates, never a ship or a damage packet.

use std::cell::Cell;

use patchy_host::Condition;

use crate::patchy::{PatchSession, ReturnType, Trampoline};

use crate::{native::read, sound};

use super::visual;

// Gfx_DrawWorldLine and WorldToScreen use this contiguous target/fast/slow-shake block.
const CAMERA: usize = 0x1_4807_5ce8;
const ZOOM: usize = 0x1_403c_11c4;
const PROJECTION_ORIGIN: usize = 0x1_4801_fd10;
const FRAME_WIDTH: usize = 0x1_43a1_58fc;
const FRAME_HEIGHT: usize = 0x1_43a1_3e5c;
const GROUND_HEIGHT_AT: usize = 0x1_402e_e0c0;
const GROUND_POINT_COUNT: usize = 0x1_4800_ee1c;
const SPAWN_EXPLOSION_FX: usize = 0x1_401c_7270;
const MAX_ZOOM: f32 = 1.8;
const FRAME_SIDE_PADDING: f32 = 90.0;
const SKY_HEADROOM: f32 = 130.0;
const GROUND_SCREEN_FRACTION: f32 = 0.93;
const SHAKE_SCALE: f32 = 0.65;
const MISS_CLEARANCE: f32 = 95.0;
const TIGHT_MISS_SAMPLES_PER_FLANK: usize = 64;
const CLOSE_MISS_SAMPLES_PER_FLANK: usize = 24;
const WALK_MISS_SAMPLES_PER_FLANK: usize = 12;
// Fraction of a hull's width beyond the near band that walking shots may reach.
const WALK_MISS_REACH: f32 = 0.6;
// Share of the near band occupied by the tight bracket next to the hull edge.
const TIGHT_MISS_SHARE: f32 = 0.38;
// Higher values crowd tight-bracket spots against the hull instead of spreading them.
const TIGHT_MISS_CONCENTRATION: f32 = 1.6;
// Keep burst centres a visible gap beyond the flank so near misses do not read as hull hits.
const FLANK_MISS_MARGIN: f32 = 0.08;
const MAX_MISS_DROP: f32 = 650.0;
const TRACER_ENTRY_MARGIN_PX: f32 = 56.0;
const TRACER_LENGTH_WORLD: f32 = 82.0;

thread_local! {
    // Scope audio suppression to our synchronous FX invocation, not all explosions in a raid.
    static QUIET_IMPACT: Cell<bool> = const { Cell::new(false) };
}

pub(super) type Point = [f32; 2];

pub(super) fn approach_offset(direction: f32) -> Point {
    [direction * 260.0, -320.0]
}

#[derive(Clone, Copy)]
pub(super) struct Hull {
    pub center: Point,
    pub radius: f32,
    pub width: f32,
}

impl Hull {
    fn near_miss_reach(self) -> f32 {
        self.radius + self.width / 3.0
    }

    /// Visible flank offset in side view. The stored width is the full hull
    /// bounding-box width; the bounding circle is often larger than that edge.
    fn flank_half_width(self) -> f32 {
        if self.width > 0.0 {
            self.width * 0.5
        } else {
            self.radius
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    ground_x: Point,
    ground_y: Point,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MissBand {
    Tight,
    Close,
    Walk,
}

impl MissBand {
    fn next(self) -> Self {
        match self {
            Self::Tight => Self::Close,
            Self::Close => Self::Walk,
            Self::Walk => Self::Tight,
        }
    }
}

/// CEP-shaped landing decks around the defenders. Each band cycles through its
/// points before reusing one, so salvos do not visibly repeat a spot.
#[derive(Default)]
pub(super) struct GroundMisses {
    tight: Vec<Point>,
    tight_remaining: usize,
    close: Vec<Point>,
    close_remaining: usize,
    walk: Vec<Point>,
    walk_remaining: usize,
}

impl GroundMisses {
    /// Draw a landing from the tight, close or walking band. A forced wide round
    /// always uses the walking band. Fall back to the next band when one is empty.
    pub(super) fn take(
        &mut self,
        prefer_near: bool,
        band_roll: u32,
        spot_roll: u32,
    ) -> Option<(Point, bool)> {
        let band = if !prefer_near {
            MissBand::Walk
        } else {
            match band_roll % 20 {
                0..=11 => MissBand::Tight,
                12..=17 => MissBand::Close,
                _ => MissBand::Walk,
            }
        };
        for candidate in [band, band.next(), band.next().next()] {
            let near = candidate != MissBand::Walk;
            if let Some(point) = self.pop(candidate, spot_roll) {
                return Some((point, near));
            }
        }
        None
    }

    fn pop(&mut self, band: MissBand, roll: u32) -> Option<Point> {
        let (spots, remaining) = match band {
            MissBand::Tight => (&mut self.tight, &mut self.tight_remaining),
            MissBand::Close => (&mut self.close, &mut self.close_remaining),
            MissBand::Walk => (&mut self.walk, &mut self.walk_remaining),
        };
        if spots.is_empty() {
            return None;
        }
        if *remaining == 0 || *remaining > spots.len() {
            *remaining = spots.len();
        }
        let index = roll as usize % *remaining;
        *remaining -= 1;
        spots.swap(index, *remaining);
        Some(spots[*remaining])
    }

    fn refill(&mut self) {
        self.tight_remaining = self.tight.len();
        self.close_remaining = self.close.len();
        self.walk_remaining = self.walk.len();
    }
}

impl Frame {
    /// Snapshot the opening defender group and frame the terrain the replay can hit.
    ///
    /// # Safety
    /// Called from the game thread after the native tactical landscape is loaded.
    pub(super) unsafe fn capture(hulls: &[Hull]) -> Option<(Self, GroundMisses)> {
        if hulls.is_empty() {
            return None;
        }
        let mut ground_x = [f32::INFINITY, f32::NEG_INFINITY];
        let mut ground_y = [f32::INFINITY, f32::NEG_INFINITY];
        for &hull in hulls {
            let [x, y] = hull.center;
            let reach = (hull.near_miss_reach() + hull.width * WALK_MISS_REACH)
                .max(hull.radius + MISS_CLEARANCE);
            ground_x[0] = ground_x[0].min(x - reach);
            ground_x[1] = ground_x[1].max(x + reach);
            ground_y[0] = ground_y[0].min(y - hull.radius);
            ground_y[1] = ground_y[1].max(y + hull.radius);
        }
        let vertical_limits = [ground_y[0], ground_y[1] + MAX_MISS_DROP];
        let mut misses = GroundMisses::default();

        // Shape each hull's landing spots like a CEP plot: a dense tight bracket
        // against the hull, a uniform close ring, then sparse walking shots.
        for &hull in hulls {
            if hull.width <= 0.0 {
                continue;
            }
            let near_reach = hull.width / 3.0;
            let tight_reach = near_reach * TIGHT_MISS_SHARE;
            let flank = hull.flank_half_width() + hull.width * FLANK_MISS_MARGIN;
            for side in [-1.0, 1.0] {
                for index in 0..TIGHT_MISS_SAMPLES_PER_FLANK {
                    let fraction = (index as f32 + 0.5) / TIGHT_MISS_SAMPLES_PER_FLANK as f32;
                    // Sweep the tight bracket outward from the flank gap instead of pinning it to the hull.
                    let offset = flank + tight_reach * fraction.powf(TIGHT_MISS_CONCENTRATION);
                    push_ground_spot(
                        &mut misses.tight,
                        hull,
                        side,
                        offset,
                        vertical_limits,
                        hulls,
                    );
                }
                for index in 0..CLOSE_MISS_SAMPLES_PER_FLANK {
                    let fraction = (index as f32 + 0.5) / CLOSE_MISS_SAMPLES_PER_FLANK as f32;
                    let offset = flank + tight_reach + (near_reach - tight_reach) * fraction;
                    push_ground_spot(
                        &mut misses.close,
                        hull,
                        side,
                        offset,
                        vertical_limits,
                        hulls,
                    );
                }
                for index in 0..WALK_MISS_SAMPLES_PER_FLANK {
                    let fraction = (index as f32 + 0.5) / WALK_MISS_SAMPLES_PER_FLANK as f32;
                    let offset = hull.radius + near_reach + hull.width * WALK_MISS_REACH * fraction;
                    push_ground_spot(&mut misses.walk, hull, side, offset, vertical_limits, hulls);
                }
            }
        }
        for &[_, y] in misses.tight.iter().chain(&misses.close).chain(&misses.walk) {
            ground_y[1] = ground_y[1].max(y);
        }
        misses.refill();
        log::info!(
            "CCU: shelling replay terrain: {} tight, {} close and {} walking landing spots around {} hulls",
            misses.tight.len(),
            misses.close.len(),
            misses.walk.len(),
            hulls.len()
        );
        Some((Self { ground_x, ground_y }, misses))
    }

    /// Apply the same camera to the entire battle draw, then put stock state back.
    ///
    /// # Safety
    /// Runs on the native battle renderer, which owns the projection globals for this synchronous
    /// draw (stock inset rendering also temporarily swaps them). The callback may not retain them.
    pub(super) unsafe fn render(self, draw: impl FnOnce()) {
        let width = read::<i32>(FRAME_WIDTH) as f32;
        let height = read::<i32>(FRAME_HEIGHT) as f32;
        let [origin_x, origin_y]: Point = read(PROJECTION_ORIGIN);
        let [left, right] = self.ground_x;
        let [top, ground] = self.ground_y;
        let ground_pixels = height * GROUND_SCREEN_FRACTION;
        let zoom = (width / (right - left + FRAME_SIDE_PADDING * 2.0))
            .min(ground_pixels / (ground - top + SKY_HEADROOM))
            .min(MAX_ZOOM);
        if zoom <= 0.0 || ![zoom, origin_x, origin_y].iter().all(|n| n.is_finite()) {
            draw();
            return;
        }
        let position = [
            (left + right) * 0.5 + (origin_x - width * 0.5) / zoom,
            ground + (origin_y - ground_pixels) / zoom,
        ];
        let camera = CAMERA as *mut [f32; 6];
        let zoom_field = ZOOM as *mut f32;
        // SAFETY: these fixed 1.163 scalar globals belong to the native camera; no pointers are
        // retained and no references to native state are created. Preserve scaled native shake.
        let previous_camera = camera.read_unaligned();
        let previous_zoom = zoom_field.read_unaligned();
        camera.write_unaligned([
            position[0],
            position[1],
            previous_camera[2] * SHAKE_SCALE,
            previous_camera[3] * SHAKE_SCALE,
            previous_camera[4] * SHAKE_SCALE,
            previous_camera[5] * SHAKE_SCALE,
        ]);
        zoom_field.write_unaligned(zoom);
        draw();
        zoom_field.write_unaligned(previous_zoom);
        camera.write_unaligned(previous_camera);
    }
}

/// Accept a distinct terrain point on one flank at `offset` from the hull centre.
unsafe fn push_ground_spot(
    spots: &mut Vec<Point>,
    hull: Hull,
    side: f32,
    offset: f32,
    vertical_limits: Point,
    hulls: &[Hull],
) {
    let x = hull.center[0] + side * offset;
    if let Some(point) = clear_ground_point(x, vertical_limits, hulls) {
        if !spots.contains(&point) {
            spots.push(point);
        }
    }
}

/// Sample the live tactical landscape on the game thread and reject points inside any hull.
unsafe fn clear_ground_point(x: f32, vertical_limits: Point, hulls: &[Hull]) -> Option<Point> {
    let point = ground_point(x)?;
    let clear = |hull: &Hull| {
        let sideways = (point[0] - hull.center[0]).abs();
        let drop = (point[1] - hull.center[1]).abs();
        if hull.width > 0.0 {
            // Ground bursts may sit under the hull as long as they clear its
            // vertical extent; only the visible horizontal span blocks them.
            sideways >= hull.flank_half_width() || drop >= hull.radius
        } else {
            sideways.hypot(drop) > hull.radius
        }
    };
    ((vertical_limits[0]..=vertical_limits[1]).contains(&point[1]) && hulls.iter().all(clear))
        .then_some(point)
}

unsafe fn ground_point(x: f32) -> Option<Point> {
    if !x.is_finite() || read::<i32>(GROUND_POINT_COUNT) <= 0 {
        return None;
    }
    let ground_at: unsafe extern "C" fn(*mut Point, *const Point, *mut i32) -> *mut Point =
        std::mem::transmute(GROUND_HEIGHT_AT);
    let mut ground = [0.0, f32::NAN];
    // SAFETY: the tactical landscape is loaded; the helper only writes to the caller-owned output.
    ground_at(&mut ground, &[x, 0.0], std::ptr::null_mut());
    // A small lift keeps the center of the flash just above the terrain.
    ground[1].is_finite().then_some([x, ground[1] - 2.0])
}

/// Emit stock flash, smoke and flying debris without dispatching Body_Explode or its damage pass.
///
/// # Safety
/// Game-thread raid tick with the native world and effects manager initialized. `point` is a
/// finite world coordinate. The stock effect routine owns all objects it creates.
pub(super) unsafe fn impact(point: Point, ground: bool, intensity: f32, cue: u32) {
    // ABI from World_ThermalPass at 0x140128aee. The +0x10 request field controls
    // visual size; the last float is the light's z. Kind 0 is an ordinary burst.
    let spawn: unsafe extern "C" fn(*const Point, f32, i32, f32, f32, f32, u8, i32, f32) =
        std::mem::transmute(SPAWN_EXPLOSION_FX);
    let variation = (cue & 0xff) as f32 / 255.0;
    let size = if ground {
        18.0 + 9.0 * variation + 10.0 * intensity
    } else {
        22.0 + 8.0 * variation
    };
    let _ = QUIET_IMPACT.try_with(|quiet| {
        let previous = quiet.replace(true);
        spawn(&point, 0.0, 0, size, 0.0, 0.0, 0, 41, 1.0);
        // Add an offset secondary plume on heavy ground hits to break up identical silhouettes.
        if ground && intensity > 0.7 && (cue & 1) == 0 {
            let side = if (cue & 2) == 0 { -1.0 } else { 1.0 };
            let offset = [point[0] + side * (10.0 + 8.0 * variation), point[1]];
            spawn(&offset, 0.0, 0, size * 0.65, 0.0, 0.0, 0, 41, 1.0);
        }
        quiet.set(previous);
    });
    sound::shelling_impact(ground, intensity, cue);
}

extern "C" fn use_quiet_impact() -> u8 {
    u8::from(QUIET_IMPACT.try_with(Cell::get).unwrap_or(false))
}

pub(super) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    // FX_SpawnExplosionDebris's sound-only tail. The stock quiet branch already targets
    // 0x1401c9703, which starts cleanup. Preserve the stock registers on both paths.
    let mut audio = Trampoline::new();
    let cleanup = audio.new_label();
    audio.preserved_call(
        use_quiet_impact as *const (),
        &[],
        &[0x84, 0xc0], // test al, al
        ReturnType::None,
    );
    audio.jump_if(Condition::NotEqual, cleanup);
    audio.bytes(&[0x44, 0x0f, 0x2f, 0xc8]); // comiss xmm9, xmm0
    audio.jump_if(Condition::Above, cleanup);
    audio.absolute_jump(0x1_401c_9389);
    audio.bind(cleanup).map_err(|error| error.to_string())?;
    audio.absolute_jump(0x1_401c_9703);
    session
        .detour_trampoline(0x1_401c_937f, 10, audio)
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) struct SkyEntry {
    above_top: f32,
}

impl SkyEntry {
    /// Invert the tactical world-line projection so the shot starts beyond the actual viewport,
    /// including on wider shots that zoom out to fit the whole garrison.
    ///
    /// # Safety
    /// Called on the battle render seam with its native projection installed.
    pub(super) unsafe fn capture() -> Option<Self> {
        let [_, y, _, fast_y, _, slow_y]: [f32; 6] = read(CAMERA);
        let [_, origin_y]: Point = read(PROJECTION_ORIGIN);
        let zoom: f32 = read(ZOOM);
        if !zoom.is_finite() || zoom <= 0.0 {
            return None;
        }
        let top = y + fast_y + slow_y - origin_y / zoom;
        let above_top = top - TRACER_ENTRY_MARGIN_PX / zoom;
        above_top.is_finite().then_some(Self { above_top })
    }

    /// Draw a descending shell along the barrage's original straight-line approach.
    ///
    /// # Safety
    /// The battle renderer still owns the projection captured by [`Self::capture`].
    pub(super) unsafe fn tracer(&self, target: Point, direction: f32, fraction: f32) {
        let f = fraction.clamp(0.0, 1.0);
        // Gentle ease-in so shells visibly accelerate into terminal impact.
        let left = 1.0 - f * (0.75 + 0.25 * f);
        let [dx, dy] = approach_offset(direction);
        let rise = (target[1] - self.above_top).max(-dy);
        let drift = dx * (rise / -dy);
        let head = [target[0] + drift * left, target[1] - rise * left];
        let length = drift.hypot(rise).max(1.0);
        let tail_scale = TRACER_LENGTH_WORLD / length;
        let tail = [head[0] + drift * tail_scale, head[1] - rise * tail_scale];
        let wake_scale = (TRACER_LENGTH_WORLD * 2.4) / length;
        let wake = [head[0] + drift * wake_scale, head[1] - rise * wake_scale];

        // Faint smoky wake trailing behind the hot shell.
        visual::world_line(wake, tail, 9.0, 0x22_88_78_68);
        visual::world_line(wake, tail, 4.0, 0x38_d0_98_60);

        // Vanilla 180 mm HE shells (FireShell case 0x19) use lightPower 10000 with the stock
        // warm colour (1.0, 0.9843, 0.8235) and a fast light fade. Layer the same palette as
        // wide translucent quads over a bright core; no native projectile is spawned.
        visual::world_line(tail, head, 18.0, 0x20_ff_c9_69);
        visual::world_line(tail, head, 10.0, 0x55_ff_d9_88);
        visual::world_line(tail, head, 5.0, 0xd8_ff_f4_cd);
        visual::world_line(tail, head, 2.5, 0xffff_ffff);
    }
}
