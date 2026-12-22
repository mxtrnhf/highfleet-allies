//! Spectator raid framing, tracers and native impact effects. See docs/strategic-shelling.md.
//! Presentation takes copied world coordinates, never a ship or a damage packet.

use std::{
    cell::Cell,
    mem::size_of,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

use patchy_host::Condition;

use crate::patchy::{PatchSession, ReturnType, Trampoline};

use crate::{
    memory::{rd, readable_span},
    native::read,
    sound,
};

use super::{visual, Depth};

// Gfx_DrawWorldLine and WorldToScreen use this contiguous target/fast/slow-shake block.
const CAMERA: usize = 0x1_4807_5ce8;
const ZOOM: usize = 0x1_403c_11c4;
const PROJECTION_ORIGIN: usize = 0x1_4801_fd10;
const FRAME_WIDTH: usize = 0x1_43a1_58fc;
const FRAME_HEIGHT: usize = 0x1_43a1_3e5c;
const GROUND_HEIGHT_AT: usize = 0x1_402e_e0c0;
const GROUND_POINT_COUNT: usize = 0x1_4800_ee1c;
const SPAWN_EXPLOSION_FX: usize = 0x1_401c_7270;
// Cap zoom-in for small test barrages so the whole staged ship and its CEP
// remain visible instead of filling the frame with one hull. The raised cap also
// shortens the world distance a shell crosses, which keeps real barrages quick.
const MAX_ZOOM: f32 = 1.15;
const FRAME_SIDE_PADDING: f32 = 140.0;
// Leave most of the frame to sky. The vertical fit includes this much terrain
// above the framed ground, pushing the landscape and ships far down the screen.
// Smaller values zoom in and shorten the shells' visible descent; the camera
// still keeps the ships on the lower 5% and the rest sky.
const SKY_HEADROOM: f32 = 800.0;
const GROUND_SCREEN_FRACTION: f32 = 0.95;
const SHAKE_SCALE: f32 = 0.65;
// Fraction of a hull's width beyond the near band that walking shots may reach.
const WALK_MISS_REACH: f32 = 0.6;
// Clear gap between the hull silhouette and the nearest cosmetic burst, in hull
// widths. A burst is roughly a fifth of a hull wide, so anything under half a
// hull reads as an impact on the ship rather than a miss.
const SILHOUETTE_MISS_GAP: f32 = 0.75;
// Depth of the near band beyond the dead zone, in hull widths.
const NEAR_MISS_REACH_SHARE: f32 = 0.75;
// Each salvo lands as a short cluster instead of a single repeated point.
const NEAR_CLUSTERS_PER_SIDE: usize = 7;
const WALK_CLUSTERS_PER_SIDE: usize = 4;
const NEAR_ROUNDS_PER_CLUSTER: usize = 3;
const WALK_ROUNDS_PER_CLUSTER: usize = 2;
// Range offset of one round inside a cluster, as a fraction of the hull width.
const CLUSTER_JITTER_SHARE: f32 = 0.035;
// Non-monotonic bracket depths so consecutive salvos walk short, long and back.
const NEAR_BRACKET: [f32; 8] = [0.10, 0.62, 0.28, 0.88, 0.44, 0.74, 0.18, 0.54];
const WALK_BRACKET: [f32; 6] = [0.35, 0.75, 0.15, 0.95, 0.55, 0.25];
const MAX_MISS_DROP: f32 = 650.0;
const TRACER_ENTRY_MARGIN_PX: f32 = 56.0;
// Tactical 180 mm rounds read as a long red-orange capsule: a deep red halo,
// an orange-red body and a small white-hot core.
/// Screen length of the glowing capsule. The tactical camera zoom is usually
/// below 1, so a fixed world length collapsed into a rectangle; this is divided
/// by the live zoom at draw time.
const TRACER_LENGTH_PX: f32 = 46.0;
/// Tapered capsule slices per colour layer. The outer slices are narrow enough
/// to read as rounded ends instead of a cut rectangle.
const TRACER_CAPSULE_SLICES: [(f32, f32, f32); 9] = [
    (0.00, 0.02, 0.10),
    (0.02, 0.05, 0.25),
    (0.05, 0.09, 0.50),
    (0.09, 0.14, 0.75),
    (0.14, 0.86, 1.00),
    (0.86, 0.91, 0.75),
    (0.91, 0.95, 0.50),
    (0.95, 0.98, 0.25),
    (0.98, 1.00, 0.10),
];
const TRACER_HALO_COLOR: u32 = 0x28_ff_3a_1e;
const TRACER_BODY_COLOR: u32 = 0x68_ff_6a_2e;
const TRACER_HOT_COLOR: u32 = 0xa8_ff_b4_5a;
const TRACER_CORE_COLOR: u32 = 0xe0_ff_f0_c8;
/// Cap on independently spawned, non-interactive backdrop shells (randomized spawn/timing, not
/// looping lanes). Their cheaper two-layer shaft keeps the backdrop atmospheric rather than busy.
pub(super) const MAX_BACKGROUND_SHELLS: usize = 36;
const BACKGROUND_CAPSULE_SLICES: [(f32, f32, f32); 5] = [
    (0.00, 0.05, 0.25),
    (0.05, 0.15, 0.65),
    (0.15, 0.85, 1.00),
    (0.85, 0.95, 0.65),
    (0.95, 1.00, 0.25),
];

// Global effect list filled by FX_LoadParticle, FX_CreateRegisteredWithFrameSets
// and FX_CreateFromMediaFile. `DAT_1439e5fd8` holds the sentinel-node pointer and
// `DAT_1439e5fe0` the element count. Each node stores previous/next links and the
// FX object at +0x10.
const FX_LIST_HEAD: usize = 0x1_439e_5fd8;
const FX_LIST_COUNT: usize = 0x1_439e_5fe0;
const FX_LIST_FIRST: usize = 0x08;
const FX_NODE_NEXT: usize = 0x08;
const FX_NODE_OBJECT: usize = 0x10;
const FX_OBJECT_BYTES: usize = 0x270;
// Link target written by SetLink for the owning Body, plus particle colour channels.
const FX_OWNER_BODY: usize = 0x58;
const FX_COLOR_R: usize = 0x1dc;
const FX_COLOR_G: usize = 0x1e0;
const FX_COLOR_B: usize = 0x1e4;
const FX_COLOR_A: usize = 0x1e8;
const FX_DELTA_R: usize = 0x1ec;
const FX_DELTA_G: usize = 0x1f0;
const FX_DELTA_B: usize = 0x1f4;
const FX_DELTA_A: usize = 0x1f8;
const BODY_STAGE: usize = 0x8d8;
const EXPLOSION_STAGE: i32 = 0x29;
const MAX_SHELLING_FX_OBJECTS: usize = 32;
// Shelling-only particle opacity/brightness. Ordinary explosions keep full stock values.
const SHELLING_FX_OPACITY_MIN: f32 = 0.7;
const SHELLING_FX_OPACITY_MAX: f32 = 1.0;
/// Paused while the depth read is tuned. Re-enabling this scales the base/target
/// RGBA of the FX objects created by the synchronous shelling spawn
/// (`FX+0x1dc..+0x1f8`) by `shelling_fx_opacity(cue) * depth.fx_opacity()`.
/// The walker identifies those objects from the global FX-list count delta and
/// only touches effects created by this one impact.
const SHELLING_FX_OPACITY_ENABLED: bool = false;
/// Draw foreground bursts above the generated ground bodies (ground is 0x2a).
const FOREGROUND_STAGE: i32 = 0x30;
// Ground bursts pick one of these at equal odds.
const GROUND_SIZE_SCALES: [f32; 3] = [0.5, 1.0, 2.0];

static FX_OPACITY_ROLL: AtomicU32 = AtomicU32::new(0);
static GROUND_SIZE_ROLL: AtomicU32 = AtomicU32::new(0);
static FX_OPACITY_LOGGED: AtomicBool = AtomicBool::new(false);
static FOREGROUND_STAGE_LOGGED: AtomicBool = AtomicBool::new(false);
/// Last zoom applied by the shelling camera. Depth offsets need the same value
/// when a flight is scheduled outside the render callback.
static FRAME_ZOOM_BITS: AtomicU32 = AtomicU32::new(0);
/// World y just above the top edge of the framed viewport, as captured on the render seam.
/// Real shells spawn there so they enter the frame from above.
static SKY_ENTRY_Y_BITS: AtomicU32 = AtomicU32::new(0);
/// World-space viewport edges [left, right, top, bottom] of the last framed battle draw. Background
/// pass-down shells span this actual viewport, not just the hull-fitted ground box, so random
/// backdrop fire covers the full screen width.
static VIEW_BOUNDS_BITS: [AtomicU32; 4] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
static VIEW_BOUNDS_VALID: AtomicBool = AtomicBool::new(false);

/// Drop the captured viewport so a new raid does not spawn backdrop shells from a stale view.
pub(super) fn clear_view_bounds() {
    VIEW_BOUNDS_VALID.store(false, Ordering::Relaxed);
}

/// The last framed viewport in world coordinates as `[left, right, top, bottom]`.
pub(super) fn view_bounds_world() -> Option<[f32; 4]> {
    if !VIEW_BOUNDS_VALID.load(Ordering::Relaxed) {
        return None;
    }
    let values = [
        f32::from_bits(VIEW_BOUNDS_BITS[0].load(Ordering::Relaxed)),
        f32::from_bits(VIEW_BOUNDS_BITS[1].load(Ordering::Relaxed)),
        f32::from_bits(VIEW_BOUNDS_BITS[2].load(Ordering::Relaxed)),
        f32::from_bits(VIEW_BOUNDS_BITS[3].load(Ordering::Relaxed)),
    ];
    values
        .iter()
        .all(|value| value.is_finite())
        .then_some(values)
}

/// World y just above the top edge of the framed viewport, or `None` before the first draw.
///
/// The value is only meaningful while the raid's own camera frames the scene; it is refreshed
/// on every battle draw.
pub(super) fn sky_entry_y() -> Option<f32> {
    let bits = SKY_ENTRY_Y_BITS.load(Ordering::Relaxed);
    let value = f32::from_bits(bits);
    (bits != 0 && value.is_finite()).then_some(value)
}

/// Per-impact particle opacity/brightness scale. Squaring the unit roll biases the
/// result toward the low end, leaving the near-1.0 flashes rare and distinct.
fn shelling_fx_opacity(cue: u32) -> f32 {
    let mut value = cue
        ^ FX_OPACITY_ROLL
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b1);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    let unit = (value & 0xffff) as f32 / 65535.0;
    let biased = unit * unit;
    SHELLING_FX_OPACITY_MIN + biased * (SHELLING_FX_OPACITY_MAX - SHELLING_FX_OPACITY_MIN)
}

/// Equal-odds ground-burst size multiplier: 0.5x, 1x or 2x.
fn ground_size_scale(cue: u32) -> f32 {
    let mut value = cue
        ^ GROUND_SIZE_ROLL
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x85eb_ca6b);
    value ^= value >> 13;
    value = value.wrapping_mul(0xc2b2_ae35);
    value ^= value >> 16;
    GROUND_SIZE_SCALES[(value % GROUND_SIZE_SCALES.len() as u32) as usize]
}

thread_local! {
    // Scope audio suppression to our synchronous FX invocation, not all explosions in a raid.
    static QUIET_IMPACT: Cell<bool> = const { Cell::new(false) };
}

pub(super) type Point = [f32; 2];

pub(super) fn approach_offset(direction: f32) -> Point {
    [direction * 260.0, -320.0]
}

impl Depth {
    /// Fraction of the viewport height added to the impact point. Negative is
    /// higher in the frame (farther), positive is lower (closer).
    fn screen_offset(self) -> f32 {
        match self {
            Self::Far => -0.18,
            Self::Mid => -0.06,
            Self::Near => 0.03,
            Self::Foreground => 0.04,
        }
    }

    fn fx_size(self) -> f32 {
        match self {
            Self::Far => 0.50,
            Self::Mid => 0.85,
            Self::Near => 1.50,
            Self::Foreground => 2.20,
        }
    }

    fn fx_opacity(self) -> f32 {
        match self {
            Self::Far => 0.55,
            Self::Mid => 0.80,
            Self::Near => 1.0,
            Self::Foreground => 1.0,
        }
    }

    fn tracer_width(self) -> f32 {
        match self {
            Self::Far => 0.60,
            Self::Mid => 0.90,
            Self::Near => 1.20,
            Self::Foreground => 1.40,
        }
    }

    fn tracer_alpha(self) -> f32 {
        match self {
            Self::Far => 0.45,
            Self::Mid => 0.80,
            Self::Near => 1.0,
            Self::Foreground => 1.0,
        }
    }

    fn tracer_length(self) -> f32 {
        match self {
            Self::Far => 0.60,
            Self::Mid => 0.80,
            Self::Near => 1.00,
            Self::Foreground => 1.15,
        }
    }
}

/// Scale a packed alpha/RGB world-line colour's alpha channel.
fn shade_alpha(color: u32, scale: f32) -> u32 {
    let alpha = ((color >> 24) as f32 * scale).clamp(0.0, 255.0) as u32;
    (alpha << 24) | (color & 0x00ff_ffff)
}

#[derive(Clone, Copy)]
pub(super) struct Hull {
    pub center: Point,
    pub radius: f32,
    /// Full bounding-box width (x) and height (y) in world units, as `CalculateStats` stores them.
    pub width: f32,
    pub height: f32,
}

impl Hull {
    /// Visible flank offset in side view. The stored width is the full hull
    /// bounding-box width; the bounding circle is often larger than that edge.
    fn flank_half_width(self) -> f32 {
        if self.width > 0.0 {
            self.width * 0.5
        } else {
            self.radius
        }
    }

    /// The ship's footprint in metres for the hit model: its full bounding-box width and height.
    ///
    /// The game never shows a length in metres. One world unit is treated as one metre, the scale
    /// that makes world gravity (9.82 u/s²) and the ships' airspeeds physical.
    pub(super) fn footprint_m(self) -> super::estimate::Footprint {
        let scale = super::estimate::METRES_PER_WORLD_UNIT;
        super::estimate::Footprint {
            width_m: self.width * scale,
            height_m: self.height * scale,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    ground_x: Point,
    ground_y: Point,
}

/// One independently spawned, non-interactive backdrop shell passing down the viewport. It has no
/// collision, terrain target, impact FX or audio; it simply streaks from above the viewport to
/// below it at its own random speed and fake perspective scale.
#[derive(Clone, Copy)]
pub(super) struct BackgroundShell {
    pub(super) from: Point,
    pub(super) to: Point,
    pub(super) fired_at: f64,
    pub(super) lands_at: f64,
    pub(super) perspective: f32,
}

/// One salvo-sized group of landings at the same range bracket.
#[derive(Default)]
struct MissCluster {
    points: Vec<Point>,
    next: usize,
}

impl MissCluster {
    /// Next unused landing in this salvo. Returns `None` once the group is spent.
    fn take(&mut self) -> Option<Point> {
        let point = *self.points.get(self.next)?;
        self.next += 1;
        Some(point)
    }

    fn exhausted(&self) -> bool {
        self.next >= self.points.len()
    }

    /// Re-arm for a later pass at a different intra-cluster offset.
    fn rearm(&mut self, offset: usize) {
        self.next = if self.points.is_empty() {
            0
        } else {
            offset % self.points.len()
        };
    }
}

/// CEP-shaped landing decks around the defenders. Salvos are grouped into short
/// clusters at drifting range brackets; consecutive rounds land near each other
/// instead of cycling a uniform ring around the hull.
#[derive(Default)]
pub(super) struct GroundMisses {
    near: Vec<MissCluster>,
    near_next: usize,
    walk: Vec<MissCluster>,
    walk_next: usize,
}

impl GroundMisses {
    /// Draw a landing from the near or walking deck. A forced wide round always
    /// uses the walking deck. Falls back to the other deck when one is empty.
    pub(super) fn take(&mut self, prefer_near: bool, _roll: u32) -> Option<(Point, bool)> {
        if prefer_near {
            if let Some(point) = take_cluster(&mut self.near, &mut self.near_next) {
                return Some((point, true));
            }
            take_cluster(&mut self.walk, &mut self.walk_next).map(|point| (point, false))
        } else {
            if let Some(point) = take_cluster(&mut self.walk, &mut self.walk_next) {
                return Some((point, false));
            }
            take_cluster(&mut self.near, &mut self.near_next).map(|point| (point, true))
        }
    }
}

fn take_cluster(clusters: &mut [MissCluster], next: &mut usize) -> Option<Point> {
    let count = clusters.len();
    if count == 0 {
        return None;
    }
    for _ in 0..count {
        let index = *next % count;
        let cluster = &mut clusters[index];
        if let Some(point) = cluster.take() {
            if cluster.exhausted() {
                let offset = *next + count;
                cluster.rearm(offset);
                *next = (*next + 1) % count;
            }
            return Some(point);
        }
        *next = (*next + 1) % count;
    }
    None
}

impl Frame {
    /// Snapshot the opening defender group and frame the terrain the replay can hit.
    ///
    /// # Safety
    /// Called from the game thread after the native tactical landscape is loaded.
    pub(super) unsafe fn capture(
        hulls: &[Hull],
        ground_rounds: u32,
        side_margin: f32,
    ) -> Option<(Self, GroundMisses)> {
        if hulls.is_empty() {
            return None;
        }
        let mut ground_x = [f32::INFINITY, f32::NEG_INFINITY];
        let mut ground_y = [f32::INFINITY, f32::NEG_INFINITY];
        for &hull in hulls {
            let [x, y] = hull.center;
            // Frame the hull generously; the generated clusters below widen this further.
            ground_x[0] = ground_x[0].min(x - hull.width);
            ground_x[1] = ground_x[1].max(x + hull.width);
            ground_y[0] = ground_y[0].min(y - hull.radius);
            ground_y[1] = ground_y[1].max(y + hull.radius);
        }
        if side_margin.is_finite() && side_margin > 0.0 {
            ground_x[0] -= side_margin;
            ground_x[1] += side_margin;
        }
        let vertical_limits = [ground_y[0], ground_y[1] + MAX_MISS_DROP];
        let mut misses = GroundMisses::default();
        let mut seen = Vec::new();
        let hull_count = hulls.iter().filter(|hull| hull.width > 0.0).count().max(1);
        // Size the decks from the actual cosmetic budget so a single-hull barrage
        // does not cycle the same few spots. Bounded so a long barrage stays cheap.
        let near_clusters = ((ground_rounds as usize).saturating_mul(9) / 10)
            .div_ceil(hull_count * 2 * NEAR_ROUNDS_PER_CLUSTER)
            .clamp(NEAR_CLUSTERS_PER_SIDE, 64);
        let walk_clusters = (ground_rounds as usize / 6)
            .div_ceil(hull_count * 2 * WALK_ROUNDS_PER_CLUSTER)
            .clamp(WALK_CLUSTERS_PER_SIDE, 16);

        // Interleave hulls and flanks at each range bracket so successive salvos
        // walk across the position instead of exhausting one ship before moving on.
        // Each cluster is a short group at one bracket, so rounds bracket instead
        // of scattering like a uniform ring.
        for index in 0..near_clusters {
            let drift = ((index.wrapping_mul(37) % 17) as f32 / 17.0 - 0.5) * 0.12;
            let bracket = (NEAR_BRACKET[index % NEAR_BRACKET.len()] + drift).clamp(0.0, 1.0);
            for &hull in hulls {
                if hull.width <= 0.0 {
                    continue;
                }
                let flank = hull.flank_half_width() + hull.width * SILHOUETTE_MISS_GAP;
                let near_reach = hull.width * NEAR_MISS_REACH_SHARE;
                let center = flank + near_reach * bracket;
                for side in [-1.0, 1.0] {
                    let mut cluster = MissCluster::default();
                    for round in 0..NEAR_ROUNDS_PER_CLUSTER {
                        let jitter = (round as f32 - 1.0) * hull.width * CLUSTER_JITTER_SHARE;
                        let offset = (center + jitter).max(flank);
                        if let Some(point) = ground_spot(hull, side, offset, vertical_limits, hulls)
                        {
                            if !seen.contains(&point) {
                                seen.push(point);
                                cluster.points.push(point);
                            }
                        }
                    }
                    if !cluster.points.is_empty() {
                        misses.near.push(cluster);
                    }
                }
            }
        }
        for index in 0..walk_clusters {
            let drift = ((index.wrapping_mul(53) % 13) as f32 / 13.0 - 0.5) * 0.14;
            let bracket = (WALK_BRACKET[index % WALK_BRACKET.len()] + drift).clamp(0.0, 1.0);
            for &hull in hulls {
                if hull.width <= 0.0 {
                    continue;
                }
                let flank = hull.flank_half_width() + hull.width * SILHOUETTE_MISS_GAP;
                let near_reach = hull.width * NEAR_MISS_REACH_SHARE;
                let center = flank + near_reach + hull.width * WALK_MISS_REACH * bracket;
                for side in [-1.0, 1.0] {
                    let mut cluster = MissCluster::default();
                    for round in 0..WALK_ROUNDS_PER_CLUSTER {
                        let jitter = (round as f32 - 0.5) * hull.width * CLUSTER_JITTER_SHARE * 2.0;
                        let offset = (center + jitter).max(flank + near_reach);
                        if let Some(point) = ground_spot(hull, side, offset, vertical_limits, hulls)
                        {
                            if !seen.contains(&point) {
                                seen.push(point);
                                cluster.points.push(point);
                            }
                        }
                    }
                    if !cluster.points.is_empty() {
                        misses.walk.push(cluster);
                    }
                }
            }
        }
        let near_points: usize = misses.near.iter().map(|cluster| cluster.points.len()).sum();
        let walk_points: usize = misses.walk.iter().map(|cluster| cluster.points.len()).sum();
        let widths: Vec<f32> = hulls.iter().map(|hull| hull.width).collect();
        log::info!(
            "CCU: shelling replay terrain: {near_points} near and {walk_points} walking landing spots in {} and {} clusters around {} hulls, widths={widths:?}",
            misses.near.len(),
            misses.walk.len(),
            hulls.len()
        );
        Some((Self { ground_x, ground_y }, misses))
    }

    /// Offset an impact vertically to fake depth. The return point is in world
    /// space; the same value is used by the tracer and the impact.
    ///
    /// # Safety
    /// Reads fixed 1.163 frame-size scalars on the game thread. The frame was
    /// captured from the live battle viewport.
    pub(super) unsafe fn depth_point(&self, base: Point, depth: Depth, hulls: &[Hull]) -> Point {
        // Far rounds prefer a real terrain point on a nearby rise. That makes
        // the burst a ground hit on the distant ridge instead of a free-air
        // explosion. If the ground is flat, fall back to the screen offset.
        if depth == Depth::Far {
            if let Some(point) = self.far_ground_point(base, hulls) {
                return point;
            }
        }
        let zoom = f32::from_bits(FRAME_ZOOM_BITS.load(Ordering::Relaxed));
        if !zoom.is_finite() || zoom <= 0.0 {
            return base;
        }
        let height = read::<i32>(FRAME_HEIGHT) as f32;
        let mut point = base;
        point[1] += depth.screen_offset() * height / zoom;
        point
    }

    /// Highest clear terrain point within roughly 2.4 hull widths. The search
    /// allows a sky-height band above the framed hulls so background peaks are
    /// eligible, but still rejects points under a hull.
    ///
    /// # Safety
    /// Same landscape contract as [`ground_point`]: the tactical terrain is
    /// loaded and the frame was captured from this battle.
    unsafe fn far_ground_point(&self, base: Point, hulls: &[Hull]) -> Option<Point> {
        let vertical_limits = [
            self.ground_y[0] - MAX_MISS_DROP,
            self.ground_y[1] + MAX_MISS_DROP,
        ];
        let width = hulls
            .iter()
            .map(|hull| hull.width.max(hull.radius * 2.0))
            .fold(0.0, f32::max)
            .max(80.0);
        let mut best: Option<Point> = None;
        for step in 1..=4 {
            let dx = width * 0.6 * step as f32;
            for x in [base[0] - dx, base[0] + dx] {
                if let Some(point) = clear_ground_point(x, vertical_limits, hulls) {
                    if point[1] < base[1] - 10.0 && best.is_none_or(|current| point[1] < current[1])
                    {
                        best = Some(point);
                    }
                }
            }
        }
        best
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
        FRAME_ZOOM_BITS.store(
            if zoom.is_finite() { zoom.to_bits() } else { 0 },
            Ordering::Relaxed,
        );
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

/// Sample one terrain point on a flank at `offset` from the hull centre.
unsafe fn ground_spot(
    hull: Hull,
    side: f32,
    offset: f32,
    vertical_limits: Point,
    hulls: &[Hull],
) -> Option<Point> {
    let x = hull.center[0] + side * offset;
    clear_ground_point(x, vertical_limits, hulls)
}

/// Sample the live tactical landscape on the game thread and reject points inside any hull.
unsafe fn clear_ground_point(x: f32, vertical_limits: Point, hulls: &[Hull]) -> Option<Point> {
    let point = ground_point(x)?;
    let clear = |hull: &Hull| {
        let sideways = (point[0] - hull.center[0]).abs();
        let drop = (point[1] - hull.center[1]).abs();
        if hull.width > 0.0 {
            // A ground burst under the hull still reads as a hit from the side
            // view, so require horizontal clearance from every ship.
            sideways >= hull.flank_half_width()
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
pub(super) unsafe fn impact(
    point: Point,
    ground: bool,
    intensity: f32,
    cue: u32,
    opening: bool,
    depth: Depth,
) {
    // ABI from World_ThermalPass at 0x140128aee. The +0x10 request field controls
    // visual size; the last float is the light's z. Kind 0 is an ordinary burst.
    let spawn: unsafe extern "C" fn(*const Point, f32, i32, f32, f32, f32, u8, i32, f32) =
        std::mem::transmute(SPAWN_EXPLOSION_FX);
    let variation = (cue & 0xff) as f32 / 255.0;
    // Keep cosmetic misses small and earthy; make real hull hits larger so the
    // damage that actually landed is the thing that reads as heavy.
    let mut size = if ground {
        9.0 + 4.0 * variation + 5.0 * intensity
    } else {
        26.0 + 10.0 * variation + 4.0 * intensity
    };
    if ground && !opening {
        size *= ground_size_scale(cue);
    }
    // The warning round is the first thing the scene shows; give it a fixed,
    // noticeably larger blast so the opening hit lands with the whistle. Other
    // rounds scale with their depth band.
    if opening {
        size *= 2.5;
    } else {
        size *= depth.fx_size();
    }
    let fx_count = rd::<usize>(FX_LIST_COUNT).unwrap_or(0);
    let opacity = if SHELLING_FX_OPACITY_ENABLED {
        shelling_fx_opacity(cue) * depth.fx_opacity()
    } else {
        1.0
    };
    let _ = QUIET_IMPACT.try_with(|quiet| {
        let previous = quiet.replace(true);
        spawn(&point, 0.0, 0, size, 0.0, 0.0, 0, 41, 1.0);
        // A second plume breaks up identical silhouettes on heavy ground hits and
        // adds weight to real hull impacts. Far hits stay single and subtle.
        let plume = if ground {
            depth != Depth::Far && (opening || (intensity > 0.7 && (cue & 1) == 0))
        } else {
            (cue & 3) == 0
        };
        if plume {
            let side = if (cue & 2) == 0 { -1.0 } else { 1.0 };
            let offset = [point[0] + side * (10.0 + 8.0 * variation), point[1]];
            let scale = if ground { 0.65 } else { 0.55 };
            spawn(&offset, 0.0, 0, size * scale, 0.0, 0.0, 0, 41, 1.0);
        }
        quiet.set(previous);
    });
    if SHELLING_FX_OPACITY_ENABLED {
        reduce_shelling_fx_opacity(fx_count, opacity);
    }
    if depth == Depth::Foreground {
        promote_shelling_fx_stage(fx_count, FOREGROUND_STAGE);
    }
    if opening {
        sound::shelling_opening_impact(cue);
    } else {
        sound::shelling_impact(ground, intensity, cue, depth);
    }
}

/// Small mid-air flak airburst for a CIWS interception. Purely visual and auditory: it spawns
/// the stock explosion FX at `point` and plays an impact cue, with no body damage or hull
/// explosion. Unlike a real shell impact this never dispatches `Body_Explode`.
///
/// # Safety
/// Game-thread raid tick with the native world and effects manager initialized. `point` is a
/// finite world coordinate.
pub(super) unsafe fn airburst(point: Point, intensity: f32, cue: u32, depth: Depth) {
    let spawn: unsafe extern "C" fn(*const Point, f32, i32, f32, f32, f32, u8, i32, f32) =
        std::mem::transmute(SPAWN_EXPLOSION_FX);
    let variation = (cue & 0xff) as f32 / 255.0;
    let size = (7.0 + 3.0 * variation + 2.0 * intensity).min(15.0);
    let _ = QUIET_IMPACT.try_with(|quiet| {
        let previous = quiet.replace(true);
        spawn(&point, 0.0, 0, size, 0.0, 0.0, 0, 41, 1.0);
        quiet.set(previous);
    });
    // Reuse the ground-impact sample palette at reduced weight: it reads as a distant sharp crack
    // rather than a hull detonation.
    sound::shelling_impact(true, intensity * 0.5, cue, depth);
}

/// Reduce the opacity and brightness of the stock explosion particles created by one shelling
/// impact. `opacity` is the per-impact scale in
/// `SHELLING_FX_OPACITY_MIN..=SHELLING_FX_OPACITY_MAX`. The flash body's light power stays stock
/// so the explosion does not dim the scene-wide light grid.
///
/// `FX_SpawnExplosionDebris` registers every new particle effect in the global FX list and
/// attaches them to one stage-0x29 flash body. The call is synchronous and creates no other
/// effects, so the list delta identifies exactly the objects that belong to this shelling
/// burst. Ordinary combat explosions never pass through this helper.
///
/// # Safety
/// Call on the game thread immediately after the synchronous stock spawn. The global FX list
/// must be initialized and every new node/FX still alive; each pointer is readability-checked
/// before the transient colour fields are borrowed and scaled. The objects stay game-owned.
unsafe fn reduce_shelling_fx_opacity(count_before: usize, opacity: f32) {
    let Some(count_after) = rd::<usize>(FX_LIST_COUNT) else {
        return;
    };
    let created = count_after
        .saturating_sub(count_before)
        .min(MAX_SHELLING_FX_OBJECTS);
    if created == 0 {
        return;
    }
    let Some(head) = rd::<usize>(FX_LIST_HEAD) else {
        return;
    };
    let Some(mut node) = rd::<usize>(head + FX_LIST_FIRST) else {
        return;
    };
    let mut bodies = [0usize; 8];
    let mut body_count = 0;
    let mut first_owner = 0usize;
    let mut first_stage = i32::MIN;
    for _ in 0..created {
        if node == 0 || node == head {
            break;
        }
        let Some(fx) = rd::<usize>(node + FX_NODE_OBJECT) else {
            break;
        };
        let next = rd::<usize>(node + FX_NODE_NEXT);
        if fx != 0 && readable_span(fx, FX_OBJECT_BYTES) {
            // FX_SetupParticleEmission copies these base/target colours into every
            // emitted particle. Additive sprites ignore alpha, so scale RGB as well.
            for offset in [
                FX_COLOR_R, FX_COLOR_G, FX_COLOR_B, FX_COLOR_A, FX_DELTA_R, FX_DELTA_G, FX_DELTA_B,
                FX_DELTA_A,
            ] {
                let address = fx + offset;
                if let Some(value) = rd::<f32>(address) {
                    if value.is_finite() && value > 0.0 {
                        (address as *mut f32).write_unaligned(value * opacity);
                    }
                }
            }
            if let Some(body) = rd::<usize>(fx + FX_OWNER_BODY) {
                if first_owner == 0 {
                    first_owner = body;
                    first_stage = if body != 0 && readable_span(body, BODY_STAGE + 4) {
                        read::<i32>(body + BODY_STAGE)
                    } else {
                        i32::MIN
                    };
                }
                if body != 0
                    && readable_span(body, BODY_STAGE + 4)
                    && read::<i32>(body + BODY_STAGE) == EXPLOSION_STAGE
                    && !bodies[..body_count].contains(&body)
                    && body_count < bodies.len()
                {
                    bodies[body_count] = body;
                    body_count += 1;
                }
            }
        }
        let Some(next) = next else {
            break;
        };
        node = next;
    }
    if !FX_OPACITY_LOGGED.swap(true, Ordering::Relaxed) {
        log::info!(
            "CCU: shelling particle opacity {opacity:.3}: {created} new effects, {body_count} flash bodies, first owner={first_owner:#x}, stage={first_stage}"
        );
    }
}

/// Move the flash bodies created by one synchronous shelling impact to a higher
/// render stage. Foreground bursts sit below the generated ground bodies, and
/// the stock explosion stage (`0x29`) draws before the ground stage (`0x2a`), so
/// without this the terrain sprite hides the burst. The FX-list delta bounds the
/// walk, so no effect from another scene is touched.
///
/// # Safety
/// Call on the game thread immediately after the synchronous spawn. Every new
/// node/FX/body is readability-checked before its scalar stage field is written;
/// the objects remain game-owned.
unsafe fn promote_shelling_fx_stage(count_before: usize, stage: i32) {
    let Some(count_after) = rd::<usize>(FX_LIST_COUNT) else {
        return;
    };
    let created = count_after
        .saturating_sub(count_before)
        .min(MAX_SHELLING_FX_OBJECTS);
    if created == 0 {
        return;
    }
    let Some(head) = rd::<usize>(FX_LIST_HEAD) else {
        return;
    };
    let Some(mut node) = rd::<usize>(head + FX_LIST_FIRST) else {
        return;
    };
    let mut promoted = 0;
    for _ in 0..created {
        if node == 0 || node == head {
            break;
        }
        let Some(fx) = rd::<usize>(node + FX_NODE_OBJECT) else {
            break;
        };
        let next = rd::<usize>(node + FX_NODE_NEXT);
        if fx != 0 && readable_span(fx, FX_OBJECT_BYTES) {
            if let Some(body) = rd::<usize>(fx + FX_OWNER_BODY) {
                if body != 0
                    && readable_span(body, BODY_STAGE + size_of::<i32>())
                    && read::<i32>(body + BODY_STAGE) == EXPLOSION_STAGE
                {
                    ((body + BODY_STAGE) as *mut i32).write_unaligned(stage);
                    promoted += 1;
                }
            }
        }
        let Some(next) = next else {
            break;
        };
        node = next;
    }
    if promoted != 0 && !FOREGROUND_STAGE_LOGGED.swap(true, Ordering::Relaxed) {
        log::info!("CCU: foreground shelling FX promoted to stage {stage:#x} ({promoted} bodies)");
    }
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
    zoom: f32,
}

impl SkyEntry {
    /// Invert the tactical world-line projection so the shot starts beyond the actual viewport,
    /// including on wider shots that zoom out to fit the whole garrison.
    ///
    /// # Safety
    /// Called on the battle render seam with its native projection installed.
    pub(super) unsafe fn capture() -> Option<Self> {
        let [x, y, fast_x, fast_y, slow_x, slow_y]: [f32; 6] = read(CAMERA);
        let [origin_x, origin_y]: Point = read(PROJECTION_ORIGIN);
        let zoom: f32 = read(ZOOM);
        if !zoom.is_finite() || zoom <= 0.0 {
            return None;
        }
        let width = read::<i32>(FRAME_WIDTH) as f32;
        let height = read::<i32>(FRAME_HEIGHT) as f32;
        let width = if width.is_finite() && width > 0.0 {
            width
        } else {
            1600.0
        };
        let height = if height.is_finite() && height > 0.0 {
            height
        } else {
            900.0
        };
        let top = y + fast_y + slow_y - origin_y / zoom;
        let left = x + fast_x + slow_x - origin_x / zoom;
        let right = left + width / zoom;
        let bottom = top + height / zoom;
        let above_top = top - TRACER_ENTRY_MARGIN_PX / zoom;
        if !above_top.is_finite()
            || ![left, right, top, bottom]
                .iter()
                .all(|value| value.is_finite())
        {
            VIEW_BOUNDS_VALID.store(false, Ordering::Relaxed);
            return None;
        }
        SKY_ENTRY_Y_BITS.store(above_top.to_bits(), Ordering::Relaxed);
        for (index, value) in [left, right, top, bottom].into_iter().enumerate() {
            VIEW_BOUNDS_BITS[index].store(value.to_bits(), Ordering::Relaxed);
        }
        VIEW_BOUNDS_VALID.store(true, Ordering::Release);
        Some(Self { above_top, zoom })
    }

    /// Draw one non-interactive backdrop shell passing from above the viewport to below it, with
    /// its own continuous fake perspective size/alpha.
    ///
    /// # Safety
    /// The battle renderer still owns the projection captured by [`Self::capture`].
    pub(super) unsafe fn background_tracer(&self, shell: BackgroundShell, time: f64) {
        if !time.is_finite()
            || !shell.fired_at.is_finite()
            || !shell.lands_at.is_finite()
            || time < shell.fired_at
            || time >= shell.lands_at
        {
            return;
        }
        let duration = shell.lands_at - shell.fired_at;
        if !duration.is_finite() || duration <= 0.0 {
            return;
        }
        let fraction = ((time - shell.fired_at) / duration) as f32;
        if !fraction.is_finite() {
            return;
        }
        let f = fraction.clamp(0.0, 1.0);
        let dx = shell.to[0] - shell.from[0];
        let dy = shell.to[1] - shell.from[1];
        let path_length = dx.hypot(dy);
        if !path_length.is_finite() || path_length <= 1.0 {
            return;
        }
        let head = [shell.from[0] + dx * f, shell.from[1] + dy * f];
        let perspective = shell.perspective.clamp(0.30, 1.90);
        let size = (0.38 + 0.55 * perspective).clamp(0.38, 1.40);
        let length_factor = (0.45 + 0.50 * perspective).clamp(0.45, 1.40);
        let world_length = TRACER_LENGTH_PX * length_factor / self.zoom;
        let tail_scale = world_length / path_length;
        let tail = [head[0] - dx * tail_scale, head[1] - dy * tail_scale];
        let alpha = (0.22 + 0.34 * perspective).clamp(0.22, 0.88);
        for (layer_width, color) in [
            (8.0 * size, TRACER_BODY_COLOR),
            (2.6 * size, TRACER_HOT_COLOR),
        ] {
            draw_capsule_with_slices(
                tail,
                head,
                layer_width,
                shade_alpha(color, alpha),
                &BACKGROUND_CAPSULE_SLICES,
            );
        }
    }

    /// Entry origin above the live viewport along the barrage's approach line, used for flights
    /// that do not store their own scheduled origin.
    pub(super) fn approach_origin(&self, target: Point, direction: f32) -> Point {
        let [dx, dy] = approach_offset(direction);
        let rise = (target[1] - self.above_top).max(-dy);
        [target[0] + dx * (rise / -dy), target[1] - rise]
    }

    /// Draw a descending shell from `origin` to `target` along the barrage's approach line.
    ///
    /// # Safety
    /// The battle renderer still owns the projection captured by [`Self::capture`].
    pub(super) unsafe fn tracer(&self, origin: Point, target: Point, fraction: f32, depth: Depth) {
        let f = fraction.clamp(0.0, 1.0);
        // Gentle ease-in so shells visibly accelerate into terminal impact. Keep this exact
        // interpolation identical to `barrage_tick`'s CIWS aim point along origin -> target.
        let progress = f * (0.75 + 0.25 * f);
        let span = [target[0] - origin[0], target[1] - origin[1]];
        if !span[0].is_finite() || !span[1].is_finite() || span[1] <= 0.0 {
            return;
        }
        let head = [
            origin[0] + span[0] * progress,
            origin[1] + span[1] * progress,
        ];
        let length = span[0].hypot(span[1]).max(1.0);
        // Keep the glow a constant screen length; the projection shrinks world
        // lines with the zoom. Depth still stretches it a little.
        let world_length = TRACER_LENGTH_PX * depth.tracer_length() / self.zoom;
        let tail_scale = world_length / length;
        let tail = [
            head[0] - span[0] * tail_scale,
            head[1] - span[1] * tail_scale,
        ];
        let width = depth.tracer_width();
        let alpha = depth.tracer_alpha();

        // Vanilla 180 mm HE (FireShell case 0x19) is a 0.375-unit body with a very bright warm
        // light (lightPower 10000, colour 1.0/0.9843/0.8235) and no particle trail. In tactical
        // combat the bloom reads as a long red-orange capsule with a white-hot centre. Draw each
        // colour layer as a tapered capsule so the ends are rounded rather than cut rectangles.
        let layers = [
            (13.0, TRACER_HALO_COLOR),
            (8.0, TRACER_BODY_COLOR),
            (3.5, TRACER_HOT_COLOR),
            (1.8, TRACER_CORE_COLOR),
        ];
        for (layer_width, color) in layers {
            draw_capsule(tail, head, layer_width * width, shade_alpha(color, alpha));
        }
    }
}

/// Draw a soft-ended capsule from `tail` to `head` using the native screen-space
/// line primitive. Each slice has a constant width, but the end slices taper to
/// 10% so the silhouette reads as rounded at replay scale.
unsafe fn draw_capsule(tail: Point, head: Point, width: f32, color: u32) {
    draw_capsule_with_slices(tail, head, width, color, &TRACER_CAPSULE_SLICES);
}

unsafe fn draw_capsule_with_slices(
    tail: Point,
    head: Point,
    width: f32,
    color: u32,
    slices: &[(f32, f32, f32)],
) {
    let [dx, dy] = [head[0] - tail[0], head[1] - tail[1]];
    for &(start, end, scale) in slices {
        let slice_width = width * scale;
        if slice_width < 0.35 {
            continue;
        }
        visual::world_line(
            [tail[0] + dx * start, tail[1] + dy * start],
            [tail[0] + dx * end, tail[1] + dy * end],
            slice_width,
            color,
        );
    }
}
