//! Short spectator raid using Steam 1.163's SCR_MISSILE defender lifecycle.
//! Unlike ordinary Combat, this returns surviving defenders to the campaign immediately.
//! Native contracts and otherwise unmodified state transitions: docs/strategic-shelling.md.

use std::{
    mem::{offset_of, size_of},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Mutex,
    },
};

use patchy_host::Condition;

use crate::patchy::{PatchSession, ReturnType, Trampoline};

use crate::{
    memory::{rd, readable_span, writable_span},
    native::{read, roster, CLOCK, OFF_ACTIVE, OFF_STATE, SCENE_FLAGS},
    native_layout::{
        Body, Creature, Link, Node, PartStats, BODY_HEIGHT, BODY_WEAPON_BLOCK, BODY_WEAPON_LATCH,
        BODY_WEAPON_LOADED, BODY_WEAPON_POWER, BODY_WEAPON_TIMER, BODY_WIDTH, NODE_OWNER,
    },
    ship_health::health_summary as ship_health_summary,
    sound,
};

use super::{
    airborne, estimate, is_ship,
    presentation::{self, approach_offset, Frame, GroundMisses, Hull, Point},
    shell, strike, Depth, ESCADRA_CLASS, ESCADRA_READ_SPAN, NODE_CODE,
};

const SIDE_A: usize = 0x1_43a1_58e0;
const SIDE_B: usize = 0x1_43a1_59c0;
const LINK_CONSTRUCT: usize = 0x1_4019_4bd0;
const LINK_COPY: usize = 0x1_4019_4b80;
const LINK_UNLINK: usize = 0x1_4019_4d20;
const LINK_VEC_CLEAR: usize = 0x1_400c_2400;
const LINK_VEC_GROW: usize = 0x1_4000_4b00;
const LOAD_LEVEL: usize = 0x1_4025_afd0;
// Native Battle_InitPlayerRoster call in SCR_MISSILE; CCU's tick hook replaces it while active.
const BATTLE_INIT_PLAYER_ROSTER: usize = 0x1_402d_4330;
// Native `ShipLink_SnapAllBodies` (0x1401bccb0), the stock battle-spawn gear-fold routine.
const SNAP_FOLDED_GEAR: usize = 0x1_401b_ccb0;
const BATTLE_RENDER: usize = 0x1_4030_50a0;
const BATTLE_RENDER_CALL: usize = 0x1_4030_0d7d;
const COMBAT_EVENTS: usize = 0x1_4029_a7d0;
const COMBAT_EVENTS_CALL: usize = 0x1_4030_93fa;
/// Native per-part command dispatcher (servo command 200 turns the turret joint).
const PART_HANDLE_COMMAND: usize = 0x1_4005_33f0;
/// Native one-gun fire gate: checks power/loaded/rate/block, then FireGun -> FireShell.
const FIRE_GUNS: usize = 0x1_4005_59e0;
/// Body angle field (`m_angle`), compared with the desired gun-local angle before firing.
const BODY_ANGLE: usize = offset_of!(Body, angle);
/// Body weapon counter / block / latch byte span `[0x850, 0x876)` that C-RAM writes.
const WEAPON_WRITE_START: usize = offset_of!(Body, weapon_ammo);
const WEAPON_WRITE_BYTES: usize = (BODY_WEAPON_LATCH + 2) - WEAPON_WRITE_START;
/// `FindAmmoIndex(const char*)`: table index of an ammo record by `item_name`.
const FIND_AMMO_INDEX: usize = 0x1_4021_abb0;
/// Vanilla 37 mm plain HE ammo record.
const AMMO_37_ITEM: &std::ffi::CStr = c"ITEM_AMMO_37MM";
// Body_DieExplode and all five ShipStatusCheck "ship lost" branches queue this code;
// PlayRadioSounds_ maps 0x1b to radio_kill_01–03.
const KILL_CONFIRMATION: i32 = 0x1b;
const QUEUE_RADIO: usize = 0x1_402c_99e0;
const KILL_RADIO_CALLS: [usize; 6] = [
    // Body_DieExplode: a destroyed part can queue the confirmation directly.
    0x1_4002_4021,
    // ShipStatusCheck: low thrust, no fuel/power, critical parts.
    0x1_4006_ae23,
    0x1_4006_af6e,
    0x1_4006_b0e4,
    0x1_4006_b270,
    0x1_4006_b3df,
];
// A queued code may still drain after the native return; keep blocking brief insertions.
const KILL_RADIO_TAIL_SECONDS: f64 = 5.0;
const CREATURE_BOUNDS_WIDTH: usize = 0x1848;
const CREATURE_BOUNDS_HEIGHT: usize = 0x184c;
const _: () = assert!(CREATURE_BOUNDS_HEIGHT + size_of::<f32>() <= size_of::<Creature>());
const MAX_DEFENDERS: usize = 4; // Native setup limit.
const MAX_GROUND_ROUNDS: u32 = 180;
const WIDE_MISS_INTERVAL: u32 = 10;
// Opening ranging rounds: wide, hesitant misses before the battery finds the range.
const RANGING_GROUND_ROUNDS: u32 = 4;
const MAX_IN_FLIGHT: usize = 48;
/// Ceiling on the real shells one raid spawns. A barrage of thousands of rounds at close range
/// would otherwise resolve every round as a hit; the surplus is dropped and logged.
const MAX_REAL_SHELLS: u32 = 240;
/// Ceiling on cosmetic CIWS interception visuals. The hit model can intercept many more rounds
/// than this; the surplus stays in the math but is not shown on screen.
const MAX_INTERCEPT_VISUALS: u32 = 48;
/// Native 37 mm gun caliber key (`m_weapon_caliber` / `PartStats.caliber` = 5).
const CALIBER_37_MM: i32 = 5;
/// Stock 37 mm mount OID fallback in case a modified part keeps the stock identity without the
/// caliber key. The caliber table (`OL.seria`) maps `MDL_CANNON_30_6` to 37 mm.
const STOCK_37MM_OID: &[u8] = b"MDL_CANNON_30_6";
/// Airburst height above the target hull: `ship.y - half_height - rise`, with `-y` up.
const AIRBURST_RISE_MIN: f32 = 430.0;
const AIRBURST_RISE_MAX: f32 = 720.0;
/// CIWS burst lead window before the incoming shell reaches its airburst point. The mounts track
/// the incoming shell from this range and keep firing while it descends.
const CIWS_LEAD_MIN: f64 = 0.55;
const CIWS_LEAD_MAX: f64 = 0.80;
/// How far above the aim point a shell spawns when the framed viewport is not known yet. The
/// camera leaves at least 1,200 world units of sky above the ground, so this is always off screen.
const SHELL_FALLBACK_RISE: f32 = 1_600.0;
/// Sideways scatter of the entry point, so two shells of one salvo do not share a tight track.
const SHELL_SPAWN_SCATTER: f32 = 220.0;
/// Shortest and longest pause between two real shells. The gap shrinks as the barrage resolves
/// more shells, so a heavy barrage stays watchable without turning into a focused burst.
const REAL_SHELL_GAP_MAX: f64 = 0.30;
const REAL_SHELL_GAP_MIN: f64 = 0.12;
/// Bounds of the real-shell spacing after applying the firing fleet's barrel scale.
const REAL_SHELL_GAP_SCALED_MIN: f64 = 0.08;
const REAL_SHELL_GAP_SCALED_MAX: f64 = 0.55;
/// Minimum pause before the same defender is targeted again when another live defender still has
/// shells left, preventing 5–6 shells in a row from locking onto one hull.
const PER_SHIP_REAL_GAP: f64 = 0.35;
/// Fraction of a module's radius a shell may be aimed away from its centre.
const AIM_JITTER_SHARE: f32 = 0.6;
/// After the last shell lands, let secondary explosions, fires and sinking play out.
const SHELL_SETTLE_SECONDS: f64 = 4.0;
/// The warning round uses the same visible descent as every other shell and
/// lands 0.5 s before the selected whistle's cue tail; it waits above the
/// viewport while the whistle builds.
const WARNING_IMPACT_LEAD_SECONDS: f64 = 0.5;
/// Every Nth scheduled shell also gets the incoming whistle. Its visible
/// descent stays at the normal speed; the cue runs for its variant's full
/// length and the shell enters the viewport for the final stretch.
const WHISTLE_EVERY_NTH_SHELL: u32 = 10;
/// Chance (percent) that the enemy crew starts an alert voice line before the
/// leading round lands.
const VOICE_ALERT_CHANCE_PERCENT: u32 = 5;
/// When the alert triggers, play a 2-second calm-crowd lead-in before the
/// warning whistle and leading strike (pre-strike delay).
const PRE_STRIKE_DELAY_SECONDS: f64 = 2.0;
/// The voice line plays its first 1.1 s (out of 1.53 s) before the leading
/// round's impact cuts off the remaining 0.45 s.
const VOICE_ALERT_PLAY_SECONDS: f64 = 1.1;
const AFTERMATH_SECONDS: f64 = 1.8;
// Tactical raid tracer descent. A shell cannot exceed the Box2D per-step translation clamp
// (2.0 m per 0.02 s step = 100 m/s = 2000 world units/s, `b2Island_Solve` 0x140323be0), so both
// the real shells and the cosmetic tracers are driven at that ceiling. The descent is then the
// path length divided by this speed, not a fixed duration.
const SHELL_MAX_SPEED: f64 = 2_000.0;
const FLIGHT_SECONDS_MIN: f64 = 0.30;
const FLIGHT_SECONDS_MAX: f64 = 1.20;
const FLIGHT_JITTER_SECONDS: f64 = 0.05;
/// Repeating salvo-size weights, scaled by the barrel count (capped at 12) so a lone 1-180 fires
/// single rounds while heavy batteries keep overlapping volleys.
const SALVO_WEIGHTS: [u32; 7] = [2, 5, 7, 4, 7, 5, 6];
const SALVO_BARREL_CAP: u32 = 12;

/// Logarithmic density scale from 1 barrel (~0.24) to 18+ barrels (1.0).
fn barrel_scale(barrels: u32) -> f32 {
    let b = barrels.max(1) as f32;
    ((1.0 + b).ln() / 19.0_f32.ln()).clamp(0.15, 1.0)
}

/// Cosmetic ground-fire density: 0.19 at 1 barrel, 0.67 at 6 and 1.0 at 18+.
fn ground_barrel_density(barrels: u32) -> f32 {
    let b = barrels.max(1) as f32;
    (b / (b + 6.0) * (4.0 / 3.0)).clamp(0.10, 1.0)
}

fn ground_round_cap(barrels: u32) -> u32 {
    let density = ground_barrel_density(barrels);
    (18.0 + 162.0 * density * density).round() as u32
}

#[derive(Clone)]
pub(super) struct Bombardment {
    /// One launch-time accuracy snapshot per round that left the barrel. The tactical raid
    /// resolves the real per-ship shell count from these in launch order.
    pub shots: Vec<estimate::RoundShot>,
    pub seed: u64,
    /// Working 180 mm barrels in the firing fleet; scales tactical density and pacing.
    pub barrels: u32,
    /// Horizontal incoming side from the firing fleet's strategic bearing (-1.0 = left, +1.0 = right).
    pub incoming_direction: f32,
    /// Creature side of the ships this barrage resolves against. Campaign shelling
    /// always targets the hostile garrison (-1.0); the Shipworks test uses +1.0 for
    /// the player team.
    pub target_side: f32,
    /// Campaign shelling: after the raid, garrison ships the raid never targeted take the
    /// calculated damage instead of real shells. The Shipworks test leaves its borrowed fleets
    /// alone.
    pub campaign: bool,
}

impl Bombardment {
    fn rounds(&self) -> u32 {
        u32::try_from(self.shots.len()).unwrap_or(u32::MAX)
    }
}

/// Compact summary of the per-round launch snapshots for logs.
fn shot_summary(shots: &[estimate::RoundShot]) -> String {
    let mut distance_min = f32::INFINITY;
    let mut distance_max = f32::NEG_INFINITY;
    let mut speed_min = f64::INFINITY;
    let mut speed_max = f64::NEG_INFINITY;
    let mut fcr = 0usize;
    let mut airborne = 0usize;
    for shot in shots {
        distance_min = distance_min.min(shot.distance_km);
        distance_max = distance_max.max(shot.distance_km);
        speed_min = speed_min.min(shot.speed_kmh);
        speed_max = speed_max.max(shot.speed_kmh);
        if shot.hit_multiplier > 1.0 {
            fcr += 1;
        }
        if shot.target_airborne {
            airborne += 1;
        }
    }
    format!(
        "{distance_min:.0}-{distance_max:.0} km, {speed_min:.1}-{speed_max:.1} km/h, {fcr}/{} FCR-locked, {airborne} airborne-state",
        shots.len()
    )
}

/// Cosmetic ground rounds for one barrage: the misses, compressed into a short scene and scaled
/// by the firing fleet's barrel count so light batteries do not drag out the raid.
fn ground_rounds(rounds: u32, hits: u32, barrels: u32) -> u32 {
    let misses = rounds.saturating_sub(hits);
    let volume_bands = (1 + misses / 25).ilog2();
    let representative = (18 + 14 * volume_bands).max(hits.saturating_mul(6));
    let density = ground_barrel_density(barrels);
    let mult = 0.08 + 1.17 * density;
    let representative = ((representative as f32) * mult).round() as u32;
    representative
        .min(ground_round_cap(barrels))
        .min(misses.max(18))
}

#[derive(Clone, Copy)]
struct Flight {
    near_miss: bool,
    /// The early warning/ranging round; it gets the heavier opening impact.
    opening: bool,
    depth: Depth,
    point: Point,
    fired_at: f64,
    lands_at: f64,
    cue: u32,
}

/// One intercepted round: a descending cosmetic 180 mm tracer that ends at an airburst point
/// above a defender. The assigned native 37 mm mounts are turned/fired with `Part_HandleCommand`
/// and `FireGuns`, so the game itself spawns the 37 mm tracers, flashes and sound.
#[derive(Clone, Copy)]
struct InterceptFlight {
    origin: Point,
    target: Point,
    fired_at: f64,
    lands_at: f64,
    burst_start: f64,
    depth: Depth,
    cue: u32,
    mounts: [CiwsMountRef; 2],
    mount_count: usize,
}

/// One working upward 37 mm mount on a staged defender, owned by that ship for this raid.
#[derive(Clone, Copy, Default)]
struct CiwsMountRef {
    ship: usize,
    part: usize,
}

/// Upward-capable 37 mm mounts on one ship: count and mount references.
#[derive(Default)]
struct Upward37Guns {
    count: u32,
    mounts: Vec<CiwsMountRef>,
}

/// One native turret action generated for an active interception this tick.
#[derive(Clone, Copy)]
struct NativeCiwsAction {
    ship: usize,
    part: usize,
    target: Point,
    fire: bool,
    idle_aim_up: bool,
}

#[derive(Clone, Copy)]
enum Cadence {
    /// No active salvo; the next round starts the next pattern group.
    Idle,
    /// Randomised multi-gun battery roll; `size` is the whole group length.
    Salvo { left: u8, beat: f64, size: u8 },
}

#[derive(Clone, Copy)]
struct VoiceAlert {
    variant: usize,
    play_at: f64,
    end_at: f64,
    started: bool,
}

struct Raid {
    incoming_direction: f32,
    /// Working 180 mm barrels in the firing fleet; drives density and pacing.
    barrels: u32,
    /// The barrage this raid replays, kept for the calculated damage of the ships it never staged.
    volume: Bombardment,
    /// Identities of the garrison fleets staged into side A. Only identities survive the level
    /// transition; the fleets themselves are resolved again from the campaign after the return.
    fleet_ids: Vec<i64>,
    /// Identities of the defenders this raid actually targets with real shells.
    targeted_ids: Vec<i64>,
    /// Hull footprints of the staged defenders, kept so calculated damage for untargeted garrison
    /// ships shares one combined `shells_on_ships` roll across the whole garrison.
    staged_sizes: Vec<estimate::Footprint>,
    /// Upward 37 mm counts of the staged defenders captured at setup, kept for the post-raid
    /// whole-garrison air-defense umbrella roll.
    staged_upward_37mm: Vec<u32>,
    /// Captured hulls per defender index (None when that defender had no readable hull).
    defender_hulls: Vec<Option<Hull>>,
    /// Working upward 37 mm mounts per defender, used for native aiming/firing.
    ciws_mounts: Vec<Vec<CiwsMountRef>>,
    /// Intercepted would-be hits still to show as cosmetic incoming tracers.
    intercept_shells: Vec<u32>,
    /// Active cosmetic interceptions (tracer + CIWS bursts + airburst).
    intercepts: Vec<InterceptFlight>,
    /// Total intercepted visuals scheduled in this raid, for the teardown log.
    intercepted_scheduled: u32,
    /// Hit-model intercepted total before the visual cap, for logging.
    resolved_intercepted: u32,
    /// Defender creature pointers, borrowed for this raid only and revalidated before each use.
    defenders: Vec<usize>,
    /// The defenders' hulls as captured at setup, for the cosmetic depth offsets.
    hulls: Vec<Hull>,
    /// Real shells still to spawn, one entry per defender.
    shells: Vec<u32>,
    /// Defenders with no module left to aim at, one entry per defender.
    exhausted: Vec<bool>,
    /// Earliest moment each defender should be picked again while other defenders remain ready.
    target_next_at: Vec<f64>,
    /// Index of the defender that took the previous real shell, for anti-repeat spreading.
    last_target: Option<usize>,
    /// Real shells the hit model resolved, before the raid cap.
    resolved_shells: u32,
    /// Remaining miss-refund attempts for airborne targets.
    retries_left: u32,
    spawned_shells: u32,
    failed_shells: u32,
    /// When the last spawned shell is expected to land.
    last_landing: Option<f64>,
    ground_impacts: u32,
    near_misses: u32,
    ground_spots: GroundMisses,
    opening_started: bool,
    cadence: Cadence,
    salvo_step: usize,
    scheduled_shells: u32,
    ground_left: u32,
    ground_scheduled: u32,
    intensity: f32,
    random: u64,
    next_at: f64,
    /// Earliest moment the next real shell may be spawned.
    next_real_at: f64,
    time: f64,
    finish_at: Option<f64>,
    flights: Vec<Flight>,
    max_in_flight: usize,
    frame: Option<Frame>,
    /// Campaign raid whose staged garrison is airborne; enables defender flight and the random
    /// pass-down backdrop barrage.
    airborne: bool,
    /// Initial defender anchors; motion starts only after the first active battle draw.
    airborne_anchors: Vec<(usize, Point)>,
    airborne_started: bool,
    background: Vec<presentation::BackgroundShell>,
    next_background_at: f64,
    background_burst_left: u32,
    /// Pending enemy-radio warning voice line for this raid.
    voice_alert: Option<VoiceAlert>,
    /// When the calm-crowd pre-strike ambience should stop.
    crowd_calm_until: Option<f64>,
    /// Pending warning whistle `(start_at, variant)`.
    warning_whistle: Option<(f64, usize)>,
}

/// Live kill-cue suppression. The raid arms it at native setup, and teardown keeps it
/// armed briefly so status checks during the return cannot queue a stale confirmation.
static KILL_SUPPRESSION_ACTIVE: AtomicBool = AtomicBool::new(false);
static KILL_SUPPRESSION_UNTIL: AtomicU64 = AtomicU64::new(0);
static SUPPRESSED_KILL_CUES: AtomicU32 = AtomicU32::new(0);
static LAST_KILL_LOG: AtomicU64 = AtomicU64::new(0);
static SHELL_FAILURE_LOGGED: AtomicBool = AtomicBool::new(false);
/// Campaign shelling raid whose staged garrison is considered airborne by the native deployment
/// predicate (including an alarmed garrison still at altitude 0). Read by the spawner hook at
/// `0x1402d4699` while the raid is loading; Shipworks test raids leave it false.
static RAID_AIRBORNE: AtomicBool = AtomicBool::new(false);
/// Set by the first active battle draw so airborne motion starts on a presented frame.
static RAID_RENDERED: AtomicBool = AtomicBool::new(false);
/// Kept set from the native raid teardown until the campaign map is observed again, so CCU can
/// distinguish its own tactical detour from leaving the campaign map and keep other fleets'
/// shelling barrages paused across the raid.
static RETURN_SCENE_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Native C-RAM diagnostics: FireGuns attempts/shots and one-shot first-result log guard.
static NATIVE_CIWS_ATTEMPTS: AtomicU32 = AtomicU32::new(0);
static NATIVE_CIWS_SHOTS: AtomicU32 = AtomicU32::new(0);
static NATIVE_CIWS_LOGGED: AtomicBool = AtomicBool::new(false);

impl Raid {
    fn roll(&mut self) -> u32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 32) as u32
    }

    fn sample(&mut self) -> f64 {
        f64::from(self.roll()) / 4_294_967_296.0
    }

    fn space_next_launch(&mut self, now: f64) {
        let intensity = f64::from(self.intensity.clamp(0.15, 1.0));
        let gap = match self.cadence {
            Cadence::Salvo { left, beat, size } if left > 0 => {
                self.cadence = Cadence::Salvo {
                    left: left - 1,
                    beat,
                    size,
                };
                // A heavy battery keeps a tighter roll; light fire breathes more.
                let tempo = 1.05 - 0.30 * intensity;
                (beat * tempo * (1.0 + (self.sample() - 0.5) * 0.28)).max(0.02)
            }
            Cadence::Salvo { size, .. } => {
                // Group finished. Brief pause before the next overlapping volley.
                self.cadence = Cadence::Idle;
                self.group_gap(size)
            }
            Cadence::Idle => {
                let cap = self.barrels.clamp(1, SALVO_BARREL_CAP);
                let weight = SALVO_WEIGHTS[self.salvo_step % SALVO_WEIGHTS.len()];
                let size = (cap * weight).div_ceil(7).max(1) as u8;
                self.salvo_step = (self.salvo_step + 1) % SALVO_WEIGHTS.len();
                let beat = 0.025 + 0.045 * self.sample();
                self.cadence = Cadence::Salvo {
                    left: size.saturating_sub(1),
                    beat,
                    size,
                };
                0.015 + 0.04 * self.sample()
            }
        };
        self.next_at = now + gap;
    }

    fn group_gap(&mut self, size: u8) -> f64 {
        let intensity = f64::from(self.intensity.clamp(0.15, 1.0));
        let tempo = 1.05 - 0.25 * intensity;
        // Keep the dramatic pause after the lone ranging shot, then overlap full salvos.
        let base = if size <= 1 {
            0.32 + 0.20 * self.sample()
        } else {
            0.08 + 0.10 * self.sample()
        };
        let long = if self.sample() < 0.06 {
            0.25 + 0.45 * self.sample().powi(2)
        } else {
            0.0
        };
        (base + long) * tempo
    }

    fn real_shells_left(&self) -> u32 {
        self.shells
            .iter()
            .chain(self.intercept_shells.iter())
            .copied()
            .fold(0_u32, u32::saturating_add)
    }
}

enum State {
    Idle,
    Loading(Bombardment, Vec<i64>, bool),
    Active(Box<Raid>),
}

static RAID: Mutex<State> = Mutex::new(State::Idle);

/// Live real-shell bodies spawned by the active raid. The stock PreTask out-of-bounds cleanup
/// (`SomethingPreTask` around `0x14028712f`) kills any global body more than 500 units outside the
/// level bounds; our shells intentionally spawn above/off the arena so every round keeps the
/// barrage's single approach angle. The cleanup hook skips only these tracked shell bodies.
static RAID_SHELL_BODIES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn track_shell_body(body: usize) {
    if let Ok(mut bodies) = RAID_SHELL_BODIES.lock() {
        if !bodies.contains(&body) && bodies.len() < MAX_REAL_SHELLS as usize {
            bodies.push(body);
        }
    }
}

pub(super) fn untrack_shell_body(body: usize) {
    if let Ok(mut bodies) = RAID_SHELL_BODIES.try_lock() {
        if let Some(index) = bodies.iter().position(|&tracked| tracked == body) {
            bodies.swap_remove(index);
        }
    }
}

fn clear_shell_bodies() {
    if let Ok(mut bodies) = RAID_SHELL_BODIES.lock() {
        bodies.clear();
    }
}

/// Whether the stock out-of-bounds cleanup should leave `body` alive. Runs from the PreTask kill
/// call site only for a body already past the arena margin.
///
/// # Safety
/// Called on the game thread from the native body loop with `body` a live global Body.
unsafe extern "C" fn skip_raid_shell_out_of_bounds(body: usize) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        skip_raid_shell_out_of_bounds_inner(body)
    }))
    .unwrap_or(0)
}

unsafe fn skip_raid_shell_out_of_bounds_inner(body: usize) -> u8 {
    let tracked = RAID_SHELL_BODIES
        .try_lock()
        .ok()
        .is_some_and(|bodies| bodies.contains(&body));
    if !tracked {
        return 0;
    }
    let logic = read::<i32>(body + offset_of!(Body, logic));
    let bullet = read::<u8>(body + offset_of!(Body, bullet));
    u8::from(logic == 100 && bullet != 0)
}

/// v0.3.39 diagnostics for a raid that never reaches its end condition: the game clock of the last
/// report, how many have been written, and their limits.
static RAID_DIAG_AT: AtomicU64 = AtomicU64::new(0);
static RAID_DIAG_LOGS: AtomicU32 = AtomicU32::new(0);
const RAID_DIAG_SECONDS: f64 = 2.0;
const RAID_DIAG_MAX: u32 = 120;

/// Stage the same native side A links as a map encounter, leaving side B empty.
/// Never retain a Rust list or raw fleet pointer across the level transition.
///
/// # Safety
/// Game-thread map input callback with a live campaign, no pending transition,
/// and borrowed fleets from the current profile.
pub(super) unsafe fn start(fleets: &[usize], volume: Bombardment) -> bool {
    start_inner(fleets, volume, true, true)
}

/// Shipworks enters this from FIGHT's level-load seam, where the pending
/// transition flag can already be set by the stock click handler. Its editor
/// and snapshot ships are already assembled, so never run the campaign
/// compact-record expansion on them.
pub(super) unsafe fn start_from_test(fleets: &[usize], volume: Bombardment) -> bool {
    start_inner(fleets, volume, false, false)
}

unsafe fn start_inner(
    fleets: &[usize],
    volume: Bombardment,
    check_pending: bool,
    expand_compact: bool,
) -> bool {
    if fleets.is_empty() || volume.shots.is_empty() {
        log::info!(
            "CCU: shelling raid not started: fleets={}, rounds={}",
            fleets.len(),
            volume.shots.len()
        );
        return false;
    }
    if check_pending && read::<u8>(SCENE_FLAGS[2]) != 0 {
        log::info!("CCU: shelling raid not started: a level transition is already pending");
        return false;
    }
    for vector in [SIDE_A, SIDE_B] {
        let [begin, end, capacity]: [usize; 3] = read(vector);
        if begin > end
            || end > capacity
            || !(capacity - begin).is_multiple_of(size_of::<Link>())
            || capacity - begin > 4096 * size_of::<Link>()
            || (capacity > begin && !readable_span(begin, capacity - begin))
        {
            log::info!(
                "CCU: shelling raid not started: side link vector at {vector:#x} is invalid"
            );
            return false;
        }
    }
    {
        let Ok(raid) = RAID.try_lock() else {
            log::info!("CCU: shelling raid not started: raid state is locked");
            return false;
        };
        if !matches!(*raid, State::Idle) {
            log::info!("CCU: shelling raid not started: previous raid state is still active");
            return false;
        }
    }
    if let Err(reason) = strike::prepare_garrisons(fleets, expand_compact) {
        log::warn!("CCU: shelling raid not started: {reason}");
        return false;
    }
    RAID_AIRBORNE.store(false, Ordering::Relaxed);
    // Campaign shelling: an alarmed garrison can be considered airborne while still at its city
    // (altitude 0, m_unready 0). The native Missile.seria spawner checks altitude only, so force
    // its airborne branch for this raid; Shipworks test raids keep native placement.
    let spawn_airborne =
        expand_compact && fleets.iter().any(|&fleet| strike::fleet_airborne(fleet));
    let rounds = volume.rounds();
    {
        let Ok(mut raid) = RAID.lock() else {
            return false;
        };
        if !matches!(*raid, State::Idle) {
            return false;
        }
        // Keep identities only: no fleet pointer may outlive the level transition.
        let fleet_ids = fleets
            .iter()
            .map(|&fleet| read::<i64>(fleet + offset_of!(Node, id)))
            .collect();
        clear_shell_bodies();
        RAID_AIRBORNE.store(spawn_airborne, Ordering::Relaxed);
        RETURN_SCENE_ACTIVE.store(false, Ordering::Relaxed);
        *raid = State::Loading(volume, fleet_ids, spawn_airborne);
    }
    let clear: unsafe extern "C" fn(usize) = std::mem::transmute(LINK_VEC_CLEAR);
    let load: unsafe extern "C" fn(*const i8, u8, u8) = std::mem::transmute(LOAD_LEVEL);
    // SAFETY: the game owns both vectors and all linked objects. No other native
    // encounter is pending, and this is the same staging order as UpdateStrategicFleet.
    clear(SIDE_A);
    clear(SIDE_B);
    for &fleet in fleets {
        push_link(SIDE_A, fleet);
    }
    log::info!(
        "CCU: shelling raid loading: {rounds} rounds; {} defender fleets; airborne spawn: {spawn_airborne}",
        fleets.len(),
    );
    load(c"Missile.seria".as_ptr(), 0, 0);
    true
}

/// Uses native construction, copying, growth, and unlinking in the same order as
/// the map's own engagement builder. The temporary Link is native scratch storage.
unsafe fn push_link(vector: usize, node: usize) {
    let mut scratch = [0usize; 3];
    let construct: unsafe extern "C" fn(*mut usize, usize) -> usize =
        std::mem::transmute(LINK_CONSTRUCT);
    let copy: unsafe extern "C" fn(usize, *const usize) -> usize = std::mem::transmute(LINK_COPY);
    let grow: unsafe extern "C" fn(usize, usize, *const usize) -> usize =
        std::mem::transmute(LINK_VEC_GROW);
    let unlink: unsafe extern "C" fn(*mut usize) -> usize = std::mem::transmute(LINK_UNLINK);
    construct(scratch.as_mut_ptr(), node);
    let end = read::<usize>(vector + size_of::<usize>());
    let capacity = read::<usize>(vector + 2 * size_of::<usize>());
    if end == capacity {
        grow(vector, end, scratch.as_ptr());
    } else {
        copy(end, scratch.as_ptr());
        ((vector + size_of::<usize>()) as *mut usize).write_unaligned(end + size_of::<Link>());
    }
    unlink(scratch.as_mut_ptr());
}

/// Drops a tactical raid left marked active when the player exits it through a path that skips
/// the native return (quit to title, then load a save). Safe to call only on the strategic map,
/// where a tactical raid cannot own the scene; a pending level load stays `Loading`. Returns true
/// when stale raid state was discarded so the caller can discard the matching shelling campaign
/// session too.
pub(super) fn reset_abandoned_on_map() -> bool {
    let Ok(mut state) = RAID.try_lock() else {
        return false;
    };
    if !matches!(*state, State::Active(_)) {
        return false;
    }
    *state = State::Idle;
    RETURN_SCENE_ACTIVE.store(false, Ordering::Relaxed);
    KILL_SUPPRESSION_ACTIVE.store(false, Ordering::Relaxed);
    RAID_AIRBORNE.store(false, Ordering::Relaxed);
    RAID_RENDERED.store(false, Ordering::Relaxed);
    sound::set_voice_ducking(false);
    // SAFETY: called on the game thread; any live crowd clip is audible state only.
    unsafe { sound::stop_shelling_crowd_calm() };
    airborne::stop();
    clear_shell_bodies();
    log::info!(
        "CCU: discarded stale shelling raid state after leaving the raid without native return"
    );
    true
}

/// Whether CCU's shelling raid owns or is handing back the tactical scene. Used to keep waiting
/// campaign barrages alive while `CAMPAIGN_MAP` is briefly zero.
pub(super) fn scene_active() -> bool {
    RETURN_SCENE_ACTIVE.load(Ordering::Relaxed)
        || RAID
            .try_lock()
            .is_ok_and(|state| !matches!(*state, State::Idle))
}

/// Player-side escadras currently staged in the native engagement side vectors, as stable
/// `(Escadra*, Node::id)` identities. Both sides are scanned because the player's escadra can be
/// in either vector depending on the scene (`Missile.seria` puts it in A, `Bombers.seria` in B).
/// Enemy escadras are harmless here: only identities with an active barrage in `MENU` match.
/// Returns an empty vector when either vector header is malformed; callers must not fall back to
/// interrupting every barrage.
pub(super) unsafe fn escadra_fleets_in_scene() -> Vec<(usize, i64)> {
    let mut fleets = Vec::new();
    for vector in [SIDE_A, SIDE_B] {
        let [begin, end, capacity]: [usize; 3] = read(vector);
        if begin > end
            || end > capacity
            || !(capacity - begin).is_multiple_of(size_of::<Link>())
            || capacity - begin > 4096 * size_of::<Link>()
            || (capacity > begin && !readable_span(begin, capacity - begin))
        {
            continue;
        }
        let mut entry = begin;
        while entry < end {
            let fleet: usize = read(entry + offset_of!(Link, target));
            if fleet != 0
                && readable_span(fleet, ESCADRA_READ_SPAN)
                && read::<u16>(fleet + NODE_CODE) == ESCADRA_CLASS
            {
                let identity = (fleet, read::<i64>(fleet + offset_of!(Node, id)));
                if !fleets.contains(&identity) {
                    fleets.push(identity);
                }
            }
            entry += size_of::<Link>();
        }
    }
    fleets
}

/// Marks that the campaign map has been observed again after a CCU raid return.
pub(super) fn mark_map_live() {
    RETURN_SCENE_ACTIVE.store(false, Ordering::Relaxed);
}

pub(super) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    // B is empty only for our strike. Skip the native B[0] missile creation/
    // count reset and continue at the common setup epilogue (including HUD setup).
    let mut spawn = Trampoline::new();
    let stock = spawn.new_label();
    spawn.preserved_call(is_loading as *const (), &[], &[], ReturnType::Rax);
    spawn.bytes(&[0x84, 0xc0]); // test al, al
    spawn.jump_if(Condition::Equal, stock);
    spawn.absolute_jump(0x1_402d_4ea5);
    spawn.bind(stock).map_err(|err| err.to_string())?;
    // Replay RIP-relative MOV RAX,[SIDE_B::begin] without borrowing a scratch register.
    spawn.bytes(&[0x48, 0xb8]);
    spawn.bytes(&SIDE_B.to_le_bytes());
    spawn.bytes(&[0x48, 0x8b, 0x00]);
    spawn.absolute_jump(0x1_402d_4cf0);
    session
        .detour_trampoline(0x1_402d_4ce9, 7, spawn)
        .map_err(|err| err.to_string())?;

    // Native teardown has already extracted the defenders before it reads B[0].
    // Skip only the ordnance restitution/positioning block, not the fleet aftermath.
    let mut extract = Trampoline::new();
    let stock = extract.new_label();
    extract.preserved_call(is_raid as *const (), &[], &[], ReturnType::Rax);
    extract.bytes(&[0x84, 0xc0]);
    extract.jump_if(Condition::Equal, stock);
    extract.bytes(&[0x48, 0x8b, 0x74, 0x24, 0x48]); // Restore RSI from [rsp+0x48].
    extract.absolute_jump(0x1_402d_509d);
    extract.bind(stock).map_err(|err| err.to_string())?;
    extract.bytes(&[0x48, 0xb8]);
    extract.bytes(&SIDE_B.to_le_bytes());
    extract.bytes(&[0x48, 0x8b, 0x00]);
    extract.absolute_jump(0x1_402d_4f9a);
    session
        .detour_trampoline(0x1_402d_4f93, 7, extract)
        .map_err(|err| err.to_string())?;

    // Shipworks owns the setup/teardown calls themselves. Use the next
    // instruction in each case so both features retain the same native calls.
    let mut setup = Trampoline::new();
    let normal = setup.new_label();
    setup.preserved_call(after_setup as *const (), &[], &[], ReturnType::Rax);
    setup.bytes(&[0x84, 0xc0]);
    setup.jump_if(Condition::Equal, normal);
    // No player ship in the spectator raid; skip the no-control tutorial dialog.
    setup.absolute_jump(0x1_402c_4e78);
    setup.bind(normal).map_err(|err| err.to_string())?;
    setup.absolute_call(crate::native::GET_PROFILE as *const ());
    setup.absolute_jump(0x1_402c_4e06);
    session
        .detour_trampoline(0x1_402c_4e01, 5, setup)
        .map_err(|err| err.to_string())?;

    let mut raid_tick = Trampoline::new();
    raid_tick.preserved_call(tick as *const (), &[], &[], ReturnType::Rax);
    raid_tick.absolute_jump(0x1_402c_5059);
    session
        .detour_trampoline(0x1_402c_5054, 5, raid_tick)
        .map_err(|err| err.to_string())?;

    let mut finish = Trampoline::new();
    finish.preserved_call(after_teardown as *const (), &[], &[], ReturnType::None);
    finish.bytes(&[0x45, 0x33, 0xc0, 0x33, 0xd2]); // xor r8d,r8d; xor edx,edx
    finish.absolute_jump(0x1_402c_50fb);
    session
        .detour_trampoline(0x1_402c_50f6, 5, finish)
        .map_err(|err| err.to_string())?;

    // Use the battle renderer, not the player/ally HUD branch (which can be absent in a raid).
    // SCR_MISSILE_SpawnDefenders computes its airborne flag R13B at 0x1402d4684..0x1402d469e from
    // the first side-A fleet's altitude (+0x168) only. Replace the altitude-zero branch
    // (`XOR R13B,R13B; JMP 0x1402d46a1`, 5 bytes) so a campaign shelling raid whose garrison is
    // airborne by the native deployment predicate (including alerted/unready==0 while still at
    // altitude 0) takes the airborne path. ACES's optional override remains downstream at
    // 0x1402d46a1 and receives the resulting R13B.
    let mut airborne = Trampoline::new();
    airborne.preserved_call(raid_airborne as *const (), &[], &[], ReturnType::Rax);
    airborne.bytes(&[0x41, 0x88, 0xc5]); // mov r13b, al
    airborne.absolute_jump(0x1_402d_46a1);
    session
        .detour_trampoline(0x1_402d_4699, 5, airborne)
        .map_err(|err| err.to_string())?;

    let mut camera = Trampoline::new();
    camera.absolute_call(render_battle as *const ());
    camera.relative_jump(BATTLE_RENDER_CALL + 5);
    session
        .detour_trampoline(BATTLE_RENDER_CALL, 5, camera)
        .map_err(|err| err.to_string())?;

    // This call precedes the battle renderer's stock overlay flush at 0x140309408.
    let mut overlay = Trampoline::new();
    overlay.absolute_call(COMBAT_EVENTS as *const ());
    overlay.preserved_call(draw_tracer as *const (), &[], &[], ReturnType::None);
    overlay.relative_jump(COMBAT_EVENTS_CALL + 5);
    session
        .detour_trampoline(COMBAT_EVENTS_CALL, 5, overlay)
        .map_err(|err| err.to_string())?;

    for &call in &KILL_RADIO_CALLS {
        let mut kill_radio = Trampoline::new();
        kill_radio.absolute_call(suppress_kill_radio as *const ());
        kill_radio.relative_jump(call + 5);
        session
            .detour_trampoline(call, 5, kill_radio)
            .map_err(|err| err.to_string())?;
    }

    // PreTask's out-of-bounds cleanup kills bodies more than 500 units outside the level bounds.
    // That call site is `mov rax,[rbx]; mov rcx,rbx; call [rax+0x48]` (9 bytes). Ask our helper
    // (with RCX = body) and skip only tracked raid shells; every other body keeps the stock call.
    let mut bounds_kill = Trampoline::new();
    let keep = bounds_kill.new_label();
    bounds_kill.preserved_call(
        skip_raid_shell_out_of_bounds as *const (),
        &[0x48, 0x89, 0xd9], // mov rcx,rbx
        &[],
        ReturnType::Rax,
    );
    bounds_kill.bytes(&[0x84, 0xc0]); // test al,al
    bounds_kill.jump_if(Condition::NotEqual, keep);
    bounds_kill.bytes(&[0x48, 0x8b, 0x03]); // mov rax,[rbx]
    bounds_kill.bytes(&[0x48, 0x8b, 0xcb]); // mov rcx,rbx
    bounds_kill.bytes(&[0xff, 0x50, 0x48]); // call qword ptr [rax+0x48]
    bounds_kill.bind(keep).map_err(|err| err.to_string())?;
    bounds_kill.absolute_jump(0x1_4028_7138);
    session
        .detour_trampoline(0x1_4028_712f, 9, bounds_kill)
        .map_err(|err| err.to_string())?;

    airborne::install(session)?;
    presentation::install(session)
}

extern "C" fn is_loading() -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        RAID.lock()
            .is_ok_and(|raid| matches!(*raid, State::Loading(..)))
    }))
    .unwrap_or(false)
}

extern "C" fn is_raid() -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        RAID.lock().is_ok_and(|raid| !matches!(*raid, State::Idle))
    }))
    .unwrap_or(false)
}

/// Native defender-spawner override at 0x1402d4699: returns whether the loading shelling raid
/// should take the airborne placement/gear branch when the fleet's altitude is zero.
extern "C" fn raid_airborne() -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        u8::from(RAID_AIRBORNE.load(Ordering::Relaxed) && is_loading())
    }))
    .unwrap_or(0)
}

/// Clears a poisoned/aborted raid back to `State::Idle` and native control flags so native
/// extraction, teardown and return-to-map paths run their stock branches.
fn reset_raid_state_after_panic(context: &str) {
    log::error!("CCU: caught a panic in {context}; releasing raid state to native control");
    let mut state = match RAID.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            RAID.clear_poison();
            poisoned.into_inner()
        }
    };
    *state = State::Idle;
    drop(state);
    RETURN_SCENE_ACTIVE.store(false, Ordering::Relaxed);
    RAID_AIRBORNE.store(false, Ordering::Relaxed);
    KILL_SUPPRESSION_ACTIVE.store(false, Ordering::Relaxed);
    RAID_RENDERED.store(false, Ordering::Relaxed);
    sound::set_voice_ducking(false);
    airborne::stop();
}

unsafe extern "C" fn after_setup() -> u8 {
    match catch_unwind(AssertUnwindSafe(|| unsafe { after_setup_inner() })) {
        Ok(result) => result,
        Err(_) => {
            reset_raid_state_after_panic("raid setup");
            0
        }
    }
}

unsafe fn after_setup_inner() -> u8 {
    let Ok(mut state) = RAID.lock() else {
        return 0;
    };
    if !matches!(*state, State::Loading(..)) {
        return 0;
    }
    RAID_AIRBORNE.store(false, Ordering::Relaxed);
    let State::Loading(volume, fleet_ids, airborne) = std::mem::replace(&mut *state, State::Idle)
    else {
        return 0;
    };
    let now = read::<f64>(CLOCK);
    // Allocate raid-local storage once, at native setup, not in the render callback.
    let defenders = defenders(volume.target_side);
    if airborne {
        // The stock airborne spawner broadcasts retract but leaves the legs in their extended
        // spawn pose; snap them folded now as the normal combat spawner does.
        let snap_gear: unsafe extern "C" fn(usize, u8) = std::mem::transmute(SNAP_FOLDED_GEAR);
        for &ship in &defenders {
            if is_ship(ship) && crate::native::live_ship(ship) {
                snap_gear(ship, 0);
            }
        }
    }
    let captured: Vec<Option<Hull>> = defenders.iter().map(|&ship| hull(ship)).collect();
    // A defender whose bounds cannot be read takes no shells; the others keep their own chances.
    let footprints: Vec<estimate::Footprint> = captured
        .iter()
        .map(|hull| hull.map_or(estimate::Footprint::default(), Hull::footprint_m))
        .collect();
    let barrels = volume.barrels.max(1);
    let upward: Vec<Upward37Guns> = defenders
        .iter()
        .enumerate()
        .map(|(index, &ship)| {
            upward_37mm_guns(ship, captured[index].map(|hull| hull.center), true, true)
        })
        .collect();
    let upward_counts: Vec<u32> = upward.iter().map(|guns| guns.count).collect();
    let ciws_mounts: Vec<Vec<CiwsMountRef>> = upward.into_iter().map(|guns| guns.mounts).collect();
    let resolved_barrage = estimate::shells_on_ships(
        volume.seed,
        &volume.shots,
        &footprints,
        &upward_counts,
        barrels,
    );
    let mut shells = resolved_barrage.hits;
    let mut intercept_shells = resolved_barrage.intercepted;
    let resolved: u32 = shells.iter().sum();
    if resolved > MAX_REAL_SHELLS {
        for count in &mut shells {
            *count =
                ((u64::from(*count) * u64::from(MAX_REAL_SHELLS)) / u64::from(resolved)) as u32;
        }
        log::warn!(
            "CCU: shelling raid capped at {MAX_REAL_SHELLS} real shells; the hit model resolved {resolved}"
        );
    }
    let resolved_intercepted: u32 = intercept_shells.iter().sum();
    if resolved_intercepted > MAX_INTERCEPT_VISUALS {
        for count in &mut intercept_shells {
            *count = ((u64::from(*count) * u64::from(MAX_INTERCEPT_VISUALS))
                / u64::from(resolved_intercepted)) as u32;
        }
        log::warn!(
            "CCU: shelling raid capped at {MAX_INTERCEPT_VISUALS} interception visuals; the air-defense model intercepted {resolved_intercepted}"
        );
    }
    let planned: u32 = shells.iter().sum();
    let planned_interceptions: u32 = intercept_shells.iter().sum();
    let scale = barrel_scale(barrels);
    let ground_left = ground_rounds(volume.rounds(), planned, barrels);
    let volume_intensity = (ground_left as f32 / MAX_GROUND_ROUNDS as f32).clamp(0.15, 1.0);
    let intensity = (0.35 * volume_intensity + 0.65 * scale).clamp(0.15, 1.0);
    let max_in_flight = (6.0 + 42.0 * scale).round() as usize;
    let hulls: Vec<Hull> = captured.iter().flatten().copied().collect();
    let frame_margin = if airborne {
        airborne::FRAME_MARGIN_X
    } else {
        0.0
    };
    let (frame, ground_spots) = Frame::capture(&hulls, ground_left, frame_margin)
        .map_or((None, GroundMisses::default()), |(frame, spots)| {
            (Some(frame), spots)
        });
    let airborne_anchors: Vec<(usize, Point)> = if airborne {
        presentation::clear_view_bounds();
        defenders
            .iter()
            .filter_map(|&ship| center(ship).map(|anchor| (ship, anchor)))
            .collect()
    } else {
        Vec::new()
    };
    log_defender_roster("before the barrage");
    // Real damage lands from here on, so the campaign records must survive the native return.
    for &ship in &defenders {
        strike::preserve_garrison_damage(ship);
    }
    let footprint_labels: Vec<String> = footprints
        .iter()
        .map(|fp| format!("{:.1}x{:.1}", fp.width_m, fp.height_m))
        .collect();
    log::info!(
        "CCU: shelling barrage plan: {} rounds ({}), {} barrels (scale {scale:.2}), {} real shells on {} defenders (hit model resolved {resolved}), {} interception visuals (air defense intercepted {resolved_intercepted}), {} cosmetic ground rounds, hull footprints [{labels}] m, upward 37mm {upward_counts:?}",
        volume.rounds(),
        shot_summary(&volume.shots),
        barrels,
        planned,
        defenders.len(),
        planned_interceptions,
        ground_left,
        labels = footprint_labels.join(", "),
    );
    let targeted_ids: Vec<i64> = defenders
        .iter()
        .map(|&ship| read::<i64>(ship + offset_of!(Node, id)))
        .collect();
    for (index, &ship) in defenders.iter().enumerate() {
        log::info!(
            "CCU: shelling defender plan: ship {} at {ship:#x}, hull {:.1}x{:.1} m, {} real shells, {} intercepted visuals, {} upward 37mm mounts",
            targeted_ids[index],
            footprints[index].width_m,
            footprints[index].height_m,
            shells[index],
            intercept_shells[index],
            upward_counts[index],
        );
    }
    let defender_count = shells.len();
    let random = volume.seed.rotate_right(23).max(1);
    *state = State::Active(Box::new(Raid {
        incoming_direction: if volume.incoming_direction < 0.0 {
            -1.0
        } else {
            1.0
        },
        barrels,
        volume,
        fleet_ids,
        targeted_ids,
        staged_sizes: footprints,
        staged_upward_37mm: upward_counts,
        defender_hulls: captured,
        ciws_mounts,
        defenders,
        hulls,
        shells,
        intercept_shells,
        intercepts: Vec::with_capacity(MAX_INTERCEPT_VISUALS as usize),
        intercepted_scheduled: 0,
        resolved_intercepted,
        exhausted: vec![false; defender_count],
        target_next_at: vec![f64::NEG_INFINITY; defender_count],
        last_target: None,
        resolved_shells: resolved,
        retries_left: (resolved / 2).max(6),
        spawned_shells: 0,
        failed_shells: 0,
        last_landing: None,
        ground_impacts: 0,
        near_misses: 0,
        ground_spots,
        opening_started: false,
        cadence: Cadence::Idle,
        salvo_step: 0,
        scheduled_shells: 0,
        ground_left,
        ground_scheduled: 0,
        intensity,
        random,
        next_at: f64::INFINITY,
        next_real_at: f64::NEG_INFINITY,
        time: now,
        finish_at: None,
        flights: Vec::with_capacity(max_in_flight),
        max_in_flight,
        frame,
        airborne,
        airborne_anchors,
        airborne_started: false,
        background: Vec::new(),
        next_background_at: f64::INFINITY,
        background_burst_left: 0,
        voice_alert: None,
        crowd_calm_until: None,
        warning_whistle: None,
    }));
    // Every raid reports its own end condition from its first tick.
    RAID_DIAG_AT.store(now.to_bits(), Ordering::Relaxed);
    RAID_DIAG_LOGS.store(0, Ordering::Relaxed);
    SHELL_FAILURE_LOGGED.store(false, Ordering::Relaxed);
    RAID_RENDERED.store(false, Ordering::Relaxed);
    KILL_SUPPRESSION_ACTIVE.store(true, Ordering::Relaxed);
    KILL_SUPPRESSION_UNTIL.store(0, Ordering::Relaxed);
    SUPPRESSED_KILL_CUES.store(0, Ordering::Relaxed);
    LAST_KILL_LOG.store(0, Ordering::Relaxed);
    NATIVE_CIWS_ATTEMPTS.store(0, Ordering::Relaxed);
    NATIVE_CIWS_SHOTS.store(0, Ordering::Relaxed);
    NATIVE_CIWS_LOGGED.store(false, Ordering::Relaxed);
    1
}

unsafe fn defenders(target_side: f32) -> Vec<usize> {
    roster()
        .into_iter()
        .take(MAX_DEFENDERS)
        // `prepare_garrisons` has already validated the assembled design and
        // part count. Do not re-check `is_expanded` here: Shipworks ships keep
        // a negative campaign load time even though they are fully assembled.
        .filter(|&ship| {
            is_ship(ship)
                && crate::native::live_ship(ship)
                && read::<f32>(ship + offset_of!(Creature, side)) * target_side > 0.0
        })
        .collect()
}

unsafe fn center(ship: usize) -> Option<Point> {
    let position: Point = read(ship + offset_of!(Creature, bounds_center_x));
    position.iter().all(|n| n.is_finite()).then_some(position)
}

unsafe fn hull(ship: usize) -> Option<Hull> {
    let radius: f32 = read(ship + offset_of!(Creature, bounding_radius));
    let center = center(ship)?;
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    // CalculateStats (1.163, 0x14007ff93) stores the full bounding-box width and height here.
    // SAFETY: defenders() supplies a live tactical Creature on this game thread.
    let extent = |offset: usize| {
        let value: f32 = read(ship + offset);
        if value.is_finite() && value > 0.0 {
            value
        } else {
            0.0
        }
    };
    Some(Hull {
        center,
        radius,
        width: extent(CREATURE_BOUNDS_WIDTH),
        height: extent(CREATURE_BOUNDS_HEIGHT),
    })
}

/// World position and axis-aligned mesh extents of one live ship part.
unsafe fn part_world_box(part: usize) -> Option<(Point, f32, f32)> {
    if !readable_span(part, size_of::<Body>()) {
        return None;
    }
    let position = strike::part_position(part)?;
    let width = read::<f32>(part + BODY_WIDTH);
    let height = read::<f32>(part + BODY_HEIGHT);
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    Some((position, width, height))
}

/// Whether a 37 mm mount has a clear vertical barrel corridor directly above it on its own
/// ship. World `-y` is up; a blocker must lie entirely above the mount's top edge and cover the
/// mount centreline. The corridor is the barrel line (not the whole turret mesh width): upper
/// side turrets in armored recesses can still fire upward through their centerline, while a
/// belly mount under the hull is blocked by the fuel/hull body directly above it.
///
/// Trusses/hardpoints (`MDL_FERMA*`/`MDL_HARD*`) and antennas are open frames/markers, not solid
/// hull or armor, so they do not count as blockers. Native 1.163 has no firing-arc check in
/// FireGun; this geometric clearance is the documented fallback.
unsafe fn upward_mount_clear(ship: usize, mount: usize, mount_position: Point) -> bool {
    const UPWARD_CORRIDOR_HALF_WIDTH: f32 = 0.02;
    const ABOVE_TOUCH_TOLERANCE: f32 = 0.5;
    let (_, mount_height) = part_world_box(mount)
        .map(|(_, width, height)| (width, height))
        .unwrap_or((12.0, 12.0));
    let mount_top = mount_position[1] - (mount_height * 0.5).max(1.0);
    let corridor_left = mount_position[0] - UPWARD_CORRIDOR_HALF_WIDTH;
    let corridor_right = mount_position[0] + UPWARD_CORRIDOR_HALF_WIDTH;
    for part in strike::creature_parts(ship) {
        // Only plain part Bodies (class 0x0f), never the Frame (0x1f) or Creature (0x2f).
        if part == mount
            || read::<u8>(part + NODE_CODE) != 0x0f
            || read::<i32>(part + OFF_ACTIVE) == 0
            || read::<i32>(part + offset_of!(Body, logic)) == 0x38e
        {
            continue;
        }
        let oid = crate::memory::native_string(part + offset_of!(Body, oid));
        if oid
            .as_deref()
            .map(std::ffi::CStr::to_bytes)
            .is_some_and(|name| name.starts_with(b"MDL_FERMA") || name.starts_with(b"MDL_HARD"))
        {
            continue;
        }
        let health = read::<f32>(part + offset_of!(Body, health));
        if !health.is_finite() || health <= 0.0 {
            continue;
        }
        let Some((position, width, height)) = part_world_box(part) else {
            continue;
        };
        let half_width = width * 0.5;
        let left = position[0] - half_width;
        let right = position[0] + half_width;
        let bottom = position[1] + height * 0.5;
        // A mounting bracket or neighboring part that overlaps the mount body is not above it.
        if bottom > mount_top + ABOVE_TOUCH_TOLERANCE {
            continue;
        }
        if right >= corridor_left && left <= corridor_right {
            return false;
        }
    }
    true
}

/// Ensure a staged defender's 37 mm mount has a real loaded magazine before the raid starts.
/// Saved designs do not serialize the runtime weapon counters, so a freshly spawned defender can
/// start with an undefined ammo slot or an empty magazine; native `FireGuns` then silently refuses
/// to fire. Set the 37 mm ammo slot, loaded rounds and a full reserve magazine, leaving any
/// already-full state alone.
unsafe fn load_37mm_mount(gun: usize, stats: usize, ship: usize) {
    // PartStats is a modeled 0x150-byte prefix (`caliber` +0x144, `magazine_capacity` +0x148).
    // Weapon writes cover weapon_ammo (0x850), reserve (0x858), loaded (0x860), block (0x870)
    // and both latch bytes (0x874..0x876); verify full Body span and page writability before any write.
    if !readable_span(stats, size_of::<PartStats>())
        || !readable_span(gun, size_of::<Body>())
        || !writable_span(gun + WEAPON_WRITE_START, WEAPON_WRITE_BYTES)
    {
        log::warn!(
            "CCU: C-RAM skipping 37mm load on mount {gun:#x}: Body/PartStats span unreadable or weapon span unwritable"
        );
        return;
    }
    let find: unsafe extern "C" fn(*const u8) -> i32 = std::mem::transmute(FIND_AMMO_INDEX);
    let ammo_slot = find(AMMO_37_ITEM.as_ptr().cast());
    if ammo_slot <= 0 {
        log::warn!("CCU: C-RAM could not resolve ITEM_AMMO_37MM for mount {gun:#x}");
        return;
    }
    let capacity = read::<i32>(stats + offset_of!(PartStats, magazine_capacity)).clamp(1, 1000);
    let loaded_before = read::<f32>(gun + offset_of!(Body, weapon_ammo_loaded));
    let slot_before = read::<i32>(gun + offset_of!(Body, weapon_ammo));
    let reserve_before = read::<i32>(gun + offset_of!(Body, weapon_ammo_amount));
    if slot_before != ammo_slot {
        ((gun + offset_of!(Body, weapon_ammo)) as *mut i32).write_unaligned(ammo_slot);
    }
    if !loaded_before.is_finite() || loaded_before < capacity as f32 {
        ((gun + offset_of!(Body, weapon_ammo_loaded)) as *mut f32).write_unaligned(capacity as f32);
    }
    if reserve_before < capacity {
        ((gun + offset_of!(Body, weapon_ammo_amount)) as *mut i32).write_unaligned(capacity);
    }
    // A freshly spawned non-player AI gun can start latched/in its 1.5 s burst pause; clear the
    // block timer and latch so native FireGuns is immediately usable. The native rate timer
    // (+0x86c) is left untouched so FireGun still limits the shot rate.
    ((gun + BODY_WEAPON_BLOCK) as *mut f32).write_unaligned(0.0);
    ((gun + BODY_WEAPON_LATCH) as *mut u8).write_unaligned(0);
    ((gun + BODY_WEAPON_LATCH + 1) as *mut u8).write_unaligned(0);
    log::info!(
        "CCU: C-RAM loaded 37mm mount ship={ship:#x} part={gun:#x}: slot {slot_before}->{ammo_slot}, loaded {loaded_before:.1}->{:.1}, reserve {reserve_before}->{}",
        (capacity as f32).max(loaded_before).max(0.0),
        capacity.max(reserve_before),
    );
}

/// Count working, upward-capable 37 mm mounts on `ship` by walking the live ship parts (the
/// gun-group lists are not guaranteed to be populated yet at the native `Missile.seria` setup
/// seam, while the part list is). Returns their local offsets from `ship_center` when supplied
/// (staged defenders) so the visual layer can aim CIWS bursts at the incoming shell.
///
/// `world_belly_filter` enables world-Y corridor/belly rejection for staged tactical ships whose
/// transforms are live. It must be `false` for unstaged campaign ships: `Body::get_world_pos`
/// composes hull/creature rotation (arbitrary campaign map heading) while `+0x218/+0x21c` are
/// unrotated mesh AABB extents and `+0x1840` bounds center is unverified outside a scene, so a
/// world-space belly/corridor test silently drops valid mounts (audit M2). Ammo loading, when
/// requested, runs only after all mount filtering has accepted the mount (audit C2).
unsafe fn upward_37mm_guns(
    ship: usize,
    ship_center: Option<Point>,
    load_ammo: bool,
    world_belly_filter: bool,
) -> Upward37Guns {
    let mut result = Upward37Guns::default();
    if !is_ship(ship) {
        return result;
    }
    let get_stats: unsafe extern "C" fn(i32) -> usize = std::mem::transmute(super::GET_STATS);
    let hull_center = ship_center.or_else(|| center(ship));
    for gun in strike::creature_parts(ship) {
        // Only plain working part Bodies (0x0f), never the Frame (0x1f) / Creature (0x2f).
        if read::<u8>(gun + NODE_CODE) != 0x0f
            || !readable_span(gun, size_of::<Body>())
            || read::<i32>(gun + OFF_ACTIVE) == 0
        {
            continue;
        }
        let health: f32 = read(gun + offset_of!(Body, health));
        if !health.is_finite() || health <= 0.0 {
            continue;
        }
        let stats = get_stats(read::<i32>(gun + offset_of!(Body, part_index)));
        // Modeled PartStats prefix (0x150 bytes) covers both caliber (+0x144) and magazine (+0x148).
        if !crate::native::plausible(stats) || !readable_span(stats, size_of::<PartStats>()) {
            continue;
        }
        let caliber = read::<i32>(stats + offset_of!(PartStats, caliber));
        let oid = crate::memory::native_string(gun + offset_of!(Body, oid));
        let stock_oid = oid
            .as_deref()
            .map(std::ffi::CStr::to_bytes)
            .is_some_and(|name| name == STOCK_37MM_OID);
        if caliber != CALIBER_37_MM && !stock_oid {
            continue;
        }
        if world_belly_filter {
            let Some(position) = strike::part_position(gun) else {
                log::info!(
                    "CCU: C-RAM ignoring 37mm part {gun:#x} on ship {ship:#x}: world position unavailable"
                );
                continue;
            };
            let clear = upward_mount_clear(ship, gun, position);
            if !clear {
                // Upper side turrets can sit in armored recesses where a wide/AABB blocker check
                // grazes the overhang; a mount in the lower half with a blocker above is a belly
                // mount and stays excluded.
                let is_belly = hull_center.is_some_and(|center| position[1] >= center[1] - 1.0);
                if is_belly {
                    log::info!(
                        "CCU: C-RAM rejecting belly 37mm part {gun:#x} on ship {ship:#x} at ({:.1},{:.1}), hull center {:?}",
                        position[0],
                        position[1],
                        hull_center,
                    );
                    continue;
                }
                log::info!(
                    "CCU: C-RAM keeping upper 37mm part {gun:#x} on ship {ship:#x} at ({:.1},{:.1}) despite recess overlap",
                    position[0],
                    position[1],
                );
            }
        }
        if load_ammo {
            load_37mm_mount(gun, stats, ship);
        }
        result.count = result.count.saturating_add(1);
        result.mounts.push(CiwsMountRef { ship, part: gun });
    }
    result
}

/// Advance the raid on the native `Battle_InitPlayerRoster` call seam. Returns 0 when the
/// barrage is over and native teardown may run.
fn wrap_pi(angle: f32) -> f32 {
    let mut value = angle % std::f32::consts::TAU;
    if value > std::f32::consts::PI {
        value -= std::f32::consts::TAU;
    } else if value < -std::f32::consts::PI {
        value += std::f32::consts::TAU;
    }
    value
}

/// The game's barrel-angle convention: the command is `-atan2(-dx, -dy) - pi`,
/// which makes the barrel forward vector `(dx, dy) / |d|`.
fn gun_angle(dx: f32, dy: f32) -> f32 {
    wrap_pi(-((-dx).atan2(-dy)) - std::f32::consts::PI)
}

/// One native `Part_HandleCommand` record. Layout from `UpdateShipsAndMapFrame`:
/// code at +0, angle at +4, count at +0xC.
#[repr(C)]
struct GunCommand {
    code: i32,
    value: f32,
    _padding: i32,
    count: i32,
}

/// Revalidate one staged native 37 mm mount and return its current world position.
unsafe fn live_ciws_mount(action: &NativeCiwsAction) -> Option<Point> {
    let ship = action.ship;
    let part = action.part;
    if !is_ship(ship)
        || !crate::native::live_ship(ship)
        || !crate::native::plausible(part)
        || !readable_span(part, size_of::<Body>())
        || read::<usize>(part + NODE_OWNER) != ship
        || read::<i32>(part + OFF_ACTIVE) == 0
    {
        return None;
    }
    let health = read::<f32>(part + offset_of!(Body, health));
    if !health.is_finite() || health <= 0.0 {
        return None;
    }
    strike::part_position(part)
}

/// Turn one native 37 mm turret toward the airburst point with servo command 200, then (once
/// aligned in the burst window) call the native `FireGuns` gate so the game spawns its own 37 mm
/// shell, tracer, muzzle flash and sound.
unsafe fn native_ciws_action(action: &NativeCiwsAction) {
    let Some(gun_position) = live_ciws_mount(action) else {
        return;
    };
    let (dx, dy) = if action.idle_aim_up {
        (0.0, -100.0)
    } else {
        (
            action.target[0] - gun_position[0],
            action.target[1] - gun_position[1],
        )
    };
    let distance = dx.hypot(dy);
    if !distance.is_finite() || distance < 1.0 {
        return;
    }
    // Enemy defenders normally have no target link; if one exists the native servo applies
    // center-ray parallax, so send the center-ray angle in that case.
    let center: [f32; 2] = read(action.ship + offset_of!(Creature, bounds_center_x));
    let has_link_target = !action.idle_aim_up
        && (rd::<usize>(action.ship + 0xb00).unwrap_or(0) != 0
            || rd::<usize>(action.ship + 0xb18).unwrap_or(0) != 0);
    let (command_angle, gun_desired) =
        if has_link_target && center.iter().all(|value| value.is_finite()) {
            (
                gun_angle(action.target[0] - center[0], action.target[1] - center[1]),
                gun_angle(dx, dy),
            )
        } else {
            let angle = gun_angle(dx, dy);
            (angle, angle)
        };
    if !command_angle.is_finite() || !gun_desired.is_finite() {
        return;
    }
    let part_command: unsafe extern "win64" fn(usize, usize) -> u8 =
        std::mem::transmute(PART_HANDLE_COMMAND);
    let mut command = GunCommand {
        code: 200,
        value: command_angle,
        _padding: 0,
        count: 999_999,
    };
    let _ = part_command(action.part, &mut command as *mut GunCommand as usize);
    if !action.fire {
        return;
    }
    let current_angle: f32 = read(action.part + BODY_ANGLE);
    if !current_angle.is_finite() || wrap_pi(current_angle - gun_desired).abs() > 0.18 {
        return;
    }
    // Non-player guns use +0x870/+0x874 as the 3 s fire / 1.5 s pause burst latch. Our C-RAM
    // calls FireGuns directly and wants continuous defensive fire, so clear that burst pause
    // before each native fire gate while keeping the native +0x86c shot-rate timer intact.
    // SAFETY: live_ciws_mount validated `part` is a live Body on `ship` owned by the raid; verify
    // page writability of the block/latch bytes immediately before writing.
    if !writable_span(action.part + WEAPON_WRITE_START, WEAPON_WRITE_BYTES) {
        return;
    }
    ((action.part + BODY_WEAPON_BLOCK) as *mut f32).write_unaligned(0.0);
    ((action.part + BODY_WEAPON_LATCH) as *mut u8).write_unaligned(0);
    ((action.part + BODY_WEAPON_LATCH + 1) as *mut u8).write_unaligned(0);
    let fire: unsafe extern "win64" fn(usize) -> u8 = std::mem::transmute(FIRE_GUNS);
    let attempts = NATIVE_CIWS_ATTEMPTS.fetch_add(1, Ordering::Relaxed) + 1;
    let fired = fire(action.part) != 0;
    if fired {
        let shot = NATIVE_CIWS_SHOTS.fetch_add(1, Ordering::Relaxed);
        crate::sound::shelling_ciws_shot(shot.wrapping_add(action.part as u32));
    }
    if !NATIVE_CIWS_LOGGED.swap(true, Ordering::Relaxed) {
        let loaded: f32 = rd::<f32>(action.part + BODY_WEAPON_LOADED).unwrap_or(f32::NAN);
        let timer: f32 = rd::<f32>(action.part + BODY_WEAPON_TIMER).unwrap_or(f32::NAN);
        let block: f32 = rd::<f32>(action.part + BODY_WEAPON_BLOCK).unwrap_or(f32::NAN);
        let power: f32 = rd::<f32>(action.part + BODY_WEAPON_POWER).unwrap_or(f32::NAN);
        log::info!(
            "CCU: native C-RAM FireGuns ship={:#x} part={:#x} attempt={} fired={} angle={current_angle:.3} desired={gun_desired:.3} loaded={loaded:.1} rate={timer:.3} block={block:.3} power={power:.2} link_target={has_link_target}",
            action.ship,
            action.part,
            attempts,
            fired,
        );
    }
}

unsafe extern "C" fn tick() -> u8 {
    match catch_unwind(AssertUnwindSafe(|| unsafe { tick_inner() })) {
        Ok(result) => result,
        Err(_) => {
            reset_raid_state_after_panic("raid tick");
            // Native branches on AL at 0x1402c5059: 0 falls through to native scene progression
            // instead of the raid's "keep waiting" epilogue jump.
            0
        }
    }
}

unsafe fn tick_inner() -> u8 {
    let active = RAID.lock().ok().and_then(|state| match &*state {
        State::Active(raid) => Some(raid.airborne_started),
        _ => None,
    });
    let Some(airborne_started) = active else {
        let stock: unsafe extern "C" fn() -> u8 = std::mem::transmute(BATTLE_INIT_PLAYER_ROSTER);
        return stock();
    };
    let now = read::<f64>(CLOCK);
    if !now.is_finite() {
        return 1;
    }
    if !airborne_started && RAID_RENDERED.load(Ordering::Acquire) {
        if let Ok(mut state) = RAID.lock() {
            if let State::Active(raid) = &mut *state {
                if raid.airborne && !raid.airborne_started {
                    airborne::start(&raid.airborne_anchors, raid.volume.seed);
                    raid.airborne_started = true;
                }
            }
        }
    }
    // v0.3.39 diagnostics: a raid that scheduled every round and then never ended leaves no trace,
    // so report the end condition while a raid is live.
    let since = now - f64::from_bits(RAID_DIAG_AT.load(Ordering::Relaxed));
    if since >= RAID_DIAG_SECONDS && RAID_DIAG_LOGS.load(Ordering::Relaxed) < RAID_DIAG_MAX {
        RAID_DIAG_AT.store(now.to_bits(), Ordering::Relaxed);
        RAID_DIAG_LOGS.store(
            RAID_DIAG_LOGS.load(Ordering::Relaxed) + 1,
            Ordering::Relaxed,
        );
        if let Ok(state) = RAID.lock() {
            if let State::Active(raid) = &*state {
                log::info!(
                    "CCU: shelling raid state: now={now:.2} real_left={} ground_left={} flights={} last_landing={:?} finish_at={:?} spawned={} failed={}",
                    raid.real_shells_left(),
                    raid.ground_left,
                    raid.flights.len(),
                    raid.last_landing,
                    raid.finish_at,
                    raid.spawned_shells,
                    raid.failed_shells,
                );
            }
        }
    }
    if barrage_tick(now) == 0 {
        airborne::stop();
        log_defender_roster("after the barrage, before native return");
        return 0;
    }
    1
}

/// Drop the stock kill confirmation before it enters the audio queue.
///
/// Native 0x1b cues come from `Body_DieExplode` and five `ShipStatusCheck` branches
/// (low thrust, no fuel, no power, critical parts). The confirmation is a response to
/// the shelled garrison dying, so it is wrong for the spectator raid. Suppression ends
/// a few seconds after the native return so status checks during teardown stay quiet.
unsafe extern "C" fn suppress_kill_radio(code: i32) {
    let _ = catch_unwind(AssertUnwindSafe(|| suppress_kill_radio_inner(code)));
}

unsafe fn suppress_kill_radio_inner(code: i32) {
    let now = read::<f64>(CLOCK);
    if code == KILL_CONFIRMATION && kill_radio_suppressed(now) {
        let count = SUPPRESSED_KILL_CUES.fetch_add(1, Ordering::Relaxed) + 1;
        let last = f64::from_bits(LAST_KILL_LOG.load(Ordering::Relaxed));
        // Status checks run every AI tick; log at most once per second but count them all.
        if count == 1 || now - last >= 1.0 {
            LAST_KILL_LOG.store(now.to_bits(), Ordering::Relaxed);
            log::info!(
                "CCU: shelling suppressed native kill confirmation during {} ({count} so far)",
                kill_radio_phase()
            );
        }
        return;
    }
    let queue: unsafe extern "C" fn(i32) = std::mem::transmute(QUEUE_RADIO);
    queue(code);
}

fn kill_radio_suppressed(now: f64) -> bool {
    KILL_SUPPRESSION_ACTIVE.load(Ordering::Relaxed)
        || now < f64::from_bits(KILL_SUPPRESSION_UNTIL.load(Ordering::Relaxed))
}

fn kill_radio_phase() -> &'static str {
    RAID.try_lock()
        .map_or("raid teardown", |state| match &*state {
            State::Active(_) => "the barrage",
            _ => "raid teardown",
        })
}

/// Record every roster entry, including inactive ships that the barrage skipped.
unsafe fn log_defender_roster(phase: &str) {
    let ships = roster();
    log::info!(
        "CCU: shelling roster {phase}: {} linked creatures",
        ships.len()
    );
    for ship in ships.into_iter().filter(|&ship| is_ship(ship)) {
        let id = read::<i64>(ship + offset_of!(Node, id));
        let active = read::<i32>(ship + OFF_ACTIVE);
        let state = read::<i32>(ship + OFF_STATE);
        let parts = ship_health_summary(ship).map_or_else(
            || "parts unavailable".to_owned(),
            |(parts, damaged, hp, max)| {
                format!("{parts} parts, {damaged} damaged, {hp:.0}/{max:.0} HP")
            },
        );
        log::info!(
            "CCU: shelling defender {id} at {ship:#x}: active={active}, state={state}, {parts}"
        );
    }
}

/// Run the barrage: spawn the real shells on their cadence and play the cosmetic ground rounds.
///
/// Returns 0 once every shell has landed and the scene has settled.
unsafe fn barrage_tick(now: f64) -> u8 {
    let Ok(mut state) = RAID.lock() else {
        return 1;
    };
    let State::Active(raid) = &mut *state else {
        return 0;
    };
    raid.time = now;
    let mut voice_start = None;
    let mut voice_cut = false;
    if let Some(alert) = raid.voice_alert.as_mut() {
        if !alert.started && now >= alert.play_at {
            if now < alert.end_at {
                alert.started = true;
                voice_start = Some(alert.variant);
            } else {
                voice_cut = true;
            }
        } else if alert.started && now >= alert.end_at {
            voice_cut = true;
        }
    }
    if voice_cut {
        raid.voice_alert = None;
    }
    let mut stop_crowd = false;
    if raid.crowd_calm_until.is_some_and(|until| now >= until) {
        raid.crowd_calm_until = None;
        stop_crowd = true;
    }
    let mut warning_whistle_play = None;
    if let Some((at, variant)) = raid.warning_whistle {
        if now >= at {
            raid.warning_whistle = None;
            warning_whistle_play = Some(variant);
        }
    }
    if raid.airborne {
        let missed = airborne::tick(now);
        for ship in missed {
            let Some(index) = raid.defenders.iter().position(|&defender| defender == ship) else {
                continue;
            };
            if raid.retries_left > 0
                && !raid.exhausted[index]
                && is_ship(ship)
                && crate::native::live_ship(ship)
            {
                raid.shells[index] = raid.shells[index].saturating_add(1);
                raid.retries_left -= 1;
                log::info!(
                    "CCU: airborne shell missed defender {index}; refunding a round ({} retries left)",
                    raid.retries_left
                );
            }
        }
        tick_background_shells(raid, now);
    }
    if let Some(finish) = raid.finish_at {
        if stop_crowd {
            sound::stop_shelling_crowd_calm();
        }
        if let Some(variant) = warning_whistle_play {
            log::info!("CCU: shelling barrage started");
            sound::shelling_incoming_whistle(variant, sound::WARNING_WHISTLE_VOLUME);
        }
        if let Some(variant) = voice_start {
            sound::set_voice_ducking(true);
            // SAFETY: the native raid scene is live on its game thread.
            sound::shelling_voice_alert(variant);
        }
        if voice_cut {
            sound::cut_off_shelling_voice_alert();
            sound::set_voice_ducking(false);
        }
        return u8::from(now < finish);
    }
    let play_wind = !raid.opening_started;
    let mut crowd_calm_seconds = None;
    if play_wind {
        raid.opening_started = true;
        // One cosmetic ranging round arrives before the barrage. It waits above
        // the viewport while the selected whistle plays, then descends at the
        // standard shell speed and lands just before the cue ends.
        let variant = raid.roll() as usize % sound::INCOMING_WHISTLE_VARIANTS;
        let cue = raid.roll();
        let voice_alert = if !raid.airborne && (raid.roll() % 100) < VOICE_ALERT_CHANCE_PERCENT {
            Some((0usize, VOICE_ALERT_PLAY_SECONDS))
        } else {
            None
        };
        let prep_delay = if voice_alert.is_some() {
            PRE_STRIKE_DELAY_SECONDS
        } else {
            0.0
        };
        let whistle_start_at = now + prep_delay;
        let impact_at = whistle_start_at
            + (sound::incoming_whistle_seconds(variant) - WARNING_IMPACT_LEAD_SECONDS);
        raid.warning_whistle = Some((whistle_start_at, variant));
        if prep_delay > 0.0 {
            // The crowd starts with the 2 s lead-in and keeps playing under the
            // whistle and scream until the first shell hits.
            raid.crowd_calm_until = Some(impact_at);
            crowd_calm_seconds = Some(impact_at - now);
        }
        if let Some((point, near_miss)) = raid.ground_spots.take(false, cue) {
            let depth = Depth::Near;
            let point = raid
                .frame
                .as_ref()
                .map_or(point, |frame| frame.depth_point(point, depth, &raid.hulls));
            let descent = descent_seconds(sky_top(point), point, raid.incoming_direction);
            raid.flights.push(Flight {
                near_miss,
                opening: true,
                depth,
                point,
                // Same descent speed as every other shell; the round waits above
                // the viewport while the whistle plays.
                fired_at: impact_at - descent,
                lands_at: impact_at,
                cue,
            });
            if let Some((variant, lead)) = voice_alert {
                raid.voice_alert = Some(VoiceAlert {
                    variant,
                    play_at: impact_at - lead,
                    end_at: impact_at,
                    started: false,
                });
            }
        }
        raid.next_at = impact_at;
        if raid.airborne {
            // Same opening rule as the ground/real barrage: the whistling warning
            // round lands first, then the backdrop barrage follows.
            raid.next_background_at = impact_at;
        }
    }
    let mut landed = [None; MAX_IN_FLIGHT];
    let mut slots = landed.iter_mut();
    raid.flights.retain_mut(|flight| {
        if now < flight.lands_at {
            return true;
        }
        if let Some(slot) = slots.next() {
            *slot = Some(*flight);
        }
        false
    });
    let mut landed_intercepts = Vec::new();
    raid.intercepts.retain_mut(|flight| {
        if now < flight.lands_at {
            return true;
        }
        landed_intercepts.push(*flight);
        false
    });
    let mut whistle_depth = None;
    if now >= raid.next_at && raid.flights.len() < raid.max_in_flight {
        whistle_depth = schedule_round(raid, now);
    }
    if raid.real_shells_left() == 0
        && raid.ground_left == 0
        && raid.flights.is_empty()
        && raid.intercepts.is_empty()
        && raid
            .last_landing
            .is_none_or(|landing| now >= landing + SHELL_SETTLE_SECONDS)
    {
        raid.finish_at = Some(now + AFTERMATH_SECONDS);
    }
    let intensity = raid.intensity;
    for flight in landed.iter().flatten() {
        raid.ground_impacts += 1;
        raid.near_misses += u32::from(flight.near_miss);
    }
    let mut native_ciws_actions: Vec<NativeCiwsAction> = Vec::new();
    for flight in &raid.intercepts {
        if now < flight.fired_at || now >= flight.lands_at {
            continue;
        }
        let fire = now >= flight.burst_start;
        for mount in &flight.mounts[..flight.mount_count.min(flight.mounts.len())] {
            if mount.part == 0 || mount.ship == 0 {
                continue;
            }
            if native_ciws_actions
                .iter()
                .any(|existing| existing.part == mount.part)
            {
                continue;
            }
            let total = (flight.lands_at - flight.fired_at).max(0.001);
            let fraction = ((now - flight.fired_at) / total).clamp(0.0, 1.0) as f32;
            let progress = fraction * (0.75 + 0.25 * fraction);
            let shell_point = [
                flight.origin[0] + (flight.target[0] - flight.origin[0]) * progress,
                flight.origin[1] + (flight.target[1] - flight.origin[1]) * progress,
            ];
            native_ciws_actions.push(NativeCiwsAction {
                ship: mount.ship,
                part: mount.part,
                target: shell_point,
                fire,
                idle_aim_up: false,
            });
        }
    }
    // Keep every unassigned 37 mm mount pointed skyward between interceptions so the slow
    // native servo is already near the intercept bearing when a round is scheduled.
    for mounts in &raid.ciws_mounts {
        for mount in mounts {
            if mount.part == 0
                || mount.ship == 0
                || native_ciws_actions
                    .iter()
                    .any(|existing| existing.part == mount.part)
            {
                continue;
            }
            native_ciws_actions.push(NativeCiwsAction {
                ship: mount.ship,
                part: mount.part,
                target: [0.0, 0.0],
                fire: false,
                idle_aim_up: true,
            });
        }
    }
    drop(state);

    for action in &native_ciws_actions {
        native_ciws_action(action);
    }

    if let Some(seconds) = crowd_calm_seconds {
        // SAFETY: the native raid scene is live on its game thread; the calm
        // crowd plays from the lead-in through to the first impact.
        sound::shelling_crowd_calm(seconds);
    }
    if stop_crowd {
        sound::stop_shelling_crowd_calm();
    }
    if let Some(variant) = voice_start {
        sound::set_voice_ducking(true);
        // SAFETY: the native raid scene is live on its game thread; the enemy
        // crew is reacting to the incoming leading round.
        sound::shelling_voice_alert(variant);
    }
    if voice_cut {
        // The leading round is landing this tick; cut the radio line abruptly
        // under the explosion instead of letting it finish.
        sound::cut_off_shelling_voice_alert();
        sound::set_voice_ducking(false);
    }
    if let Some(variant) = warning_whistle_play {
        // SAFETY: the native raid scene is live on its game thread. Sound uses the GUI
        // root; the whistle is timed to the warning round's flight so both end together.
        log::info!("CCU: shelling barrage started");
        sound::shelling_incoming_whistle(variant, sound::WARNING_WHISTLE_VOLUME);
    }
    if play_wind {
        sound::shelling_wind();
    }
    if let Some((variant, depth)) = whistle_depth {
        // SAFETY: the native raid scene is live on its game thread. The cue is
        // timed to this shell's delayed landing and follows its depth.
        sound::shelling_incoming_whistle(variant, depth.whistle_volume());
    }
    for flight in landed.into_iter().flatten() {
        if flight.point.iter().all(|coordinate| coordinate.is_finite()) {
            presentation::impact(
                flight.point,
                true,
                intensity,
                flight.cue,
                flight.opening,
                flight.depth,
            );
        }
    }
    for flight in landed_intercepts {
        if flight
            .target
            .iter()
            .all(|coordinate| coordinate.is_finite())
        {
            // Purely visual mid-air burst: FX + audio only, no hull damage.
            presentation::airburst(flight.target, intensity, flight.cue, flight.depth);
        }
    }
    1
}

/// Spawn and expire the airborne raid's non-interactive pass-down backdrop shells. Each shell gets
/// a fresh random screen lane, depth, speed and slight lateral drift; bursts are stochastic, and
/// nothing targets terrain or triggers an impact.
fn tick_background_shells(raid: &mut Raid, now: f64) {
    raid.background.retain(|shell| now < shell.lands_at);
    if raid.real_shells_left() == 0 && raid.ground_left == 0 {
        return;
    }
    let Some([left, right, top, bottom]) = presentation::view_bounds_world() else {
        return;
    };
    if !(right > left && bottom > top) {
        return;
    }
    // Every backdrop shell follows the barrage's one attack angle and speed; only its screen
    // position, above/below overshoot and visual depth vary.
    let [offset_x, offset_y] = approach_offset(raid.incoming_direction);
    if offset_y >= 0.0 {
        return;
    }
    let slope = offset_x / offset_y;
    let scale = barrel_scale(raid.barrels);
    let max_background = (4.0 + 32.0 * scale).round() as usize;
    let idle_gap_multiplier = f64::from(2.2 - 1.2 * scale);
    let burst_limit = raid.barrels.clamp(1, 6);
    while now >= raid.next_background_at && raid.background.len() < max_background {
        let perspective_roll = raid.sample() as f32;
        let perspective = 0.35 + 1.45 * perspective_roll.powf(1.8);
        let x_fraction = -0.05 + 1.10 * (raid.sample() as f32);
        let x_at_top = left + (right - left) * x_fraction;
        let drop = bottom - top;
        let start_rise = 80.0 + 240.0 * (raid.sample() as f32) + drop * 0.04;
        let end_fall = 60.0 + 240.0 * (raid.sample() as f32) + drop * 0.04;
        let y_start = top - start_rise;
        let y_end = bottom + end_fall;
        let x_start = x_at_top + slope * (y_start - top);
        let x_end = x_at_top + slope * (y_end - top);
        let path_length = f64::from((x_end - x_start).hypot(y_end - y_start));
        let fired_at = now;
        let lands_at = now + (path_length / SHELL_MAX_SPEED).max(0.01);
        raid.background.push(presentation::BackgroundShell {
            from: [x_start, y_start],
            to: [x_end, y_end],
            fired_at,
            lands_at,
            perspective,
        });
        if raid.background_burst_left > 0 {
            raid.background_burst_left -= 1;
            raid.next_background_at = now + 0.015 + 0.030 * (raid.sample());
        } else if burst_limit > 1 && raid.sample() < 0.20 {
            let burst = (2 + (raid.roll() % 5)).min(burst_limit);
            raid.background_burst_left = burst.saturating_sub(1);
            raid.next_background_at = now + 0.018 + 0.030 * (raid.sample());
        } else {
            raid.next_background_at = now + (0.05 + 0.11 * raid.sample()) * idle_gap_multiplier;
        }
    }
}

/// Schedule the next round of the barrage: a real shell or a cosmetic ground miss.
/// Returns the whistle variant and round depth when it also starts an incoming whistle.
unsafe fn schedule_round(raid: &mut Raid, now: f64) -> Option<(usize, Depth)> {
    let real_left = raid.real_shells_left();
    let ground_left = raid.ground_left;
    if real_left == 0 && ground_left == 0 {
        return None;
    }
    let ranging = raid.ground_scheduled < RANGING_GROUND_ROUNDS && ground_left > 0;
    // Real shells keep their share of the cadence whatever the cosmetic budget is, and they never
    // follow each other closer than the spacing below.
    let real_chance = if ranging || ground_left == 0 || now < raid.next_real_at {
        f64::from(real_left != 0 && now >= raid.next_real_at)
    } else {
        f64::from(real_left) / f64::from(real_left + ground_left)
    };
    raid.scheduled_shells += 1;
    let whistle = raid
        .scheduled_shells
        .is_multiple_of(WHISTLE_EVERY_NTH_SHELL);
    let whistle_variant = whistle.then(|| raid.roll() as usize % sound::INCOMING_WHISTLE_VARIANTS);
    if raid.sample() < real_chance {
        let hits_left: u32 = raid.shells.iter().copied().fold(0u32, u32::saturating_add);
        let intercepts_left: u32 = raid
            .intercept_shells
            .iter()
            .copied()
            .fold(0u32, u32::saturating_add);
        let total = hits_left.saturating_add(intercepts_left);
        let choose_intercept = intercepts_left > 0
            && (hits_left == 0
                || u64::from(raid.roll()) % u64::from(total.max(1)) < u64::from(intercepts_left));
        if choose_intercept && schedule_intercept_shell(raid, now) {
            let gap =
                (6.0 / (f64::from(real_left) + 6.0)).clamp(REAL_SHELL_GAP_MIN, REAL_SHELL_GAP_MAX);
            let real_gap_scale = f64::from(1.6 - 0.85 * barrel_scale(raid.barrels));
            let gap =
                (gap * real_gap_scale).clamp(REAL_SHELL_GAP_SCALED_MIN, REAL_SHELL_GAP_SCALED_MAX);
            raid.next_real_at = now + gap * (0.8 + 0.4 * raid.sample());
            let depth = Depth::Near;
            raid.space_next_launch(now);
            return whistle_variant.map(|variant| (variant, depth));
        }
        match spawn_real_shell(raid, now) {
            RealShellSpawn::Spawned => {
                // Space the real shells out: a few shells land far apart, a heavy barrage tightens up.
                let gap = (6.0 / (f64::from(real_left) + 6.0))
                    .clamp(REAL_SHELL_GAP_MIN, REAL_SHELL_GAP_MAX);
                let real_gap_scale = f64::from(1.6 - 0.85 * barrel_scale(raid.barrels));
                let gap = (gap * real_gap_scale)
                    .clamp(REAL_SHELL_GAP_SCALED_MIN, REAL_SHELL_GAP_SCALED_MAX);
                raid.next_real_at = now + gap * (0.8 + 0.4 * raid.sample());
                // A real shell is drawn and detonated by the game; only its whistle is ours.
                let depth = Depth::Near;
                raid.space_next_launch(now);
                return whistle_variant.map(|variant| (variant, depth));
            }
            RealShellSpawn::Deferred => {
                // Wait one cadence beat for a target to clear its reflection boundary.
                raid.space_next_launch(now);
                return None;
            }
            RealShellSpawn::GroundFallback => {}
        }
    }
    if ground_left == 0 {
        raid.space_next_launch(now);
        return None;
    }
    let prefer_near = !ranging && !raid.ground_left.is_multiple_of(WIDE_MISS_INTERVAL);
    raid.ground_left -= 1;
    raid.ground_scheduled += 1;
    let spot_roll = raid.roll();
    let Some((point, near_miss)) = raid.ground_spots.take(prefer_near, spot_roll) else {
        raid.space_next_launch(now);
        return None;
    };
    let depth = Depth::from_roll(raid.roll());
    let hulls = &raid.hulls;
    let point = raid
        .frame
        .as_ref()
        .map_or(point, |frame| frame.depth_point(point, depth, hulls));
    // At the engine's shell speed ceiling, like the real shells. A whistling
    // round keeps that descent but lands when its selected cue ends, so it
    // waits above the viewport until the last stretch.
    let descent = descent_seconds(sky_top(point), point, raid.incoming_direction);
    let (fired_at, lands_at) = if let Some(variant) = whistle_variant {
        let lands_at = now + sound::incoming_whistle_seconds(variant);
        (lands_at - descent, lands_at)
    } else {
        (
            now,
            now + descent + (raid.sample() - 0.5) * FLIGHT_JITTER_SECONDS,
        )
    };
    let cue = raid.roll();
    raid.flights.push(Flight {
        near_miss,
        opening: false,
        depth,
        point,
        fired_at,
        lands_at,
        cue,
    });
    raid.space_next_launch(now);
    whistle_variant.map(|variant| (variant, depth))
}

/// Schedule one intercepted round: a descending cosmetic 180 mm tracer toward an airburst point
/// above a defender, plus 1-2 native upward 37 mm mounts that will aim and fire at it.
/// Returns false when no live target or mount remains (the caller falls back to normal rounds).
unsafe fn schedule_intercept_shell(raid: &mut Raid, now: f64) -> bool {
    let mut total = 0_u64;
    let mut candidates = [(0usize, 0u64); MAX_DEFENDERS];
    let mut count = 0usize;
    for (index, &ship) in raid.defenders.iter().enumerate() {
        let weight = u64::from(raid.intercept_shells[index]);
        if weight == 0 {
            continue;
        }
        if !is_ship(ship) || !crate::native::live_ship(ship) {
            raid.intercept_shells[index] = 0;
            continue;
        }
        total += weight;
        if count < candidates.len() {
            candidates[count] = (index, weight);
            count += 1;
        }
    }
    if total == 0 || count == 0 {
        return false;
    }
    let mut pick = u64::from(raid.roll()) % total;
    let mut index = candidates[count - 1].0;
    for &(candidate, weight) in &candidates[..count] {
        if pick < weight {
            index = candidate;
            break;
        }
        pick -= weight;
    }
    let ship = raid.defenders[index];
    let Some(ship_hull) = hull(ship).or_else(|| raid.defender_hulls.get(index).copied().flatten())
    else {
        raid.intercept_shells[index] = 0;
        return false;
    };
    let half_height = (ship_hull.height * 0.5).max(20.0);
    let rise = AIRBURST_RISE_MIN + raid.sample() as f32 * (AIRBURST_RISE_MAX - AIRBURST_RISE_MIN);
    let [offset_x, offset_y] = approach_offset(raid.incoming_direction);
    if offset_y >= 0.0 || !offset_y.is_finite() {
        return false;
    }
    let slope = offset_x / -offset_y;
    let mut vertical = half_height + rise;
    let mut target_y = ship_hull.center[1] - vertical;
    if let Some(bounds) = presentation::view_bounds_world() {
        let top_limit = bounds[2] + 120.0;
        if target_y < top_limit {
            target_y = top_limit;
            vertical = (ship_hull.center[1] - target_y).max(half_height + 120.0);
        }
    }
    let lateral = (raid.sample() as f32 - 0.5) * ship_hull.width.max(20.0) * 0.25;
    let target = [ship_hull.center[0] + slope * vertical + lateral, target_y];
    if !target.iter().all(|value| value.is_finite()) {
        raid.intercept_shells[index] = 0;
        return false;
    }
    let Some((origin, flight)) = launch_geometry(target, offset_x, offset_y, 0.0) else {
        raid.intercept_shells[index] = 0;
        return false;
    };
    // Give the native turret servo time to turn, track the incoming shell and fire before the
    // airburst point.
    let flight = flight.max(1.05);
    let mut mounts = [CiwsMountRef::default(); 2];
    let mut mount_count = 0usize;
    // Panicking crews fire both available mounts.
    let want = 2;
    let mut owners = Vec::with_capacity(MAX_DEFENDERS);
    owners.push(index);
    for other in 0..raid.ciws_mounts.len().min(MAX_DEFENDERS) {
        if other != index && !raid.ciws_mounts[other].is_empty() {
            owners.push(other);
        }
    }
    for owner in owners {
        if mount_count >= want {
            break;
        }
        let options = raid.ciws_mounts.get(owner).cloned().unwrap_or_default();
        if options.is_empty() {
            continue;
        }
        let start = raid.roll() as usize % options.len();
        for step in 0..options.len() {
            if mount_count >= want {
                break;
            }
            let mount = options[(start + step) % options.len()];
            if mount.part != 0 && mount.ship != 0 {
                mounts[mount_count] = mount;
                mount_count += 1;
            }
        }
    }
    let lead = (CIWS_LEAD_MIN + (CIWS_LEAD_MAX - CIWS_LEAD_MIN) * raid.sample())
        .min((flight - 0.05).max(0.10));
    let burst_start = now + flight - lead;
    let cue = raid.roll();
    raid.intercept_shells[index] -= 1;
    raid.intercepted_scheduled += 1;
    raid.last_landing = Some(now + flight);
    raid.intercepts.push(InterceptFlight {
        origin,
        target,
        fired_at: now,
        lands_at: now + flight,
        burst_start,
        depth: Depth::Near,
        cue,
        mounts,
        mount_count,
    });
    true
}

/// World y just above the framed viewport for a shell aimed at `target`.
///
/// Before the first battle draw there is no captured top edge, so a fixed rise well above the
/// frame is used; it is always off screen.
fn sky_top(target: Point) -> f32 {
    presentation::sky_entry_y()
        .filter(|&top| top < target[1] - 200.0)
        .unwrap_or(target[1] - SHELL_FALLBACK_RISE)
}

/// Longest possible descent: the path from the frame top to `target`, at the engine's shell
/// speed ceiling. Both real shells and cosmetic tracers use this, so they read at one speed.
fn descent_seconds(top: f32, target: Point, direction: f32) -> f64 {
    let rise = (target[1] - top).max(1.0);
    let [offset_x, offset_y] = approach_offset(direction);
    let drift = if offset_y < 0.0 {
        offset_x * (rise / -offset_y)
    } else {
        0.0
    };
    let path = (drift * drift + rise * rise).sqrt();
    (f64::from(path) / SHELL_MAX_SPEED).clamp(FLIGHT_SECONDS_MIN, FLIGHT_SECONDS_MAX)
}

#[derive(Clone, Copy)]
enum RealShellSpawn {
    Spawned,
    GroundFallback,
    Deferred,
}

/// Launch origin above the framed viewport and flight time along the barrage's approach line.
unsafe fn launch_geometry(
    aim: Point,
    offset_x: f32,
    offset_y: f32,
    sideways: f32,
) -> Option<(Point, f64)> {
    let top = sky_top(aim);
    let rise = aim[1] - top;
    let origin = [aim[0] + offset_x * (rise / -offset_y) + sideways, top];
    let path = f64::from((aim[0] - origin[0]).hypot(aim[1] - origin[1]));
    let flight = (path / SHELL_MAX_SPEED).clamp(FLIGHT_SECONDS_MIN, FLIGHT_SECONDS_MAX);
    (origin.iter().all(|value| value.is_finite()) && flight.is_finite()).then_some((origin, flight))
}

/// Spawn one real 180 mm shell at a weighted-random live defender that still has shells to take.
///
/// The aim point is a live module of that ship, biased toward the inner hull for airborne targets
/// and offset by a fraction of the module's radius. The shell is fired unguided from above the
/// frame along the barrage's approach direction; airborne targets use a two-step quadratic
/// interception solve and defer a slot whose predicted path reflects off a boundary.
unsafe fn spawn_real_shell(raid: &mut Raid, now: f64) -> RealShellSpawn {
    let [offset_x, offset_y] = approach_offset(raid.incoming_direction);
    if offset_y >= 0.0 {
        return RealShellSpawn::GroundFallback;
    }
    let mut rejected: Vec<usize> = Vec::new();
    loop {
        let Some(index) = next_target_excluding(raid, now, &rejected) else {
            if rejected.is_empty() {
                // Nothing is left to shoot at; drop the remaining shells so the barrage can end.
                let dropped = raid.real_shells_left();
                if dropped != 0 {
                    raid.shells.iter_mut().for_each(|count| *count = 0);
                    raid.intercept_shells
                        .iter_mut()
                        .for_each(|count| *count = 0);
                    log::info!(
                        "CCU: shelling barrage dropped {dropped} shells: no defender is left to take them"
                    );
                }
                return RealShellSpawn::GroundFallback;
            }
            return RealShellSpawn::Deferred;
        };
        let ship = raid.defenders[index];
        let mut points = strike::aim_points(ship);
        if points.is_empty() {
            // Every module of this ship is gone. Rather than artificially re-aiming its remaining
            // shells onto another hull mid-barrage, let them fall as ground/wreck misses within
            // the scene's cosmetic ground cap.
            raid.exhausted[index] = true;
            let remaining = raid.shells[index];
            raid.shells[index] = 0;
            raid.intercept_shells[index] = 0;
            let room = ground_round_cap(raid.barrels)
                .saturating_sub(raid.ground_scheduled + raid.ground_left);
            let converted = remaining.min(room);
            raid.ground_left = raid.ground_left.saturating_add(converted);
            if remaining != 0 {
                log::info!(
                    "CCU: shelling defender {index} destroyed; {remaining} remaining shells fell as ground misses ({converted} shown)"
                );
            }
            return RealShellSpawn::GroundFallback;
        }
        if raid.airborne {
            if let Some(ship_hull) = hull(ship) {
                let inner: Vec<_> = points
                    .iter()
                    .copied()
                    .filter(|point| {
                        (point.position[0] - ship_hull.center[0]).abs() <= ship_hull.width * 0.35
                            && (point.position[1] - ship_hull.center[1]).abs()
                                <= ship_hull.height * 0.35
                    })
                    .collect();
                if !inner.is_empty() {
                    points = inner;
                } else {
                    points.sort_by(|a, b| {
                        let da = (a.position[0] - ship_hull.center[0]).powi(2)
                            + (a.position[1] - ship_hull.center[1]).powi(2);
                        let db = (b.position[0] - ship_hull.center[0]).powi(2)
                            + (b.position[1] - ship_hull.center[1]).powi(2);
                        da.total_cmp(&db)
                    });
                    let keep = points.len().min(2);
                    points.truncate(keep);
                }
            }
        }
        let picked = points[raid.roll() as usize % points.len()];
        let position = picked.position;
        let radius = picked.radius;
        let jitter = [
            (raid.sample() as f32 - 0.5) * radius * AIM_JITTER_SHARE,
            (raid.sample() as f32 - 0.5) * radius * AIM_JITTER_SHARE,
        ];
        let current_module = [position[0] + jitter[0], position[1] + jitter[1]];
        let sideways = (raid.sample() as f32 - 0.5) * 2.0 * SHELL_SPAWN_SCATTER;
        let hull_center = center(ship).unwrap_or(position);
        let hull_half_height = hull(ship).map_or(60.0, |h| (h.height * 0.5).max(20.0));
        let (origin, flight, aim) = if raid.airborne {
            let module_offset = [
                current_module[0] - hull_center[0],
                current_module[1] - hull_center[1],
            ];
            let Some((_, t0)) = launch_geometry(current_module, offset_x, offset_y, sideways)
            else {
                return RealShellSpawn::GroundFallback;
            };
            let Some(predicted_1) = airborne::predict_intercept(ship, module_offset, t0) else {
                rejected.push(index);
                continue;
            };
            let Some((origin_1, t1)) = launch_geometry(predicted_1, offset_x, offset_y, sideways)
            else {
                rejected.push(index);
                continue;
            };
            let Some(predicted_2) = airborne::predict_intercept(ship, module_offset, t1) else {
                rejected.push(index);
                continue;
            };
            (origin_1, t1, predicted_2)
        } else {
            let Some((origin, flight)) =
                launch_geometry(current_module, offset_x, offset_y, sideways)
            else {
                return RealShellSpawn::GroundFallback;
            };
            (origin, flight, current_module)
        };
        // The shell is spent once spawned; a failure still falls back to a ground miss.
        raid.shells[index] -= 1;
        raid.last_target = Some(index);
        raid.target_next_at[index] = now + PER_SHIP_REAL_GAP * (0.8 + 0.4 * raid.sample());
        let Some(body) = shell::spawn(origin, aim, flight) else {
            raid.failed_shells += 1;
            if !SHELL_FAILURE_LOGGED.swap(true, Ordering::Relaxed) {
                log::warn!(
                    "CCU: shelling could not spawn a real shell (scene root or 180 mm ammo record unavailable)"
                );
            }
            return RealShellSpawn::GroundFallback;
        };
        track_shell_body(body);
        if raid.airborne {
            let impact_at = now + flight;
            airborne::track_shell(body, ship, hull_half_height, impact_at, aim);
        }
        raid.spawned_shells += 1;
        raid.last_landing = Some(now + flight);
        return RealShellSpawn::Spawned;
    }
}

/// Weighted-random live defender with shells left, spreading consecutive real shells across the
/// formation instead of focus-firing whichever hull has the largest remaining count.
unsafe fn next_target_excluding(raid: &mut Raid, now: f64, excluded: &[usize]) -> Option<usize> {
    let pick_weighted = |raid: &mut Raid, prefer_other: bool, respect_cooldown: bool| {
        let mut total: u64 = 0;
        let mut candidates = [(0usize, 0u64); MAX_DEFENDERS];
        let mut count = 0;
        for (index, &ship) in raid.defenders.iter().enumerate() {
            let weight = u64::from(raid.shells[index]);
            if weight == 0
                || excluded.contains(&index)
                || raid.exhausted[index]
                || !is_ship(ship)
                || !crate::native::live_ship(ship)
            {
                continue;
            }
            if prefer_other && raid.last_target == Some(index) {
                continue;
            }
            if respect_cooldown && now < raid.target_next_at[index] {
                continue;
            }
            total += weight;
            if count < candidates.len() {
                candidates[count] = (index, weight);
                count += 1;
            }
        }
        if total == 0 {
            return None;
        }
        let mut roll = u64::from(raid.roll()) % total;
        for &(index, weight) in &candidates[..count] {
            if roll < weight {
                return Some(index);
            }
            roll -= weight;
        }
        Some(candidates[count - 1].0)
    };

    pick_weighted(raid, true, true)
        .or_else(|| pick_weighted(raid, false, true))
        .or_else(|| pick_weighted(raid, true, false))
        .or_else(|| pick_weighted(raid, false, false))
}

extern "C" fn after_teardown() {
    if catch_unwind(AssertUnwindSafe(|| unsafe { after_teardown_inner() })).is_err() {
        reset_raid_state_after_panic("raid teardown");
    }
}

unsafe fn after_teardown_inner() {
    // The raid owns its scene until this callback, so the clock is live here.
    let now = unsafe { read::<f64>(CLOCK) };
    if now.is_finite() {
        KILL_SUPPRESSION_UNTIL.store((now + KILL_RADIO_TAIL_SECONDS).to_bits(), Ordering::Relaxed);
    }
    KILL_SUPPRESSION_ACTIVE.store(false, Ordering::Relaxed);
    RAID_AIRBORNE.store(false, Ordering::Relaxed);
    sound::set_voice_ducking(false);
    // SAFETY: called on the game thread during native raid teardown.
    unsafe { sound::stop_shelling_crowd_calm() };
    airborne::stop();
    clear_shell_bodies();
    let suppressed = SUPPRESSED_KILL_CUES.load(Ordering::Relaxed);
    // Always clear raid ownership, even if an earlier hook panic poisoned the mutex.
    let raid = {
        let mut state = match RAID.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                RAID.clear_poison();
                poisoned.into_inner()
            }
        };
        std::mem::replace(&mut *state, State::Idle)
    };
    if matches!(raid, State::Active(_)) {
        RETURN_SCENE_ACTIVE.store(true, Ordering::Relaxed);
    }
    if let State::Active(raid) = raid {
        let native_attempts = NATIVE_CIWS_ATTEMPTS.swap(0, Ordering::Relaxed);
        let native_shots = NATIVE_CIWS_SHOTS.swap(0, Ordering::Relaxed);
        NATIVE_CIWS_LOGGED.store(false, Ordering::Relaxed);
        log::info!(
            "CCU: shelling raid native return completed: {}/{} real shells spawned ({} failed), {}/{} interception visuals shown, {} native C-RAM attempts/{} shots fired, {} cosmetic ground misses shown ({} near ships), {suppressed} kill cues suppressed",
            raid.spawned_shells,
            raid.resolved_shells.min(MAX_REAL_SHELLS),
            raid.failed_shells,
            raid.intercepted_scheduled,
            raid.resolved_intercepted.min(MAX_INTERCEPT_VISUALS),
            native_attempts,
            native_shots,
            raid.ground_impacts,
            raid.near_misses,
        );
        // SAFETY: the native return has completed and the campaign owns its ships again.
        unsafe { apply_calculated_damage(&raid) };
    }
}

/// The campaign garrison ships this raid never targeted with a real shell.
///
/// The native setup limit leaves part of a large garrison out of `Missile.seria`, and the raid
/// itself only aims at `MAX_DEFENDERS` of the spawned roster. Both kinds of ship take the
/// calculated damage instead. Fleets and ships are resolved again from the campaign by identity:
/// no pointer from the raid survives the level transition.
///
/// # Safety
/// Called on the game thread after the native return, with the campaign roster live.
unsafe fn untargeted_garrison_ships(fleet_ids: &[i64], targeted_ids: &[i64]) -> Vec<usize> {
    let Some(slots) = super::campaign_fleet_slots() else {
        log::warn!("CCU: shelling calculated damage skipped: campaign fleet slots unreadable");
        return Vec::new();
    };
    let mut ships = Vec::new();
    for slot in slots.step_by(size_of::<usize>()) {
        let fleet: usize = read(slot);
        if !plausible_fleet(fleet)
            || !fleet_ids.contains(&read::<i64>(fleet + offset_of!(Node, id)))
        {
            continue;
        }
        let Some(entries) = super::fleet_ships(fleet) else {
            continue;
        };
        for ship in entries {
            if is_ship(ship) && !targeted_ids.contains(&read::<i64>(ship + offset_of!(Node, id))) {
                ships.push(ship);
            }
        }
    }
    ships
}

unsafe fn plausible_fleet(fleet: usize) -> bool {
    crate::native::plausible(fleet)
        && readable_span(fleet, ESCADRA_READ_SPAN)
        && read::<u16>(fleet + NODE_CODE) == ESCADRA_CLASS
}

/// The ship footprint the hit model uses: its full bounding-box width and height, as
/// `CalculateStats` stores them.
///
/// # Safety
/// `ship` is a live campaign Creature on the game thread.
unsafe fn campaign_footprint_m(ship: usize) -> estimate::Footprint {
    let extent = |offset: usize| {
        let value: f32 = read(ship + offset);
        if value.is_finite() && value > 0.0 {
            value
        } else {
            0.0
        }
    };
    let scale = estimate::METRES_PER_WORLD_UNIT;
    estimate::Footprint {
        width_m: extent(CREATURE_BOUNDS_WIDTH) * scale,
        height_m: extent(CREATURE_BOUNDS_HEIGHT) * scale,
    }
}

/// Apply the earlier revisions' calculated HE damage to every garrison ship the raid left alone.
///
/// # Safety
/// Called on the game thread after the native return. Only scalar part health is written, on
/// parts revalidated against their ship; the ships stay game-owned.
unsafe fn apply_calculated_damage(raid: &Raid) {
    if !raid.volume.campaign {
        return;
    }
    let ships = untargeted_garrison_ships(&raid.fleet_ids, &raid.targeted_ids);
    if ships.is_empty() {
        log::info!("CCU: shelling calculated damage: every garrison ship was in the raid");
        return;
    }
    let footprints: Vec<estimate::Footprint> = ships
        .iter()
        .map(|&ship| campaign_footprint_m(ship))
        .collect();
    // Roll once over the whole garrison (staged + untargeted) so untargeted ships share the same
    // dispersion pool and cap rather than receiving an independent full-barrage roll.
    let staged_count = raid.staged_sizes.len();
    let mut combined_footprints = Vec::with_capacity(staged_count + footprints.len());
    combined_footprints.extend_from_slice(&raid.staged_sizes);
    combined_footprints.extend_from_slice(&footprints);
    // Unstaged campaign ships keep map heading and lack verified tactical world bounds, so count
    // their working 37 mm mounts without world-space belly/corridor rejection (audit M2).
    let upward_after: Vec<u32> = ships
        .iter()
        .map(|&ship| upward_37mm_guns(ship, None, false, false).count)
        .collect();
    let mut combined_upward = Vec::with_capacity(staged_count + upward_after.len());
    combined_upward.extend_from_slice(&raid.staged_upward_37mm);
    combined_upward.extend_from_slice(&upward_after);
    let combined_barrage = estimate::shells_on_ships(
        raid.volume.seed,
        &raid.volume.shots,
        &combined_footprints,
        &combined_upward,
        raid.barrels.max(1),
    );
    let mut combined_counts = combined_barrage.hits;
    let resolved: u32 = combined_counts.iter().sum();
    if resolved > MAX_REAL_SHELLS {
        for count in &mut combined_counts {
            *count =
                ((u64::from(*count) * u64::from(MAX_REAL_SHELLS)) / u64::from(resolved)) as u32;
        }
        log::warn!(
            "CCU: shelling calculated damage capped at {MAX_REAL_SHELLS} total garrison shells; the hit model resolved {resolved}"
        );
    }
    let counts = &combined_counts[staged_count..];
    let footprint_labels: Vec<String> = footprints
        .iter()
        .map(|fp| format!("{:.1}x{:.1}", fp.width_m, fp.height_m))
        .collect();
    let combined_intercepted: u32 = combined_barrage.intercepted.iter().sum();
    log::info!(
        "CCU: shelling calculated damage: {} garrison ships were not in the raid, hull footprints [{}] m, upward 37mm {upward_after:?}, resolved shells {counts:?}, garrison intercepted {combined_intercepted}",
        ships.len(),
        footprint_labels.join(", "),
    );
    for (&ship, (&footprint, &count)) in ships.iter().zip(footprints.iter().zip(counts)) {
        let id = read::<i64>(ship + offset_of!(Node, id));
        if !footprint.has_area() {
            log::warn!(
                "CCU: shelling calculated damage: ship {id} has no hull bounds; no shells resolved"
            );
            continue;
        }
        let mut damage = strike::CalculatedDamage::capture(ship);
        let (extent_x, extent_y) = damage.extent();
        if extent_x < 1.0 && extent_y < 1.0 {
            log::warn!(
                "CCU: shelling calculated damage: ship {id} part positions span {extent_x:.1}x{extent_y:.1}; a blast cannot be local without a layout"
            );
        }
        let (mut hits, mut destroyed, mut hull_hp_lost) = (0_u32, 0_usize, 0.0_f32);
        for index in 0..count {
            let roll = estimate::round_roll(raid.volume.seed.rotate_left(31), index);
            let Some(report) = damage.simulate_hit(roll, raid.incoming_direction) else {
                break;
            };
            hits += 1;
            destroyed += report.destroyed;
            hull_hp_lost += report.hull_hp_lost;
        }
        let (planned, changed, removed) = damage.commit();
        log::info!(
            "CCU: shelling calculated damage: ship {id}, hull {:.1}x{:.1} m, layout {extent_x:.1}x{extent_y:.1}, {count} shells, {hits} hits simulated, {destroyed} parts destroyed, {hull_hp_lost:.0} hull HP lost, {changed}/{planned} part HP written, {removed} parts removed",
            footprint.width_m,
            footprint.height_m,
        );
    }
}

unsafe extern "C" fn render_battle(first: usize, second: usize, third: usize) {
    let drew = std::cell::Cell::new(false);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        render_battle_inner(first, second, third, &drew)
    }));
    if outcome.is_err() {
        log::error!("CCU: panic caught in shelling raid battle render");
        if !drew.get() {
            let stock: unsafe extern "C" fn(usize, usize, usize) =
                std::mem::transmute(BATTLE_RENDER);
            stock(first, second, third);
        }
    }
}

unsafe fn render_battle_inner(
    first: usize,
    second: usize,
    third: usize,
    drew: &std::cell::Cell<bool>,
) {
    let frame = RAID.lock().ok().and_then(|state| match &*state {
        State::Active(raid) => raid.frame,
        _ => None,
    });
    let stock: unsafe extern "C" fn(usize, usize, usize) = std::mem::transmute(BATTLE_RENDER);
    let draw = || {
        drew.set(true);
        stock(first, second, third);
    };
    if let Some(frame) = frame {
        RAID_RENDERED.store(true, Ordering::Release);
        frame.render(draw);
    } else {
        draw();
    }
}

/// Snapshot only scalar flight data. A spectator raid need not have a player HUD or ship.
unsafe extern "C" fn draw_tracer() {
    if catch_unwind(AssertUnwindSafe(|| unsafe { draw_tracer_inner() })).is_err() {
        log::error!("CCU: panic caught while drawing shelling tracers");
    }
}

unsafe fn draw_tracer_inner() {
    crate::tactical_hud::draw();
    let Ok(state) = RAID.lock() else {
        return;
    };
    let State::Active(raid) = &*state else {
        return;
    };
    let time = raid.time;
    let direction = raid.incoming_direction;
    let mut slots = raid.flights.iter().copied();
    let flights: [Option<Flight>; MAX_IN_FLIGHT] = std::array::from_fn(|_| slots.next());
    let mut background_slots = raid.background.iter().copied();
    let background: [Option<presentation::BackgroundShell>; presentation::MAX_BACKGROUND_SHELLS] =
        std::array::from_fn(|_| background_slots.next());
    let intercepts = raid.intercepts.clone();
    drop(state);
    let Some(sky) = presentation::SkyEntry::capture() else {
        return;
    };
    for shell in background.into_iter().flatten() {
        sky.background_tracer(shell, time);
    }
    for flight in flights.into_iter().flatten() {
        let fraction = ((time - flight.fired_at) / (flight.lands_at - flight.fired_at)) as f32;
        if fraction.is_finite() && flight.point.iter().all(|n| n.is_finite()) {
            let origin = sky.approach_origin(flight.point, direction);
            sky.tracer(origin, flight.point, fraction, flight.depth);
        }
    }
    for flight in intercepts {
        let fraction = ((time - flight.fired_at) / (flight.lands_at - flight.fired_at)) as f32;
        if fraction.is_finite()
            && flight.origin.iter().all(|n| n.is_finite())
            && flight.target.iter().all(|n| n.is_finite())
        {
            // Render from the schedule-time origin so CIWS aim and the 180 mm streak share the
            // exact segment even when camera framing/zoom changes during flight (audit M1).
            sky.tracer(flight.origin, flight.target, fraction, flight.depth);
        }
    }
}
