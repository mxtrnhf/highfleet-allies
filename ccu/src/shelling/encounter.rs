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
    native_layout::{Creature, Link, Node},
    ship_health::health_summary as ship_health_summary,
    sound,
};

use super::{
    estimate::round_roll,
    is_ship,
    presentation::{self, Frame, GroundMisses, Hull, Point},
    strike, Depth,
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
// SomethingVideoTask presents once here, after its final compositing flush.
const PRESENT_CALL: usize = 0x1_4031_81fc;
const GFX_PRESENT: usize = 0x1_4008_5e80;
const CLEAR_BACK_BUFFER: usize = 0x1_4008_36f0;
const RENDER_DISABLED: usize = 0x1c5;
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
const _: () = assert!(CREATURE_BOUNDS_WIDTH + size_of::<f32>() <= size_of::<Creature>());
const MAX_DEFENDERS: usize = 4; // Native setup limit.
const MAX_VISIBLE_HITS_PER_DEFENDER: usize = 8;
const SIMULATED_HITS_PER_TICK: usize = 8;
const MAX_GROUND_ROUNDS: u32 = 180;
const WIDE_MISS_INTERVAL: u32 = 10;
// Opening ranging rounds: wide, hesitant misses before the battery finds the range.
const RANGING_GROUND_ROUNDS: u32 = 4;
const MAX_IN_FLIGHT: usize = 48;
/// `Media/Snd/ARTILLERY/incoming_whistle_1.ogg` is 3.44 s long. The warning round
/// uses the same visible descent as every other shell and lands 0.5 s before the
/// cue tail; it waits above the viewport while the whistle builds.
const INCOMING_WHISTLE_SECONDS: f64 = 3.44;
const WARNING_IMPACT_SECONDS: f64 = INCOMING_WHISTLE_SECONDS - 0.5;
/// Every Nth scheduled shell also gets the incoming whistle. Its visible
/// descent stays at the normal speed; the cue runs for the full 3.44 s and the
/// shell enters the viewport for the final 0.6 s, landing as the cue ends.
const WHISTLE_EVERY_NTH_SHELL: u32 = 10;
const AFTERMATH_SECONDS: f64 = 1.8;
const DAMAGE_SETTLE_SECONDS: f64 = 0.5;
// Tactical raid tracer descent duration (seconds from top of sky to impact).
// Increase FLIGHT_SECONDS_BASE for slower, more readable descending shells; decrease for faster shells.
// The warning round uses the base descent but a fixed whistle-synced impact time.
const FLIGHT_SECONDS_BASE: f64 = 0.60;
const FLIGHT_JITTER_SECONDS: f64 = 0.12;
/// Repeating salvo-size rhythm: single ranging round, followed by heavy overlapping battery volleys.
const SALVO_PATTERN: [u8; 7] = [1, 4, 6, 3, 7, 5, 6];

#[derive(Clone, Copy)]
pub(super) struct Bombardment {
    pub hits: u32,
    pub rounds: u32,
    pub seed: u64,
    /// Horizontal incoming side from the firing fleet's strategic bearing (-1.0 = left, +1.0 = right).
    pub incoming_direction: f32,
    /// Creature side of the ships this barrage resolves against. Campaign shelling
    /// always targets the hostile garrison (-1.0); the Shipworks test uses +1.0 for
    /// the player team.
    pub target_side: f32,
}

impl Bombardment {
    fn ground_rounds(self) -> u32 {
        let misses = self.rounds.saturating_sub(self.hits);
        // Compress thousands of real misses into a short scene without making a single gun
        // and a full battery look alike.
        let volume_bands = (1 + misses / 25).ilog2();
        // The cosmetic budget follows the barrage, independently of the hull effects we show.
        let representative = (18 + 14 * volume_bands).max(self.hits.saturating_mul(6));
        representative.min(MAX_GROUND_ROUNDS).min(misses.max(18))
    }
}

#[derive(Clone, Copy)]
struct Flight {
    ground: bool,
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

struct Raid {
    effective_hits: u32,
    seed: u64,
    incoming_direction: f32,
    target_side: f32,
    damage: Vec<strike::DefenderDamage>,
    contacts: Vec<Point>,
    simulation_done: bool,
    opening_hulls: Vec<Hull>,
    next_visible_hit: usize,
    shown_hits: u32,
    ground_impacts: u32,
    near_misses: u32,
    ground_spots: GroundMisses,
    opening_started: bool,
    cadence: Cadence,
    salvo_step: usize,
    scheduled_shells: u32,
    ground_left: u32,
    ground_scheduled: u32,
    hit_burst: u8,
    intensity: f32,
    random: u64,
    next_at: f64,
    time: f64,
    finish_at: Option<f64>,
    closing: Option<Closing>,
    overlay: Option<usize>,
    flights: Vec<Flight>,
    frame: Option<Frame>,
    destroyed: usize,
    hull_hp_lost: f32,
}

#[derive(Clone, Copy)]
enum Closing {
    /// The native BLACK overlay is fading from clear to opaque; the scene is still visible.
    FadingToBlack {
        started: f64,
        force_at: f64,
        start_alpha: f32,
    },
    WaitingForBlackFrame,
    BlackFramePresented,
    SettlingUntil(f64),
}

impl Closing {
    fn covers_screen(self) -> bool {
        !matches!(self, Self::FadingToBlack { .. })
    }
}

/// Live kill-cue suppression. The raid arms it at native setup, and teardown keeps it
/// armed briefly so status checks during the return cannot queue a stale confirmation.
static KILL_SUPPRESSION_ACTIVE: AtomicBool = AtomicBool::new(false);
static KILL_SUPPRESSION_UNTIL: AtomicU64 = AtomicU64::new(0);
static SUPPRESSED_KILL_CUES: AtomicU32 = AtomicU32::new(0);
static LAST_KILL_LOG: AtomicU64 = AtomicU64::new(0);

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
}

enum State {
    Idle,
    Loading(Bombardment),
    Active(Box<Raid>),
}

static RAID: Mutex<State> = Mutex::new(State::Idle);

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
    if fleets.is_empty() || volume.rounds == 0 || (check_pending && read::<u8>(SCENE_FLAGS[2]) != 0)
    {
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
            return false;
        }
    }
    {
        let Ok(raid) = RAID.try_lock() else {
            return false;
        };
        if !matches!(*raid, State::Idle) {
            return false;
        }
    }
    if let Err(reason) = strike::prepare_garrisons(fleets, expand_compact) {
        log::warn!("CCU: shelling raid not started: {reason}");
        return false;
    }
    {
        let Ok(mut raid) = RAID.lock() else {
            return false;
        };
        if !matches!(*raid, State::Idle) {
            return false;
        }
        *raid = State::Loading(volume);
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
        "CCU: shelling raid loading: {} effective map hits from {} rounds; {} representative ground rounds; {} defender fleets",
        volume.hits,
        volume.rounds,
        volume.ground_rounds(),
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
    let unlink: unsafe extern "C" fn(*mut usize) = std::mem::transmute(LINK_UNLINK);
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

    let mut present = Trampoline::new();
    present.absolute_call(present_frame as *const ());
    present.relative_jump(PRESENT_CALL + 5);
    session
        .detour_trampoline(PRESENT_CALL, 5, present)
        .map_err(|err| err.to_string())?;

    for &call in &KILL_RADIO_CALLS {
        let mut kill_radio = Trampoline::new();
        kill_radio.absolute_call(suppress_kill_radio as *const ());
        kill_radio.relative_jump(call + 5);
        session
            .detour_trampoline(call, 5, kill_radio)
            .map_err(|err| err.to_string())?;
    }

    presentation::install(session)
}

extern "C" fn is_loading() -> bool {
    RAID.lock()
        .is_ok_and(|raid| matches!(*raid, State::Loading(_)))
}

extern "C" fn is_raid() -> bool {
    RAID.lock().is_ok_and(|raid| !matches!(*raid, State::Idle))
}

unsafe extern "C" fn after_setup() -> u8 {
    if let Ok(mut state) = RAID.lock() {
        if let State::Loading(volume) = *state {
            let now = read::<f64>(CLOCK);
            let ground_left = volume.ground_rounds();
            // Allocate raid-local storage once, at native setup, not in the render callback.
            *state = State::Active(Box::new(Raid {
                effective_hits: volume.hits,
                seed: volume.seed,
                incoming_direction: if volume.incoming_direction < 0.0 {
                    -1.0
                } else {
                    1.0
                },
                target_side: if volume.target_side < 0.0 { -1.0 } else { 1.0 },
                damage: Vec::new(),
                contacts: Vec::new(),
                simulation_done: false,
                opening_hulls: Vec::new(),
                next_visible_hit: 0,
                shown_hits: 0,
                ground_impacts: 0,
                near_misses: 0,
                ground_spots: GroundMisses::default(),
                opening_started: false,
                cadence: Cadence::Idle,
                salvo_step: 0,
                scheduled_shells: 0,
                ground_left,
                ground_scheduled: 0,
                hit_burst: 0,
                intensity: ground_left as f32 / MAX_GROUND_ROUNDS as f32,
                random: volume.seed.rotate_right(23).max(1),
                next_at: f64::INFINITY,
                time: now,
                finish_at: None,
                closing: None,
                overlay: None,
                flights: Vec::with_capacity(MAX_IN_FLIGHT),
                frame: None,
                destroyed: 0,
                hull_hp_lost: 0.0,
            }));
            // SAFETY: the native level setup has initialized its full-screen HUD overlay.
            hold_blackout(0.3, 1.0);
            KILL_SUPPRESSION_ACTIVE.store(true, Ordering::Relaxed);
            KILL_SUPPRESSION_UNTIL.store(0, Ordering::Relaxed);
            SUPPRESSED_KILL_CUES.store(0, Ordering::Relaxed);
            LAST_KILL_LOG.store(0, Ordering::Relaxed);
            return 1;
        }
    }
    0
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
    // CalculateStats (1.163, 0x14007ff93) stores the full bounding-box width here.
    // SAFETY: defenders() supplies a live tactical Creature on this game thread.
    let width: f32 = read(ship + CREATURE_BOUNDS_WIDTH);
    let width = if width.is_finite() && width > 0.0 {
        width
    } else {
        0.0
    };
    Some(Hull {
        center,
        radius,
        width,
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
/// The level-load overlay can be unlinked before the replay ends, so polling the singleton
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
///
/// # Safety
/// Runs on the raid game thread while the native scene and its overlay are alive.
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
    let phase = RAID.lock().ok().and_then(|state| match &*state {
        State::Active(raid) => Some((raid.simulation_done, raid.closing)),
        _ => None,
    });
    match phase {
        None => {
            let stock: unsafe extern "C" fn() -> u8 = std::mem::transmute(MISSILE_TICK);
            stock()
        }
        Some((false, _)) => {
            simulate_damage();
            1
        }
        Some((true, closing)) => {
            let now = read::<f64>(CLOCK);
            if !now.is_finite() {
                return 1;
            }
            match closing {
                Some(Closing::FadingToBlack {
                    started,
                    force_at,
                    start_alpha,
                }) => {
                    if let Ok(mut state) = RAID.lock() {
                        if let State::Active(raid) = &mut *state {
                            if handle_blackout_fade(
                                raid.overlay,
                                now,
                                started,
                                force_at,
                                start_alpha,
                            ) {
                                raid.closing = Some(Closing::WaitingForBlackFrame);
                            }
                        }
                    }
                    1
                }
                Some(Closing::WaitingForBlackFrame) => 1,
                Some(Closing::BlackFramePresented) => {
                    commit_damage(now);
                    1
                }
                Some(Closing::SettlingUntil(until)) if now >= until => {
                    log_defender_roster("after cached damage, before native return");
                    0
                }
                Some(Closing::SettlingUntil(_)) => 1,
                None => {
                    if replay_tick(now) == 0 {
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
                                    "CCU: shelling replay ended; fading to black over {FADE_TO_BLACK_SECONDS:.1}s before applying damage (overlay={overlay:?}, alpha={start_alpha:.3})"
                                );
                            }
                        }
                    }
                    1
                }
            }
        }
    }
}

/// Clear the final back buffer after the compositor flush and before the actual swap.
/// The game thread may only commit after a successful Present of that black frame.
unsafe extern "C" fn present_frame(engine: usize) {
    let cover = RAID.lock().is_ok_and(|state| {
        matches!(&*state, State::Active(raid) if raid.closing.is_some_and(Closing::covers_screen))
    });
    if !cover || read::<u8>(engine + RENDER_DISABLED) != 0 {
        let present: unsafe extern "C" fn(usize) = std::mem::transmute(GFX_PRESENT);
        present(engine);
        return;
    }
    // SAFETY: this is the stock video-thread present call with the live HGE renderer.
    // The clear helper targets the swap-chain view, not an intermediate render target.
    // When rendering is enabled Gfx_Present tail-calls IDXGISwapChain::Present,
    // passing its HRESULT back in EAX.
    let clear: unsafe extern "C" fn(usize, f32, f32, f32, f32) =
        std::mem::transmute(CLEAR_BACK_BUFFER);
    let present: unsafe extern "C" fn(usize) -> i32 = std::mem::transmute(GFX_PRESENT);
    clear(engine, 0.0, 0.0, 0.0, 1.0);
    if present(engine) == 0 {
        if let Ok(mut state) = RAID.lock() {
            if let State::Active(raid) = &mut *state {
                if matches!(raid.closing, Some(Closing::WaitingForBlackFrame)) {
                    log::info!("CCU: shelling black frame presented");
                    raid.closing = Some(Closing::BlackFramePresented);
                }
            }
        }
    }
}

/// Drop the stock kill confirmation before it enters the audio queue.
///
/// Native 0x1b cues come from `Body_DieExplode` and five `ShipStatusCheck` branches
/// (low thrust, no fuel, no power, critical parts). The confirmation is a response to
/// the shelled garrison dying, so it is wrong for the spectator replay. Suppression ends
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
                Some(Closing::WaitingForBlackFrame) | Some(Closing::BlackFramePresented) => {
                    "the blackout handoff"
                }
                Some(Closing::SettlingUntil(_)) => "damage application or settling",
                None if raid.simulation_done => "the replay",
                None => "simulation setup",
            },
            _ => "raid teardown",
        })
}

/// Resolve effective hits under the loading blackout, before scheduling any replay flights.
///
/// # Safety
/// Called by the native raid tick with live defenders, outside the native physics traversal.
/// Native state is only read when capturing the opening ships.
unsafe fn simulate_damage() {
    let Ok(mut state) = RAID.lock() else {
        return;
    };
    let State::Active(raid) = &mut *state else {
        return;
    };
    if raid.contacts.is_empty() {
        log_defender_roster("before replay");
        let ships = defenders(raid.target_side);
        raid.opening_hulls = ships.iter().filter_map(|&ship| hull(ship)).collect();
        if let Some((frame, ground_spots)) = Frame::capture(&raid.opening_hulls, raid.ground_left) {
            raid.frame = Some(frame);
            raid.ground_spots = ground_spots;
        }
        raid.damage = ships
            .into_iter()
            .map(|ship| strike::DefenderDamage::capture(ship))
            .collect();
    }
    let resolved = raid.contacts.len() as u32;
    let total = raid.effective_hits;
    for index in (resolved..total).take(SIMULATED_HITS_PER_TICK) {
        let report = (index as usize)
            .checked_rem(raid.damage.len())
            .and_then(|start| {
                let (before, after) = raid.damage.split_at_mut(start);
                let roll = round_roll(raid.seed.rotate_left(31), index);
                after
                    .iter_mut()
                    .chain(before)
                    .find_map(|ship| ship.simulate_hit(roll, raid.incoming_direction))
            });
        let Some(report) = report else {
            raid.simulation_done = true;
            break;
        };
        raid.contacts.push(report.point);
        raid.destroyed += report.destroyed;
        raid.hull_hp_lost += report.hull_hp_lost;
    }
    if raid.simulation_done || raid.contacts.len() == total as usize {
        raid.simulation_done = true;
        log::info!(
            "CCU: shelling simulation complete before replay: {}/{total} effective hits resolved, {} parts removed, {:.0} hull HP lost",
            raid.contacts.len(), raid.destroyed, raid.hull_hp_lost,
        );
    }
}

/// Apply the already calculated outcome under blackout and let native removal settle.
///
/// # Safety
/// The raid owns this native scene on the game thread through the return deadline.
unsafe fn commit_damage(now: f64) {
    let (damage, overlay, target_side) = {
        let Ok(mut state) = RAID.lock() else {
            return;
        };
        let State::Active(raid) = &mut *state else {
            return;
        };
        if !matches!(raid.closing, Some(Closing::BlackFramePresented)) {
            return;
        }
        raid.closing = Some(Closing::SettlingUntil(now + DAMAGE_SETTLE_SECONDS));
        (
            std::mem::take(&mut raid.damage),
            raid.overlay,
            raid.target_side,
        )
    };
    // Keep the black through the native removal and return; the fade to black already
    // finished, so pinning the stock overlay opaque cannot hide a visible transition.
    // SAFETY: the raid still owns the native scene and its full-screen overlay.
    if let Some(overlay) = overlay {
        hold_blackout_on(overlay, 0.05, 1.0);
    }
    log_defender_roster("after replay, before cached damage");
    let mut planned = 0;
    let mut changed = 0;
    for ship in damage {
        let (ship_planned, ship_changed) = ship.commit(&defenders(target_side));
        planned += ship_planned;
        changed += ship_changed;
    }
    log::info!("CCU: shelling simulation outcome applied after replay: {changed}/{planned} native part changes written");
}

/// Record every roster entry, including inactive ships that the damage resolver skips.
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

/// Play sampled hit coordinates and cosmetic ground effects without touching the defenders.
unsafe fn replay_tick(now: f64) -> u8 {
    let Ok(mut state) = RAID.lock() else {
        return 1;
    };
    let State::Active(raid) = &mut *state else {
        return 0;
    };
    raid.time = now;
    if let Some(finish) = raid.finish_at {
        return u8::from(now < finish);
    }
    let play_wind = !raid.opening_started;
    if play_wind {
        raid.opening_started = true;
        // One cosmetic ranging round arrives before the barrage. It waits above
        // the viewport while the whistle plays, then descends at the standard
        // shell speed and lands just before the cue ends.
        let cue = raid.roll();
        let impact_at = now + WARNING_IMPACT_SECONDS;
        if let Some((point, near_miss)) = raid.ground_spots.take(false, cue) {
            let depth = Depth::Near;
            let point = raid.frame.as_ref().map_or(point, |frame| {
                frame.depth_point(point, depth, &raid.opening_hulls)
            });
            raid.flights.push(Flight {
                ground: true,
                near_miss,
                opening: true,
                depth,
                point,
                // Same descent time as every other shell; the round waits above
                // the viewport while the whistle plays.
                fired_at: impact_at - FLIGHT_SECONDS_BASE,
                lands_at: impact_at,
                cue,
            });
        }
        raid.next_at = impact_at;
    }
    let visible_total = raid
        .contacts
        .len()
        .min(raid.opening_hulls.len().max(1) * MAX_VISIBLE_HITS_PER_DEFENDER);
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
        whistle_depth = schedule_round(raid, visible_total, now);
    }
    if raid.next_visible_hit >= visible_total && raid.ground_left == 0 && raid.flights.is_empty() {
        raid.finish_at = Some(now + AFTERMATH_SECONDS);
    }
    let intensity = raid.intensity;
    for flight in landed.iter().flatten() {
        if flight.ground {
            raid.ground_impacts += 1;
            raid.near_misses += u32::from(flight.near_miss);
        } else {
            raid.shown_hits += 1;
        }
    }
    drop(state);

    if play_wind {
        // SAFETY: the native raid scene is live on its game thread. Sound uses the GUI
        // root; the whistle is timed to the warning round's flight so both end together.
        log::info!("CCU: shelling replay started: {visible_total} sampled hull impacts");
        sound::shelling_incoming_whistle(sound::WARNING_WHISTLE_VOLUME);
        sound::shelling_wind();
        fade_blackout_out(0.7);
    }
    if let Some(depth) = whistle_depth {
        // SAFETY: the native raid scene is live on its game thread. The cue is
        // timed to this shell's delayed landing and follows its depth.
        sound::shelling_incoming_whistle(depth.whistle_volume());
    }
    for flight in landed.into_iter().flatten() {
        if flight.point.iter().all(|coordinate| coordinate.is_finite()) {
            presentation::impact(
                flight.point,
                flight.ground,
                intensity,
                flight.cue,
                flight.opening,
                flight.depth,
            );
        }
    }
    1
}

/// Sample recorded contacts across the whole barrage and mix in cosmetic ground
/// bursts. Returns the round's depth when it also starts an incoming whistle.
unsafe fn schedule_round(raid: &mut Raid, total: usize, now: f64) -> Option<Depth> {
    while raid.next_visible_hit < total || raid.ground_left != 0 {
        let hits_left = total - raid.next_visible_hit;
        let ground_left = raid.ground_left as usize;
        let remaining = hits_left + ground_left;
        if remaining == 0 {
            break;
        }
        let total_events = total + ground_left + raid.ground_scheduled as usize;
        let progress = 1.0 - remaining as f64 / total_events.max(1) as f64;
        let ranging = raid.ground_scheduled < RANGING_GROUND_ROUNDS && ground_left > 0;
        let hit_ratio = hits_left as f64 / remaining as f64;
        // Breathe at the edges and put the weight of the barrage in the middle.
        let arc = (std::f64::consts::PI * progress).sin();
        let mut hit_chance = (hit_ratio * (0.35 + 1.25 * arc)).clamp(0.0, 1.0);
        if ranging {
            hit_chance = 0.0;
        } else if raid.hit_burst > 0 && hits_left > 0 {
            raid.hit_burst -= 1;
            hit_chance = 1.0;
        }
        if remaining == hits_left {
            hit_chance = 1.0;
        } else if remaining == ground_left {
            hit_chance = 0.0;
        }
        let ground = raid.sample() >= hit_chance;
        let (point, near_miss) = if ground {
            let prefer_near = !ranging && !raid.ground_left.is_multiple_of(WIDE_MISS_INTERVAL);
            raid.ground_left -= 1;
            raid.ground_scheduled += 1;
            let spot_roll = raid.roll();
            let Some(spot) = raid.ground_spots.take(prefer_near, spot_roll) else {
                continue;
            };
            spot
        } else {
            // Group real hits into short brackets so the guns feel like they found
            // the range instead of dripping one hit at a time.
            if raid.hit_burst == 0 && raid.sample() < 0.5 {
                raid.hit_burst = 1 + (raid.roll() % 2) as u8;
            }
            let index = raid.next_visible_hit * raid.contacts.len() / total;
            raid.next_visible_hit += 1;
            let Some(&point) = raid.contacts.get(index) else {
                continue;
            };
            (point, false)
        };
        raid.scheduled_shells += 1;
        let whistle = raid
            .scheduled_shells
            .is_multiple_of(WHISTLE_EVERY_NTH_SHELL);
        // Ground rounds get a depth layer; hull hits stay on the ships but use
        // the near scaling so real damage keeps its weight.
        let depth = if ground {
            Depth::from_roll(raid.roll())
        } else {
            Depth::Near
        };
        let point = if ground {
            let hulls = &raid.opening_hulls;
            raid.frame
                .as_ref()
                .map_or(point, |frame| frame.depth_point(point, depth, hulls))
        } else {
            point
        };
        // A whistling shell keeps the normal visible descent but lands when the
        // 3.44 s cue ends, so it waits above the viewport until the last 0.6 s.
        let (fired_at, lands_at) = if whistle {
            let lands_at = now + INCOMING_WHISTLE_SECONDS;
            (lands_at - FLIGHT_SECONDS_BASE, lands_at)
        } else {
            (
                now,
                now + FLIGHT_SECONDS_BASE + (raid.sample() - 0.5) * FLIGHT_JITTER_SECONDS,
            )
        };
        let cue = raid.roll();
        raid.flights.push(Flight {
            ground,
            near_miss,
            opening: false,
            depth,
            point,
            fired_at,
            lands_at,
            cue,
        });
        raid.space_next_launch(now);
        return whistle.then_some(depth);
    }
    None
}

extern "C" fn after_teardown() {
    // The raid owns its scene until this callback, so the clock is live here.
    let now = unsafe { read::<f64>(CLOCK) };
    if now.is_finite() {
        KILL_SUPPRESSION_UNTIL.store((now + KILL_RADIO_TAIL_SECONDS).to_bits(), Ordering::Relaxed);
    }
    KILL_SUPPRESSION_ACTIVE.store(false, Ordering::Relaxed);
    let suppressed = SUPPRESSED_KILL_CUES.load(Ordering::Relaxed);
    let raid = RAID
        .lock()
        .ok()
        .map(|mut state| std::mem::replace(&mut *state, State::Idle));
    if let Some(State::Active(raid)) = raid {
        let applied = raid.contacts.len() as u32;
        log::info!(
            "CCU: shelling raid native return completed: {applied}/{} effective hits resolved ({} shown, {} unshown), {} unresolved, {} ground misses shown ({} near ships), {} parts removed, {suppressed} kill cues suppressed",
            raid.effective_hits,
            raid.shown_hits,
            applied.saturating_sub(raid.shown_hits),
            raid.effective_hits.saturating_sub(applied),
            raid.ground_impacts,
            raid.near_misses,
            raid.destroyed
        );
    }
}

unsafe extern "C" fn render_battle(first: usize, second: usize, third: usize) {
    let (frame, active) = RAID
        .lock()
        .ok()
        .and_then(|state| match &*state {
            State::Active(raid) => Some((raid.frame, true)),
            _ => None,
        })
        .unwrap_or((None, false));
    let stock: unsafe extern "C" fn(usize, usize, usize) = std::mem::transmute(BATTLE_RENDER);
    let draw = || {
        if active {
            // SAFETY: the battle renderer is live; the band is a screen-space quad
            // submitted behind the scene bodies.
            presentation::draw_foreground_band();
        }
        stock(first, second, third);
    };
    if let Some(frame) = frame {
        frame.render(draw);
    } else {
        draw();
    }
}

/// Snapshot only scalar flight data. A spectator raid need not have a player HUD or ship.
unsafe extern "C" fn draw_tracer() {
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
    drop(state);
    let Some(sky) = presentation::SkyEntry::capture() else {
        return;
    };
    for flight in flights.into_iter().flatten() {
        let fraction = ((time - flight.fired_at) / (flight.lands_at - flight.fired_at)) as f32;
        if fraction.is_finite() && flight.point.iter().all(|n| n.is_finite()) {
            sky.tracer(flight.point, direction, fraction, flight.depth);
        }
    }
}
