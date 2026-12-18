//! Short spectator raid using Steam 1.163's SCR_MISSILE defender lifecycle.
//! Unlike ordinary Combat, this returns surviving defenders to the campaign immediately.
//! Native contracts and otherwise unmodified state transitions: docs/strategic-shelling.md.

use std::{
    mem::{offset_of, size_of},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Mutex,
    },
};

use patchy_host::Condition;

use crate::patchy::{PatchSession, ReturnType, Trampoline};

use crate::{
    memory::readable_span,
    native::{read, roster, CLOCK, OFF_ACTIVE, OFF_STATE, SCENE_FLAGS},
    native_layout::{Body, Creature, Link, Node},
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
const MISSILE_TICK: usize = 0x1_402d_4330;
// Native full-screen BLACK overlay singleton (Gui_CreateBlackOverlay, 0x1401ca120).
const BLACKOUT_OVERLAY: usize = 0x1_43a1_3b08;
const BLACKOUT_STATE: usize = 0x3cc;
const BLACKOUT_RATE: usize = 0x3d0;
// Fade-in target alpha (m_logic_f2); state 0 ramps alpha toward this value.
const BLACKOUT_TARGET: usize = 0x3d4;
const BLACKOUT_ALPHA: usize = 0x8f8;
const BLACKOUT_LOGIC_ACTIVE: usize = 0x3c8;
// Parent link target; the native fade-out branch is skipped when this is set.
const BLACKOUT_PARENT: usize = 0x498;
const BATTLE_RENDER: usize = 0x1_4030_50a0;
const BATTLE_RENDER_CALL: usize = 0x1_4030_0d7d;
const COMBAT_EVENTS: usize = 0x1_4029_a7d0;
const COMBAT_EVENTS_CALL: usize = 0x1_4030_93fa;
// Gui_CreateBlackOverlay: mode 1 starts transparent at state 0 (fade toward the target).
const CREATE_BLACKOUT: usize = 0x1_401c_a120;
type CreateBlackoutFn = unsafe extern "win64" fn(u8, f32, u32, f32, usize, i32, u8) -> usize;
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
const FADE_TO_BLACK_SECONDS: f32 = 1.0;
// If the native fade does not advance, cover the scene after this delay.
const FADE_TIMEOUT_MARGIN_SECONDS: f64 = 1.5;
// A fade that has not moved at all after this long is not running; stop waiting for it.
const FADE_STALL_SECONDS: f64 = 0.5;
const OPAQUE_ALPHA: f32 = 0.999;
// Logic id 10000: state 0 fades in, state 1 holds opaque, state 2 fades out, state 3 is clear.
const FADE_OUT_STATE: i32 = 2;
const OPAQUE_STATE: i32 = 3;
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
/// How far above the aim point a shell spawns when the framed viewport is not known yet. The
/// camera leaves at least 1,200 world units of sky above the ground, so this is always off screen.
const SHELL_FALLBACK_RISE: f32 = 1_600.0;
/// Sideways scatter of the entry point, so two shells of one salvo do not share a tight track.
const SHELL_SPAWN_SCATTER: f32 = 220.0;
/// Shortest and longest pause between two real shells. The gap shrinks as the barrage resolves
/// more shells, so a heavy barrage stays watchable without turning into a focused burst.
const REAL_SHELL_GAP_MAX: f64 = 0.30;
const REAL_SHELL_GAP_MIN: f64 = 0.12;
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
/// Chance (percent) that the leading round's landing triggers the late enemy
/// radio warning.
const VOICE_ALERT_CHANCE_PERCENT: u32 = 70;
/// Random delay after the leading round lands before the distant radio line
/// starts, so the blast transient clears before the transmission emerges.
const VOICE_ALERT_DELAY_MIN_SECONDS: f64 = 0.08;
const VOICE_ALERT_DELAY_RANGE_SECONDS: f64 = 0.14;
/// Chance (percent) per probe that a mid-barrage enemy radio line starts. The
/// line is timed to be cut off mid-sentence by an incoming explosion.
const MID_VOICE_CHANCE_PERCENT: u32 = 55;
const MID_VOICE_COOLDOWN_MIN_SECONDS: f64 = 2.5;
const MID_VOICE_COOLDOWN_RANGE_SECONDS: f64 = 2.5;
/// Only target cosmetic flights with enough remaining flight time to hear a
/// partial line before their landing.
const MID_VOICE_MIN_REMAINING_SECONDS: f64 = 0.25;
const MID_VOICE_LEAD_MIN_SECONDS: f64 = 0.20;
const MID_VOICE_LEAD_RANGE_SECONDS: f64 = 0.20;
const AFTERMATH_SECONDS: f64 = 1.8;
// Tactical raid tracer descent. A shell cannot exceed the Box2D per-step translation clamp
// (2.0 m per 0.02 s step = 100 m/s = 2000 world units/s, `b2Island_Solve` 0x140323be0), so both
// the real shells and the cosmetic tracers are driven at that ceiling. The descent is then the
// path length divided by this speed, not a fixed duration.
const SHELL_MAX_SPEED: f64 = 2_000.0;
const FLIGHT_SECONDS_MIN: f64 = 0.30;
const FLIGHT_SECONDS_MAX: f64 = 1.20;
const FLIGHT_JITTER_SECONDS: f64 = 0.05;
/// Repeating salvo-size rhythm: single ranging round, followed by heavy overlapping battery volleys.
const SALVO_PATTERN: [u8; 7] = [1, 4, 6, 3, 7, 5, 6];

#[derive(Clone)]
pub(super) struct Bombardment {
    /// One launch-time accuracy snapshot per round that left the barrel. The tactical raid
    /// resolves the real per-ship shell count from these in launch order.
    pub shots: Vec<estimate::RoundShot>,
    pub seed: u64,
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

/// Cosmetic ground rounds for one barrage: the misses, compressed into a short scene without
/// making a single gun and a full battery look alike.
fn ground_rounds(rounds: u32, hits: u32) -> u32 {
    let misses = rounds.saturating_sub(hits);
    let volume_bands = (1 + misses / 25).ilog2();
    let representative = (18 + 14 * volume_bands).max(hits.saturating_mul(6));
    representative.min(MAX_GROUND_ROUNDS).min(misses.max(18))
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
    cut_off: bool,
}

struct Raid {
    incoming_direction: f32,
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
    closing: Option<Closing>,
    overlay: Option<usize>,
    flights: Vec<Flight>,
    frame: Option<Frame>,
    /// Campaign raid whose staged garrison is airborne; enables defender flight and the random
    /// pass-down backdrop barrage.
    airborne: bool,
    background: Vec<presentation::BackgroundShell>,
    next_background_at: f64,
    background_burst_left: u32,
    /// Pending late enemy-radio warning voice line for this raid.
    voice_alert: Option<VoiceAlert>,
    /// Next time to probe for a mid-barrage voice line cut off by a shell.
    next_mid_voice_at: f64,
}

#[derive(Clone, Copy)]
enum Closing {
    /// The native BLACK overlay is fading from clear to opaque; the scene is still visible.
    FadingToBlack {
        started: f64,
        force_at: f64,
        start_alpha: f32,
    },
    /// The cover is opaque: the raid is over and the native teardown may run.
    Opaque,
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
/// Kept set from the native raid teardown until the campaign map is observed again, so CCU can
/// distinguish its own tactical detour from leaving the campaign map and keep other fleets'
/// shelling barrages paused across the raid.
static RETURN_SCENE_ACTIVE: AtomicBool = AtomicBool::new(false);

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
                let size = SALVO_PATTERN[self.salvo_step % SALVO_PATTERN.len()];
                self.salvo_step = (self.salvo_step + 1) % SALVO_PATTERN.len();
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
        self.shells.iter().sum()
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
    sound::set_voice_ducking(false);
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
    RAID.lock()
        .is_ok_and(|raid| matches!(*raid, State::Loading(..)))
}

extern "C" fn is_raid() -> bool {
    RAID.lock().is_ok_and(|raid| !matches!(*raid, State::Idle))
}

/// Native defender-spawner override at 0x1402d4699: returns whether the loading shelling raid
/// should take the airborne placement/gear branch when the fleet's altitude is zero.
extern "C" fn raid_airborne() -> u8 {
    u8::from(RAID_AIRBORNE.load(Ordering::Relaxed) && is_loading())
}

unsafe extern "C" fn after_setup() -> u8 {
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
    let captured: Vec<Option<Hull>> = defenders.iter().map(|&ship| hull(ship)).collect();
    // A defender whose bounds cannot be read takes no shells; the others keep their own chances.
    let footprints: Vec<estimate::Footprint> = captured
        .iter()
        .map(|hull| hull.map_or(estimate::Footprint::default(), Hull::footprint_m))
        .collect();
    let mut shells = estimate::shells_on_ships(volume.seed, &volume.shots, &footprints);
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
    let planned: u32 = shells.iter().sum();
    let ground_left = ground_rounds(volume.rounds(), planned);
    let hulls: Vec<Hull> = captured.into_iter().flatten().collect();
    let frame_margin = if airborne {
        airborne::FRAME_MARGIN_X
    } else {
        0.0
    };
    let (frame, ground_spots) = Frame::capture(&hulls, ground_left, frame_margin)
        .map_or((None, GroundMisses::default()), |(frame, spots)| {
            (Some(frame), spots)
        });
    if airborne {
        presentation::clear_view_bounds();
        let anchors: Vec<(usize, Point)> = defenders
            .iter()
            .filter_map(|&ship| center(ship).map(|anchor| (ship, anchor)))
            .collect();
        airborne::start(&anchors, volume.seed, now);
    }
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
        "CCU: shelling barrage plan: {} rounds ({}), {} real shells on {} defenders (hit model resolved {resolved}), {} cosmetic ground rounds, hull footprints [{labels}] m",
        volume.rounds(),
        shot_summary(&volume.shots),
        planned,
        defenders.len(),
        ground_left,
        labels = footprint_labels.join(", "),
    );
    let targeted_ids: Vec<i64> = defenders
        .iter()
        .map(|&ship| read::<i64>(ship + offset_of!(Node, id)))
        .collect();
    for (index, &ship) in defenders.iter().enumerate() {
        log::info!(
            "CCU: shelling defender plan: ship {} at {ship:#x}, hull {:.1}x{:.1} m, {} real shells",
            targeted_ids[index],
            footprints[index].width_m,
            footprints[index].height_m,
            shells[index],
        );
    }
    let defender_count = shells.len();
    let random = volume.seed.rotate_right(23).max(1);
    let first_mid_voice_at = now + 2.5 + (random % 2500) as f64 / 1000.0;
    *state = State::Active(Box::new(Raid {
        incoming_direction: if volume.incoming_direction < 0.0 {
            -1.0
        } else {
            1.0
        },
        volume,
        fleet_ids,
        targeted_ids,
        staged_sizes: footprints,
        defenders,
        hulls,
        shells,
        exhausted: vec![false; defender_count],
        target_next_at: vec![f64::NEG_INFINITY; defender_count],
        last_target: None,
        resolved_shells: resolved,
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
        intensity: ground_left as f32 / MAX_GROUND_ROUNDS as f32,
        random,
        next_at: f64::INFINITY,
        next_real_at: f64::NEG_INFINITY,
        time: now,
        finish_at: None,
        closing: None,
        overlay: None,
        flights: Vec::with_capacity(MAX_IN_FLIGHT),
        frame,
        airborne,
        background: Vec::new(),
        next_background_at: f64::INFINITY,
        background_burst_left: 0,
        voice_alert: None,
        next_mid_voice_at: first_mid_voice_at,
    }));
    // Every raid reports its own end condition from its first tick.
    RAID_DIAG_AT.store(now.to_bits(), Ordering::Relaxed);
    RAID_DIAG_LOGS.store(0, Ordering::Relaxed);
    SHELL_FAILURE_LOGGED.store(false, Ordering::Relaxed);
    // SAFETY: the native level setup has initialized its full-screen HUD overlay.
    hold_blackout(0.3, 1.0);
    KILL_SUPPRESSION_ACTIVE.store(true, Ordering::Relaxed);
    KILL_SUPPRESSION_UNTIL.store(0, Ordering::Relaxed);
    SUPPRESSED_KILL_CUES.store(0, Ordering::Relaxed);
    LAST_KILL_LOG.store(0, Ordering::Relaxed);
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

/// Keep the stock full-screen BLACK overlay opaque while the level finishes loading.
///
/// # Safety
/// Called on the game thread after the native HUD overlay is initialized. Only fixed scalar
/// fields on the game-owned singleton are written; no pointer is retained or dropped.
unsafe fn hold_blackout(rate: f32, alpha: f32) {
    hold_blackout_on(read::<usize>(BLACKOUT_OVERLAY), rate, alpha);
}

/// Freeze one black overlay element in its opaque state.
///
/// # Safety
/// `overlay` must be a live game-owned GUI element on the game thread.
unsafe fn hold_blackout_on(overlay: usize, rate: f32, alpha: f32) {
    if overlay == 0 || !readable_span(overlay, BLACKOUT_ALPHA + size_of::<f32>()) {
        return;
    }
    ((overlay + BLACKOUT_STATE) as *mut i32).write_unaligned(OPAQUE_STATE);
    ((overlay + BLACKOUT_RATE) as *mut f32).write_unaligned(rate);
    ((overlay + BLACKOUT_ALPHA) as *mut f32).write_unaligned(alpha);
}

/// Let the existing native blackout overlay clear at the stock fade rate.
///
/// # Safety
/// Same game-thread singleton contract as [`hold_blackout`].
unsafe fn fade_blackout_out(rate: f32) {
    let overlay = read::<usize>(BLACKOUT_OVERLAY);
    if overlay == 0 || !readable_span(overlay, BLACKOUT_ALPHA + size_of::<f32>()) {
        return;
    }
    *((overlay + BLACKOUT_LOGIC_ACTIVE) as *mut u8) = 1;
    // Logic id 10000: state 2 ramps alpha down by dt/rate until it reaches zero, but the
    // handler skips linked elements. Those clear through state 0 with a zero target.
    let state = if read::<usize>(overlay + BLACKOUT_PARENT) != 0 {
        ((overlay + BLACKOUT_TARGET) as *mut f32).write_unaligned(0.0);
        0
    } else {
        FADE_OUT_STATE
    };
    ((overlay + BLACKOUT_RATE) as *mut f32).write_unaligned(rate.max(0.01));
    ((overlay + BLACKOUT_STATE) as *mut i32).write_unaligned(state);
}

/// Create a fresh stock BLACK overlay armed to fade to opaque over `seconds`.
///
/// The level-load overlay can be unlinked before the barrage ends, so polling the singleton
/// is unreliable. Creating the element with mode 1 gives a private pointer at alpha 0 and
/// state 0; logic id 10000 then ramps it toward 1.0 by `dt / seconds` per tick.
///
/// # Safety
/// Call on the game thread while the native raid scene and its GUI root are alive.
unsafe fn begin_blackout_fade(seconds: f32) -> Option<usize> {
    let create: CreateBlackoutFn = std::mem::transmute(CREATE_BLACKOUT);
    let overlay = create(1, seconds.max(0.01), 0xff00_0000, 1.0, 0, 0, 0);
    if overlay == 0 || !readable_span(overlay, BLACKOUT_ALPHA + size_of::<f32>()) {
        return None;
    }
    *((overlay + BLACKOUT_LOGIC_ACTIVE) as *mut u8) = 1;
    Some(overlay)
}

/// Current alpha of a black overlay element, if it is still readable.
///
/// # Safety
/// Reads only fixed scalars from a game-owned GUI element on the game thread.
unsafe fn blackout_alpha(overlay: usize) -> Option<f32> {
    if overlay == 0 || !readable_span(overlay, BLACKOUT_ALPHA + size_of::<f32>()) {
        return None;
    }
    let alpha = read::<f32>(overlay + BLACKOUT_ALPHA);
    alpha.is_finite().then(|| alpha.clamp(0.0, 1.0))
}

/// Advance the fade-to-black handoff, falling back to an immediate opaque cover if the
/// native transition does not run or does not complete in time.
unsafe fn handle_blackout_fade(
    overlay: Option<usize>,
    now: f64,
    started: f64,
    force_at: f64,
    start_alpha: f32,
) -> bool {
    let alpha = overlay.and_then(|overlay| blackout_alpha(overlay));
    let opaque = alpha.is_some_and(|alpha| alpha >= OPAQUE_ALPHA);
    let progressed = alpha.is_some_and(|alpha| alpha > start_alpha + 0.01);
    let stalled = !progressed && now - started >= FADE_STALL_SECONDS;
    if !opaque && !stalled && now < force_at {
        return false;
    }
    if !opaque {
        log::warn!(
            "CCU: shelling native blackout fade {} after {:.2}s (alpha={alpha:?}); forcing opaque",
            if stalled {
                "did not advance"
            } else {
                "did not finish"
            },
            now - started
        );
        if let Some(overlay) = overlay {
            hold_blackout_on(overlay, 0.1, 1.0);
        }
    }
    log::info!(
        "CCU: shelling blackout reached opaque after {:.2}s (alpha={:?})",
        now - started,
        overlay.and_then(|overlay| blackout_alpha(overlay))
    );
    true
}

unsafe extern "C" fn tick() -> u8 {
    let closing = RAID.lock().ok().and_then(|state| match &*state {
        State::Active(raid) => Some(raid.closing),
        _ => None,
    });
    let Some(closing) = closing else {
        let stock: unsafe extern "C" fn() -> u8 = std::mem::transmute(MISSILE_TICK);
        return stock();
    };
    let now = read::<f64>(CLOCK);
    if !now.is_finite() {
        return 1;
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
                    "CCU: shelling raid state: now={now:.2} real_left={} ground_left={} flights={} last_landing={:?} finish_at={:?} spawned={} failed={} closing={}",
                    raid.real_shells_left(),
                    raid.ground_left,
                    raid.flights.len(),
                    raid.last_landing,
                    raid.finish_at,
                    raid.spawned_shells,
                    raid.failed_shells,
                    raid.closing.is_some(),
                );
            }
        }
    }
    match closing {
        Some(Closing::FadingToBlack {
            started,
            force_at,
            start_alpha,
        }) => {
            let overlay = RAID.lock().ok().and_then(|mut state| match &mut *state {
                State::Active(raid) => {
                    raid.time = now;
                    raid.overlay
                }
                _ => None,
            });
            if handle_blackout_fade(overlay, now, started, force_at, start_alpha) {
                if let Ok(mut state) = RAID.lock() {
                    if let State::Active(raid) = &mut *state {
                        raid.closing = Some(Closing::Opaque);
                    }
                }
            }
            1
        }
        // The cover is opaque and every shell has landed: hand the scene back to the game.
        Some(Closing::Opaque) => {
            log_defender_roster("after the barrage, before native return");
            0
        }
        None => {
            if barrage_tick(now) == 0 {
                airborne::stop();
                if let Ok(mut state) = RAID.lock() {
                    if let State::Active(raid) = &mut *state {
                        // SAFETY: the native raid scene still owns the GUI root.
                        let overlay = begin_blackout_fade(FADE_TO_BLACK_SECONDS);
                        raid.overlay = overlay;
                        let start_alpha = overlay
                            .and_then(|overlay| blackout_alpha(overlay))
                            .unwrap_or(0.0);
                        raid.closing = Some(Closing::FadingToBlack {
                            started: now,
                            force_at: now
                                + f64::from(FADE_TO_BLACK_SECONDS)
                                + FADE_TIMEOUT_MARGIN_SECONDS,
                            start_alpha,
                        });
                        log::info!(
                            "CCU: shelling barrage ended; fading to black over {FADE_TO_BLACK_SECONDS:.1}s (overlay={overlay:?}, alpha={start_alpha:.3})"
                        );
                    }
                }
            }
            1
        }
    }
}

/// Drop the stock kill confirmation before it enters the audio queue.
///
/// Native 0x1b cues come from `Body_DieExplode` and five `ShipStatusCheck` branches
/// (low thrust, no fuel, no power, critical parts). The confirmation is a response to
/// the shelled garrison dying, so it is wrong for the spectator raid. Suppression ends
/// a few seconds after the native return so status checks during teardown stay quiet.
unsafe extern "C" fn suppress_kill_radio(code: i32) {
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
            State::Active(raid) => match raid.closing {
                Some(Closing::FadingToBlack { .. }) => "the fade to black",
                Some(Closing::Opaque) => "the blackout handoff",
                None => "the barrage",
            },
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
    let mut voice_close = false;
    let mut voice_cut = false;
    if let Some(alert) = raid.voice_alert.as_mut() {
        if !alert.started && now >= alert.play_at {
            alert.started = true;
            voice_start = Some(alert.variant);
        } else if alert.started && now >= alert.end_at {
            if alert.cut_off {
                voice_cut = true;
            } else {
                voice_close = true;
            }
        }
    }
    if voice_close || voice_cut {
        raid.voice_alert = None;
    }
    if raid.airborne {
        airborne::tick(now);
        tick_background_shells(raid, now);
    }
    if let Some(finish) = raid.finish_at {
        if let Some(variant) = voice_start {
            sound::set_voice_ducking(true);
            // SAFETY: the native raid scene is live on its game thread.
            sound::shelling_voice_alert(variant);
        }
        if voice_cut {
            sound::cut_off_shelling_voice_alert();
            sound::set_voice_ducking(false);
        }
        if voice_close {
            sound::shelling_voice_alert_close();
            sound::set_voice_ducking(false);
        }
        return u8::from(now < finish);
    }
    let play_wind = !raid.opening_started;
    let mut warning_whistle = None;
    if play_wind {
        raid.opening_started = true;
        // One cosmetic ranging round arrives before the barrage. It waits above
        // the viewport while the selected whistle plays, then descends at the
        // standard shell speed and lands just before the cue ends.
        let variant = raid.roll() as usize % sound::INCOMING_WHISTLE_VARIANTS;
        warning_whistle = Some(variant);
        let cue = raid.roll();
        let impact_at =
            now + (sound::incoming_whistle_seconds(variant) - WARNING_IMPACT_LEAD_SECONDS);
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
    let mut whistle_depth = None;
    if now >= raid.next_at && raid.flights.len() < MAX_IN_FLIGHT {
        whistle_depth = schedule_round(raid, now);
    }
    if !raid.airborne && raid.voice_alert.is_none() && now >= raid.next_mid_voice_at {
        let mut candidates = 0usize;
        for flight in &raid.flights {
            if !flight.opening && flight.lands_at >= now + MID_VOICE_MIN_REMAINING_SECONDS {
                candidates += 1;
            }
        }
        if candidates > 0 && (raid.roll() % 100) < MID_VOICE_CHANCE_PERCENT {
            let pick_index = raid.roll() as usize % candidates;
            let mut seen = 0usize;
            let mut landing = None;
            for flight in &raid.flights {
                if !flight.opening && flight.lands_at >= now + MID_VOICE_MIN_REMAINING_SECONDS {
                    if seen == pick_index {
                        landing = Some(flight.lands_at);
                        break;
                    }
                    seen += 1;
                }
            }
            if let Some(lands_at) = landing {
                let variant = raid.roll() as usize % sound::VOICE_ALERT_VARIANTS;
                let lead =
                    MID_VOICE_LEAD_MIN_SECONDS + raid.sample() * MID_VOICE_LEAD_RANGE_SECONDS;
                let play_at = (lands_at - lead).max(now + 0.05);
                raid.voice_alert = Some(VoiceAlert {
                    variant,
                    play_at,
                    end_at: lands_at,
                    started: false,
                    cut_off: true,
                });
                raid.next_mid_voice_at = lands_at
                    + MID_VOICE_COOLDOWN_MIN_SECONDS
                    + raid.sample() * MID_VOICE_COOLDOWN_RANGE_SECONDS;
            } else {
                raid.next_mid_voice_at = now + 0.5;
            }
        } else if candidates == 0 {
            raid.next_mid_voice_at = now + 0.5;
        } else {
            raid.next_mid_voice_at = now
                + MID_VOICE_COOLDOWN_MIN_SECONDS
                + raid.sample() * MID_VOICE_COOLDOWN_RANGE_SECONDS;
        }
    }
    if raid.real_shells_left() == 0
        && raid.ground_left == 0
        && raid.flights.is_empty()
        && raid
            .last_landing
            .is_none_or(|landing| now >= landing + SHELL_SETTLE_SECONDS)
    {
        raid.finish_at = Some(now + AFTERMATH_SECONDS);
    }
    let intensity = raid.intensity;
    let opening_landed = landed.iter().flatten().any(|flight| flight.opening);
    if !raid.airborne && opening_landed && (raid.roll() % 100) < VOICE_ALERT_CHANCE_PERCENT {
        let variant = raid.roll() as usize % sound::VOICE_ALERT_VARIANTS;
        let play_at =
            now + VOICE_ALERT_DELAY_MIN_SECONDS + raid.sample() * VOICE_ALERT_DELAY_RANGE_SECONDS;
        let end_at = play_at + sound::voice_alert_seconds(variant);
        raid.voice_alert = Some(VoiceAlert {
            variant,
            play_at,
            end_at,
            started: false,
            cut_off: false,
        });
    }
    for flight in landed.iter().flatten() {
        raid.ground_impacts += 1;
        raid.near_misses += u32::from(flight.near_miss);
    }
    drop(state);

    if let Some(variant) = voice_start {
        sound::set_voice_ducking(true);
        // SAFETY: the native raid scene is live on its game thread; this is the
        // late enemy radio transmission.
        sound::shelling_voice_alert(variant);
    }
    if voice_cut {
        // The target shell is landing this tick; cut the radio line abruptly
        // under the explosion instead of letting it finish.
        sound::cut_off_shelling_voice_alert();
        sound::set_voice_ducking(false);
    }
    if voice_close {
        // SAFETY: the native raid scene is live on its game thread.
        sound::shelling_voice_alert_close();
        sound::set_voice_ducking(false);
    }
    if let Some(variant) = warning_whistle {
        // SAFETY: the native raid scene is live on its game thread. Sound uses the GUI
        // root; the whistle is timed to the warning round's flight so both end together.
        log::info!("CCU: shelling barrage started");
        sound::shelling_incoming_whistle(variant, sound::WARNING_WHISTLE_VOLUME);
        sound::shelling_wind();
        fade_blackout_out(0.7);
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
    while now >= raid.next_background_at
        && raid.background.len() < presentation::MAX_BACKGROUND_SHELLS
    {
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
        } else if raid.sample() < 0.20 {
            raid.background_burst_left = 2 + (raid.roll() % 5);
            raid.next_background_at = now + 0.018 + 0.030 * (raid.sample());
        } else {
            raid.next_background_at = now + 0.05 + 0.11 * (raid.sample());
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
    if raid.sample() < real_chance && spawn_real_shell(raid, now) {
        // Space the real shells out: a few shells land far apart, a heavy barrage tightens up.
        let gap =
            (6.0 / (f64::from(real_left) + 6.0)).clamp(REAL_SHELL_GAP_MIN, REAL_SHELL_GAP_MAX);
        raid.next_real_at = now + gap * (0.8 + 0.4 * raid.sample());
        // A real shell is drawn and detonated by the game; only its whistle is ours.
        let depth = Depth::Near;
        raid.space_next_launch(now);
        return whistle_variant.map(|variant| (variant, depth));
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

/// Spawn one real 180 mm shell at a weighted-random live defender that still has shells to take.
///
/// The aim point is a live module of that ship, offset by a fraction of the module's radius, so
/// the shells of one salvo walk across the hull instead of all striking the centre. The shell
/// comes down along the barrage's approach direction from above the frame, at the engine's speed
/// ceiling.
///
/// Returns false when no shell could be spawned; the round is then played as a ground miss.
unsafe fn spawn_real_shell(raid: &mut Raid, now: f64) -> bool {
    let Some(index) = next_target(raid, now) else {
        // Nothing is left to shoot at; drop the remaining shells so the barrage can end.
        let dropped = raid.real_shells_left();
        if dropped != 0 {
            raid.shells.iter_mut().for_each(|count| *count = 0);
            log::info!(
                "CCU: shelling barrage dropped {dropped} shells: no defender is left to take them"
            );
        }
        return false;
    };
    let ship = raid.defenders[index];
    let points = strike::aim_points(ship);
    if points.is_empty() {
        // Every module of this ship is gone. Rather than artificially re-aiming its remaining
        // shells onto another hull mid-barrage, let them fall as ground/wreck misses within the
        // scene's cosmetic ground cap.
        raid.exhausted[index] = true;
        let remaining = raid.shells[index];
        raid.shells[index] = 0;
        let room = MAX_GROUND_ROUNDS.saturating_sub(raid.ground_scheduled + raid.ground_left);
        let converted = remaining.min(room);
        raid.ground_left = raid.ground_left.saturating_add(converted);
        if remaining != 0 {
            log::info!(
                "CCU: shelling defender {index} destroyed; {remaining} remaining shells fell as ground misses ({converted} shown)"
            );
        }
        return false;
    }
    let picked = points[raid.roll() as usize % points.len()];
    let position = picked.position;
    let radius = picked.radius;
    let jitter = [
        (raid.sample() as f32 - 0.5) * radius * AIM_JITTER_SHARE,
        (raid.sample() as f32 - 0.5) * radius * AIM_JITTER_SHARE,
    ];
    let target = [position[0] + jitter[0], position[1] + jitter[1]];
    // Enter from just above the framed viewport, on the same line the cosmetic tracers use, so a
    // real shell and a miss of the same salvo read as one battery. The origin is allowed outside
    // the level arena: every round keeps the barrage's single approach angle, and the PreTask
    // out-of-bounds cleanup is taught to leave our tracked shell bodies alone.
    let top = sky_top(target);
    let rise = target[1] - top;
    let [offset_x, offset_y] = approach_offset(raid.incoming_direction);
    if offset_y >= 0.0 {
        raid.shells[index] -= 1;
        return false;
    }
    let sideways = (raid.sample() as f32 - 0.5) * 2.0 * SHELL_SPAWN_SCATTER;
    let origin = [target[0] + offset_x * (rise / -offset_y) + sideways, top];
    // At the engine's shell speed ceiling, measured from the actual entry point.
    let path = f64::from((target[0] - origin[0]).hypot(target[1] - origin[1]));
    let flight = (path / SHELL_MAX_SPEED).clamp(FLIGHT_SECONDS_MIN, FLIGHT_SECONDS_MAX);
    // The shell is spent either way, so a failed spawn can never stall the barrage.
    raid.shells[index] -= 1;
    raid.last_target = Some(index);
    raid.target_next_at[index] = now + PER_SHIP_REAL_GAP * (0.8 + 0.4 * raid.sample());
    let Some(body) = shell::spawn(origin, target, flight) else {
        raid.failed_shells += 1;
        if !SHELL_FAILURE_LOGGED.swap(true, Ordering::Relaxed) {
            log::warn!(
                "CCU: shelling could not spawn a real shell (scene root or 180 mm ammo record unavailable)"
            );
        }
        return false;
    };
    track_shell_body(body);
    if raid.airborne {
        let hull_center = center(ship).unwrap_or(position);
        let fallback_offset = [target[0] - hull_center[0], target[1] - hull_center[1]];
        let impact_at = now + flight;
        airborne::track_shell(
            body,
            ship,
            picked.part,
            jitter,
            fallback_offset,
            target,
            impact_at,
        );
        airborne::jink(ship, now, raid.incoming_direction);
    }
    raid.spawned_shells += 1;
    raid.last_landing = Some(now + flight);
    true
}

/// Weighted-random live defender with shells left, spreading consecutive real shells across the
/// formation instead of focus-firing whichever hull has the largest remaining count.
unsafe fn next_target(raid: &mut Raid, now: f64) -> Option<usize> {
    let pick_weighted = |raid: &mut Raid, prefer_other: bool, respect_cooldown: bool| {
        let mut total: u64 = 0;
        let mut candidates = [(0usize, 0u64); MAX_DEFENDERS];
        let mut count = 0;
        for (index, &ship) in raid.defenders.iter().enumerate() {
            let weight = u64::from(raid.shells[index]);
            if weight == 0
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
    // The raid owns its scene until this callback, so the clock is live here.
    let now = unsafe { read::<f64>(CLOCK) };
    if now.is_finite() {
        KILL_SUPPRESSION_UNTIL.store((now + KILL_RADIO_TAIL_SECONDS).to_bits(), Ordering::Relaxed);
    }
    KILL_SUPPRESSION_ACTIVE.store(false, Ordering::Relaxed);
    RAID_AIRBORNE.store(false, Ordering::Relaxed);
    sound::set_voice_ducking(false);
    airborne::stop();
    clear_shell_bodies();
    let suppressed = SUPPRESSED_KILL_CUES.load(Ordering::Relaxed);
    let raid = RAID
        .lock()
        .ok()
        .map(|mut state| std::mem::replace(&mut *state, State::Idle));
    if matches!(raid, Some(State::Active(_))) {
        RETURN_SCENE_ACTIVE.store(true, Ordering::Relaxed);
    }
    if let Some(State::Active(raid)) = raid {
        log::info!(
            "CCU: shelling raid native return completed: {}/{} real shells spawned ({} failed), {} cosmetic ground misses shown ({} near ships), {suppressed} kill cues suppressed",
            raid.spawned_shells,
            raid.resolved_shells.min(MAX_REAL_SHELLS),
            raid.failed_shells,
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
    let mut combined_counts =
        estimate::shells_on_ships(raid.volume.seed, &raid.volume.shots, &combined_footprints);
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
    log::info!(
        "CCU: shelling calculated damage: {} garrison ships were not in the raid, hull footprints [{}] m, resolved shells {counts:?}",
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
    let frame = RAID.lock().ok().and_then(|state| match &*state {
        State::Active(raid) => raid.frame,
        _ => None,
    });
    let stock: unsafe extern "C" fn(usize, usize, usize) = std::mem::transmute(BATTLE_RENDER);
    let draw = || stock(first, second, third);
    if let Some(frame) = frame {
        frame.render(draw);
    } else {
        draw();
    }
}

/// Snapshot only scalar flight data. A spectator raid need not have a player HUD or ship.
unsafe extern "C" fn draw_tracer() {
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
            sky.tracer(flight.point, direction, fraction, flight.depth);
        }
    }
}
