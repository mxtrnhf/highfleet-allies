//! Strategic shelling: a preview, a mobile barrage and garrison damage.
//! Native evidence and the damage contract: `docs/strategic-shelling.md`.
//! Barrages consume strategic HGBB stock and do not damage city infrastructure.

mod airborne;
mod encounter;
mod estimate;
mod lanyard;
mod presentation;
mod shell;
mod strike;
mod visual;

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::CStr,
    mem::{offset_of, size_of},
    ops::Range,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
        Mutex,
    },
    time::{Duration as WallDuration, Instant},
};

use crate::patchy::{PatchSession, ReturnType, Trampoline};
use highfleet::{general::SentinelListNode, v1_163::profile::Profile};

use crate::{
    hgbb_stock,
    memory::{rd, readable_span, writable_span},
    native::{
        plausible, read, GetProfileFn, GET_PROFILE, IN_COMBAT, OFF_ACTIVE, SCENE_FLAGS,
        SHIP_LIST_LIMIT,
    },
    native_layout::{
        Body, CVec, Creature, Gui, Link, Node, PartStats, SentinelList, MAP_TARGET_POSITION,
        NODE_CODE,
    },
    sound,
    time::pick,
};
use hf_mod_support::shelling::{ShellingApi, ShellingPreview, StartFn, SHELLING_ABI_VERSION};

use estimate::{estimate, mount_rate, Estimate};

const CAMPAIGN_MAP: usize = 0x1_47fc_6fd0;
const MAP_DIALOGUE: usize = 0x1_47fc_6fd2;
const MAP_DETACH: usize = 0x1_47fc_6fd6;
const PLAYER_ESCADRA: usize = 0x1_43a1_3eb0;
const PROFILE_FLEETS_BEGIN: usize = 0x1f8;
const PROFILE_FLEETS_END: usize = 0x200;
const MAX_PROFILE_FLEETS: usize = 256;
const MAX_PROFILE_LOCATIONS: usize = 4096;
/// Campaign hour clock (`hourCount_`); barrages and shell flight use map time, so
/// time compression advances them. `GAME_CLOCK` (0x143a119c0) is real game time.
const CAMPAIGN_HOUR_CLOCK: usize = 0x1_43a1_19c8;
/// Current time of day in hours (0..24), shown by the strategic-map watch.
const TIME_OF_DAY: usize = 0x1_43a1_19d0;
const SECONDS_PER_HOUR: f64 = 3_600.0;
const GET_PROPERTY_LINKED_OBJECT: usize = 0x1_4021_b070;
const GET_STATS: usize = 0x1_4028_1e00;
/// The map renderer's flush at the stage 0x3d boundary (`VideoTask_RenderMapScene`,
/// `0x14030d620`). Drawing before this call submits into the pre-fisheye render target
/// (`0x14800ee78`), which the native white marker, missile arrow/range ring and `displayLables`
/// range circles also use; the following `ps_fisheye` pass (`0x14030d68d`) then warps our
/// geometry (ring, targeting arrow, target card, shell tracers and impacts) together with the map
/// markers before `ps_main` (`0x14030d9b0`) applies the CRT pass.
const MAP_FRAME_SEAM: usize = 0x1_4030_d620;
/// Flush at the end of the `MAPMODE_FLEET` re-draw (`VideoTask_RenderMapScene`,
/// `0x14030da75`). Used only for the post-`ps_main` lanyard overlay in raw screen coordinates;
/// map-anchored shelling visuals (ring, targeting arrow, target card) belong to the pre-fisheye
/// seam above so they warp with the white marker and native map markers.
const MAP_OVERLAY_SEAM: usize = 0x1_4030_da75;
const FLUSH: usize = 0x1_4008_3b50;
/// `Gui_RenderElementPass` enters its `MAPMODE_CLOCK_HR` body at `0x14014f476` with the
/// watch element in `R15`; the original instruction is a 5-byte call to `Get_Profile_`.
const WATCH_RENDER_HOOK: usize = 0x1_4014_f476;
const WATCH_RENDER_RESUME: usize = 0x1_4014_f47b;
/// `Gfx_DrawArcRing(centre, outer, inner, start, end, rgb, step, alpha0, alpha1, screenSpace)`.
const DRAW_ARC_RING: usize = 0x1_4024_af20;
/// Map-HUD shader whose `floatParam1` the native clock alert branch mutes while drawing its
/// overlay; `Property_SetFloat` sets the scalar through its property object at `+0x1c0`.
const MAP_HUD_SHADER: usize = 0x1_43a1_3a20;
const PROPERTY_SET_FLOAT: usize = 0x1_400a_0010;
const WATCH_ARC_ELEMENT_CENTER: usize = 0x964;
/// Warm amber-gold HUD overlay color (`#E89518`) for the first minute-track pass.
const WATCH_TICK_COLOR: u32 = 0xffe8_9518;
/// Clearly brighter yellow for minutes that overlap after the first 60-minute turn.
const WATCH_OVERLAP_COLOR: u32 = 0xffff_ff4d;
/// Ticks are fully on (1.0) or not drawn at all (0) — no partial illumination.
const WATCH_TICK_ALPHA: f32 = 1.0;
const WATCH_TICK_RADIUS_OUTER: f32 = 79.0;
const WATCH_TICK_RADIUS_INNER: f32 = 68.0;
const WATCH_TICK_HALF_ANGLE: f32 = 0.015;
const WATCH_TICK_ANGULAR_STEP: f32 = 0.05;
/// One full dial turn is 60 minutes.
const WATCH_ARC_FULL_TURN_MINUTES: f64 = 60.0;

const ESCADRA_CLASS: u16 = 0x147;
const LOCATION_CLASS: u16 = 0xc7;
const CREATURE_CLASS: u8 = 0x2f;
const CALIBER_180_MM: i32 = 25;
// Escadra and Location both inherit these Mark fields (not in highfleet-rs).
const MAP_POSITION: usize = 0x150;
// `MAP_TARGET_POSITION` (`Escadra::m_target_pos`, `0x2d0`) lives in shared::native_layout with
// its native layout notes and compile-time assertions.
/// `Mark::velocity` (`m_velocity`): strategic-map speed in metres per second.
const MAP_SPEED: usize = 0x158;
const ESCADRA_READ_SPAN: usize = MAP_SPEED + size_of::<f32>();
// Escadra radar and sensor block. `radarOn` is written by UpdateStrategicFleet from the fleet
// radar maximum and `radarMode` (1 off, 2 short pulse, 3 continuous). `teleRadar`/`teleTracking`
// are the `MAXSS` aggregates over ships; the radar scope draws `teleRadar` and
// `Escadra_UpdateRadarContacts` uses `teleTracking` for high-quality intel. See
// hf_notes/docs/findings/ships/sensors-and-crew.md.
const MAP_RADAR_ON: usize = 0x42c;
const MAP_RADAR_SECTOR: usize = 0x44c;
const MAP_RADAR_SECTOR_ON: usize = 0x450;
const MAP_RADAR_GROUND_ON: usize = 0x451;
const MAP_TELE_RADAR: usize = 0x4d0;
const MAP_TELE_TRACKING: usize = 0x4d4;
const ESCADRA_RADAR_SPAN: usize = MAP_TELE_TRACKING + size_of::<f32>();
/// Half-width of the ground-radar sector, matching the 0.5 rad test in
/// `Escadra_UpdateRadarContacts` (`0x1401ba7ab`) and the sweep bounce in `MapMode_DrawRadarSweep`.
const RADAR_SECTOR_HALF_ANGLE: f32 = 0.5;
// GetPropertyLinkedObject inspects the Property's +0x100/+0x108 child-list header.
const LIVE_PROPERTY_SPAN: usize = offset_of!(Node, children) + size_of::<ShipProperties>();
// FireGun (0x140032f4a) reads the mount's RPM here, immediately beyond the modeled prefix.
const STAT_WEAPON_RATE: usize = 0x150;
const STAT_WEAPON_SPAN: usize =
    STAT_WEAPON_RATE + size_of::<f32>() - offset_of!(PartStats, caliber);

type ShipProperties = SentinelList<usize>;
type ShipProperty = SentinelListNode<usize>;

const _: () = {
    assert!(offset_of!(Node, children) + offset_of!(ShipProperties, head) == 0x100);
    assert!(offset_of!(Node, children) + offset_of!(ShipProperties, length) == 0x108);
    assert!(offset_of!(ShipProperty, value) == 0x10);
    assert!(size_of::<CVec<Link>>() == 3 * size_of::<usize>());
    assert!(offset_of!(PartStats, magazine_capacity) == 0x148);
    assert!(offset_of!(PartStats, reload_time) == 0x14c);
    assert!(size_of::<PartStats>() == STAT_WEAPON_RATE);
};

/// Synthetic click name used by the native map-overlay button (`open_menu`).
const SHELLING_BUTTON: &str = "ALLY_SHELLING";
const MAP_MARKER: &str = "MAP_LOCATION";
const PREVIEW_REFRESH_MS: u64 = 200;
/// After the player touches a shell-count control, leave the target card's `EST.HIT` number
/// unchanged for this long, then check whether the new estimate differs enough to re-render.
const TARGET_ESTIMATE_SETTLE: WallDuration = WallDuration::from_millis(900);
/// Random deadband for `EST.HIT` updates, in tenths of a hit: 11..=24 = 1.1..=2.4 hits.
const TARGET_ESTIMATE_MIN_TENTHS: u32 = 11;
const TARGET_ESTIMATE_THRESHOLD_CHOICES: usize = 14;
/// Minimum wall-clock interval between accepted `EST.HIT` re-renders. The deadband and settle
/// delay may push updates later, but close-range movement must not turn the digits into a
/// rapidly retyping/blinking field.
const TARGET_ESTIMATE_RERENDER_COOLDOWN: WallDuration = WallDuration::from_millis(1000);
/// How often the contact lamp rescans the map cities; independent of the shelling menu.
const LAMP_REFRESH_MS: u64 = 100;
const CLICK_DEBOUNCE_MS: u64 = 120;
/// One physical right-click can arrive as two `ClickFunc` notifications close together.
/// Swallow the paired event after canceling targeting so the second one cannot move the fleet.
const RIGHT_CANCEL_SWALLOW_MS: u64 = 200;
const NOTICE_MS: u64 = 2_500;
/// A moving fleet cannot open a barrage at or above this speed.
const MAX_FIRING_SPEED_KMH: f32 = 100.0;
/// At this many launched shells the target city retaliates with a denial event on arrival.
const CITY_EVENT_ROUNDS: u32 = 1000;
/// Each full multiple of this many planned shells adds one upset face to the target card.
const SHELLS_PER_FACE: u32 = 1000;
/// hf_events packs opt into this trigger to supply the random city-retaliation events.
const CITY_EVENT_TRIGGER: &CStr = c"shelling_retaliation";
/// A barrage whose firing fleet closes to this distance from its target city hands off to the
/// shelling spectator view immediately. Vanilla fleet encounters trigger at 1.0 km
/// (`CheckMapMotionEncounter`, called from `UpdateStrategicFleet`); staying outside that radius
/// lets our GUI-tick handoff start the shelling raid before the native map tick queues combat.
const CLOSE_RANGE_ABORT_KM: f32 = 2.0;
/// Non-owner escadras approaching a city under another escadra's barrage are held farther out,
/// while the firing escadra's own close-range shelling handoff keeps `CLOSE_RANGE_ABORT_KM`.
const ENTRY_HOLD_RADIUS_KM: f32 = 20.0;
/// Minimum inward distance gain (km) required on segment `[position, destination]` when the
/// destination itself lies outside `ENTRY_HOLD_RADIUS_KM`. Keeps near-tangential fly-by orders
/// from being pinned forever inside the hold circle while still holding genuine approaches.
const ENTRY_HOLD_APPROACH_MARGIN_KM: f32 = 0.5;
/// `UpdateStrategicFleet` recomputes each fleet's aggregate stats (including `m_velocity`) every
/// map tick immediately before moving it. The call at `0x140112966` (`CALL Escadra_RecalculateAggregateStats`,
/// with `RSI` = fleet and `RCX` = fleet) is redirected through a trampoline so held fleets get
/// `m_velocity = 0` after that recomputation and before their movement update.
const UPDATE_STRATEGIC_FLEET_RECALC_CALL: usize = 0x1_4011_2966;
const ESCADRA_RECALCULATE_STATS: usize = 0x1_4011_b450;
const SOUND_GAP_MS: usize = 6_800;
const SOUND_JITTER_MS: usize = 1_000;
const OPENING_SHOT_GAP_MS: u64 = 85;
/// Pause between the single loud opening report and the per-barrel volley.
const LOUD_SHOT_DELAY_MS: u64 = 1_500;
/// Pause between the rangefinding round that opens the barrage and the rest of its reports.
const RANGING_PAUSE_MS: u64 = 1_500;
static ENABLED: AtomicBool = AtomicBool::new(false);
/// Set while the game is transitioning through or playing a native combat scene (missile
/// attack, air raid, fleet combat), so a transient off-map frame with the pending level name
/// already cleared and `SCR_MAP` not yet replaced still preserves the interrupted warning.
static NATIVE_COMBAT_SCENE: AtomicBool = AtomicBool::new(false);
/// Selected escadra's active-barrage end clock (absolute campaign hours, as f64 bits) for the
/// watch overlay. Updated by `tick`; read by the native watch render hook.
static WATCH_ARC_ACTIVE: AtomicBool = AtomicBool::new(false);
static WATCH_ARC_END_CLOCK_BITS: AtomicU64 = AtomicU64::new(0);
/// Whether the map-fleet contact lamp should glow: at least one city is within shelling range
/// (100 km) and inside the selected fleet's ground-mode FCR picture.
static LAMP_ON: AtomicBool = AtomicBool::new(false);
static LAMP_REFRESH: Mutex<Option<Instant>> = Mutex::new(None);
/// Native-tick hold state. `targets` is the latest GUI-tick snapshot of active barrages;
/// `held` contains non-owner player escadras currently stopped at the 20 km boundary. The native
/// stats-recalculation hook re-evaluates every fleet against `targets` on every map tick, so a
/// fleet cannot outrun the check under time acceleration and its map speed is zeroed after the
/// per-tick stats recomputation before movement consumes it.
struct EntryHoldState {
    targets: Vec<ActiveShelling>,
    held: BTreeMap<FleetId, ()>,
}
static ENTRY_HOLDS: Mutex<EntryHoldState> = Mutex::new(EntryHoldState {
    targets: Vec::new(),
    held: BTreeMap::new(),
});
static ENTRY_HOLD_DIALOGUE_PENDING: AtomicBool = AtomicBool::new(false);
/// Session-stable escadra identity: the borrowed fleet pointer plus its native `Node::id`.
/// Pointers can be reused after a fleet is destroyed; the id distinguishes the new owner.
type FleetId = (usize, i64);
/// Session-stable ship identity: the borrowed creature pointer plus its native `Node::id`.
type ShipId = (usize, i64);

/// Shelling UI and firing state for one escadra. Active barrages keep their own reservation in the
/// shared ledger; non-selected escadras keep their preview/plan state until they are selected again.
struct EscadraState {
    phase: Phase,
    /// The amount of shells the player has dialled in for this escadra while its artillery
    /// selection is open.
    planned: u32,
    barrage: Option<Barrage>,
    /// Target city whose FIRE attempt was refused while the fleet was too fast.
    speed_warning: Option<[f32; 2]>,
    /// Instant a right-click canceled active artillery targeting for this escadra.
    right_cancel_at: Option<Instant>,
    /// Wall-clock instant the previewed city was selected for this escadra.
    target_selected_at: Option<Instant>,
    /// City whose target card is shown for this escadra.
    target_city: Option<[f32; 2]>,
    target_estimate_tenths: u32,
    target_estimate_threshold_tenths: u32,
    target_estimate_retyped_at: Option<Instant>,
    target_estimate_updated_at: Option<Instant>,
    target_adjust_at: Option<Instant>,
    interrupted_at: Option<Instant>,
}

impl EscadraState {
    const fn new() -> Self {
        Self {
            phase: Phase::Closed,
            planned: 0,
            barrage: None,
            speed_warning: None,
            right_cancel_at: None,
            target_selected_at: None,
            target_city: None,
            target_estimate_tenths: 0,
            target_estimate_threshold_tenths: TARGET_ESTIMATE_MIN_TENTHS,
            target_estimate_retyped_at: None,
            target_estimate_updated_at: None,
            target_adjust_at: None,
            interrupted_at: None,
        }
    }

    /// Whether this escadra's artillery selection is open: a phase other than `Closed`, and no
    /// barrage of its own under way. Only then does anything change `planned`.
    fn selecting(&self) -> bool {
        self.barrage.is_none() && !matches!(self.phase, Phase::Closed)
    }

    /// Changes this escadra's dialled-in amount by `delta` shells, keeping it between zero and
    /// `limit`.
    fn adjust(&mut self, delta: i64, limit: u32) {
        let current = i64::from(self.planned.min(limit));
        self.planned = (current + delta).clamp(0, i64::from(limit)) as u32;
        // Hold the current number until the player leaves the shell-count control alone for the
        // settle interval.
        self.target_adjust_at = Some(Instant::now());
    }

    /// Shells this escadra has reserved in the shared ledger. A queued selection holds its
    /// dialled-in amount from the moment the player selects it, before firing starts ("queue" means
    /// selected shells for shelling), and an active barrage replaces that reservation with its
    /// unlaunched rounds. Launched shells are already debited from the physical stock and are no
    /// longer reservations.
    fn reserved_rounds(&self) -> u32 {
        if let Some(barrage) = &self.barrage {
            barrage.reserved_rounds()
        } else if self.selecting() {
            self.planned
        } else {
            0
        }
    }

    fn clear_target(&mut self) {
        self.speed_warning = None;
        self.target_selected_at = None;
        self.target_city = None;
    }
}

/// Global coordination shell around the per-escadra shelling state and the shared shell ledger.
struct Menu {
    escadras: BTreeMap<FleetId, EscadraState>,
    last_clock: Option<f64>,
    last_refresh: Option<Instant>,
    last_control_click: Option<Instant>,
}

impl Menu {
    const fn new() -> Self {
        Self {
            escadras: BTreeMap::new(),
            last_clock: None,
            last_refresh: None,
            last_control_click: None,
        }
    }

    fn state(&self, fleet: FleetId) -> Option<&EscadraState> {
        self.escadras.get(&fleet)
    }

    fn state_mut(&mut self, fleet: FleetId) -> &mut EscadraState {
        self.escadras.entry(fleet).or_insert(EscadraState::new())
    }

    /// Total rounds reserved by every escadra, whether queued in an open selection or active in
    /// an unlaunched barrage.
    fn total_reserved(&self) -> u32 {
        self.escadras.values().fold(0, |total, state| {
            total.saturating_add(state.reserved_rounds())
        })
    }

    /// Rounds reserved by every escadra except `fleet`, including queued selections and active
    /// barrages. The selected escadra's own reservation is deliberately excluded from its visible
    /// counter: it shows the shells available to that escadra, trickling down as its own guns
    /// launch them, while other escadras' reservations immediately reduce the number it sees.
    fn reserved_excluding(&self, fleet: FleetId) -> u32 {
        self.escadras
            .iter()
            .filter(|(identity, _)| **identity != fleet)
            .fold(0, |total, (_, state)| {
                total.saturating_add(state.reserved_rounds())
            })
    }
}

static MENU: Mutex<Menu> = Mutex::new(Menu::new());

struct Fleet {
    identity: (usize, i64),
    position: [f32; 2],
    speed_mps: f32,
    battery: Battery,
    radar: Radar,
    ship_ids: Vec<ShipId>,
}

/// Scalar snapshot of the fleet's map radar. Only game-owned fields are copied; no pointer or
/// reference outlives the read. A pure radio contributes to `detection_range_km`; an FCR also
/// contributes to `fcr_range_km` through its tracking stat.
#[derive(Clone, Copy, Default)]
struct Radar {
    on: bool,
    ground_on: bool,
    sector_on: bool,
    sector_angle: f32,
    detection_range_km: f32,
    fcr_range_km: f32,
}

impl Radar {
    /// Whether the fleet's FCR scans `target` in the matching domain: ground mode for a landed
    /// target, air mode (`ground_on == false`) for an airborne target. The tracking range and
    /// sector rules are the same in both modes.
    fn fcr_scans(&self, origin: [f32; 2], target: [f32; 2], target_airborne: bool) -> bool {
        if !self.on || self.ground_on == target_airborne {
            return false;
        }
        // `teleRadar` is the scope/detection radius and `teleTracking` the FCR radius. Both are
        // kilometres on the strategic map; FCR parts carry equal radar and tracking, but a modded
        // part may differ, so the smaller of the two still bounds the picture.
        let range = self.fcr_range_km.min(self.detection_range_km).max(0.0);
        if range <= 0.0 {
            return false;
        }
        let dx = target[0] - origin[0];
        let dy = target[1] - origin[1];
        let distance = dx.hypot(dy);
        if !distance.is_finite() || distance > range {
            return false;
        }
        if self.sector_on {
            // Mirror Escadra_UpdateRadarContacts: it compares `radarSector - -atan2(-dx, -dy)`
            // against the half-width, so the pass test is `abs(radarSector + bearing) <= 0.5`.
            let bearing = (-dx).atan2(-dy);
            if (self.sector_angle + bearing).abs() > RADAR_SECTOR_HALF_ANGLE {
                return false;
            }
        }
        true
    }

    /// Whether the fleet's ground-mode FCR scans a city for the contact lamp. Cities are
    /// treated as landed targets, so air-mode radar does not light the lamp.
    fn ground_fcr_scans(&self, origin: [f32; 2], target: [f32; 2]) -> bool {
        self.fcr_scans(origin, target, false)
    }

    /// The fire-control multiplier for a target in its current domain. A landed town or garrison
    /// needs ground mode; an airborne garrison needs air mode. Both still require radar on, FCR
    /// tracking range present, and the target inside the selected sector when sector mode is
    /// active.
    fn hit_multiplier(&self, origin: [f32; 2], target: [f32; 2], target_airborne: bool) -> f64 {
        if self.fcr_scans(origin, target, target_airborne) {
            estimate::RADAR_HIT_MULTIPLIER
        } else {
            1.0
        }
    }
}

/// Clamp a scalar radar range field into a non-negative kilometre value.
fn finite_km(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// Whether the fleet's map speed is at or above the firing-limit threshold (100 km/h).
fn too_fast(speed_mps: f32) -> bool {
    speed_mps.is_finite() && speed_mps * 3.6 >= MAX_FIRING_SPEED_KMH
}

/// Whether `target` lies inside the flat 100 km shelling envelope from `origin`.
fn target_in_range(origin: [f32; 2], target: [f32; 2]) -> bool {
    let dx = target[0] - origin[0];
    let dy = target[1] - origin[1];
    let distance = dx.hypot(dy);
    distance.is_finite() && distance <= estimate::range_km()
}

/// Fleet map speed in km/h for the hit model; invalid readings become stationary.
fn speed_kmh(speed_mps: f32) -> f64 {
    if speed_mps.is_finite() {
        f64::from((speed_mps * 3.6).abs())
    } else {
        0.0
    }
}

/// Default shell load a single working mount can contribute to a fleet barrage.
const DEFAULT_LOAD_LIMIT_1_180: u32 = 125;
const DEFAULT_LOAD_LIMIT_2_180: u32 = 250;
const DEFAULT_LOAD_LIMIT_SQUALL: u32 = 750;

static LOAD_LIMIT_1_180: AtomicU32 = AtomicU32::new(DEFAULT_LOAD_LIMIT_1_180);
static LOAD_LIMIT_2_180: AtomicU32 = AtomicU32::new(DEFAULT_LOAD_LIMIT_2_180);
static LOAD_LIMIT_SQUALL: AtomicU32 = AtomicU32::new(DEFAULT_LOAD_LIMIT_SQUALL);

/// Sets the per-mount barrage shell load limits from `ccu.json`.
pub(crate) fn configure_load_limits(one_180: u32, two_180: u32, squall: u32) {
    LOAD_LIMIT_1_180.store(one_180, Relaxed);
    LOAD_LIMIT_2_180.store(two_180, Relaxed);
    LOAD_LIMIT_SQUALL.store(squall, Relaxed);
}

#[derive(Clone, Copy, Default)]
struct Battery {
    reload_rate: f64,
    loaded_only_rate: f64,
    loaded_only_rounds: u32,
    load_capacity: u32,
    mounts: u32,
    barrels: u32,
    sound_weight: u32,
}

impl Battery {
    fn round_limit(&self, stock: u32) -> u32 {
        let loadable = stock.min(self.load_capacity);
        if self.reload_rate > 0.0 {
            loadable
        } else {
            self.loaded_only_rounds.min(loadable)
        }
    }

    fn firing_seconds(&self, rounds: u32) -> f64 {
        let mut seconds = f64::from(rounds) / (self.reload_rate + self.loaded_only_rate);
        if self.reload_rate > 0.0 {
            // Once the non-reloading mounts empty, the rest must come from
            // reloading mounts. Treat both groups as firing in parallel.
            let remaining = rounds.saturating_sub(self.loaded_only_rounds);
            seconds = seconds.max(f64::from(remaining) / self.reload_rate);
        }
        seconds
    }
}

struct Barrage {
    fleet: (usize, i64),
    /// Set when shelling is interrupted (speed/range limit, second АРТ.УДАР, ABORT): no new rounds
    /// launch or report, but the rounds already launched finish their map flight/impacts and the
    /// normal end-of-barrage shelling sequence still runs with that launched count.
    aborted: bool,
    profile: usize,
    origin: [f32; 2],
    start_clock: Option<f64>,
    firing_seconds: f64,
    flight_seconds: f64,
    battery: Battery,
    /// Ships belonging to the firing fleet when the barrage started. A split-off ship
    /// with a working 180 mm gun invalidates the barrage.
    ship_ids: Vec<ShipId>,
    rounds: u32,
    spent_rounds: u32,
    /// Launch-time accuracy snapshots, one per round that has left the barrel. The tactical raid
    /// resolves the real per-ship shell count from these.
    shots: Vec<estimate::RoundShot>,
    /// Whether this barrage has already fired its 1000-round city denial event.
    city_event_triggered: bool,
    next_report: Instant,
    loud_report_pending: bool,
    opening_reports_left: u32,
    burst_reports_left: usize,
    seed: u64,
    city: [f32; 2],
}

impl Barrage {
    /// Rounds queued for this barrage that have not left the barrel yet. They stay reserved in
    /// the shared ledger until launched, aborted, or lost.
    fn reserved_rounds(&self) -> u32 {
        self.rounds.saturating_sub(self.spent_rounds)
    }

    /// Campaign-clock interval over which this barrage's shells reach the target, from the first
    /// round's impact to the last round's scheduled landing. Two barrages on the same city combine
    /// into one damage event when these intervals overlap; if A lands before B's first shell
    /// arrives, they remain two separate events.
    fn landing_window(&self) -> Option<(f64, f64)> {
        let start = self.start_clock?;
        (start.is_finite() && self.firing_seconds.is_finite() && self.flight_seconds.is_finite())
            .then(|| {
                (
                    start + self.flight_seconds / SECONDS_PER_HOUR,
                    start + (self.firing_seconds + self.flight_seconds) / SECONDS_PER_HOUR,
                )
            })
    }
}

enum BarrageReport {
    Loud(u32),
    Opening(u32),
    Burst(u32),
}

/// Visual/audio depth layer for one tactical round. The tactical scene is 2D,
/// so depth is faked: far rounds sit higher, smaller, dimmer and quieter;
/// near rounds sit lower, larger, brighter and louder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Depth {
    Far,
    Mid,
    Near,
    /// In front of the terrain: lower in the frame, larger and louder.
    Foreground,
}

impl Depth {
    /// Roughly 30% far, 30% mid, 20% near and 20% foreground.
    pub(crate) fn from_roll(roll: u32) -> Self {
        match roll % 20 {
            0..=5 => Self::Far,
            6..=11 => Self::Mid,
            12..=15 => Self::Near,
            _ => Self::Foreground,
        }
    }

    /// A far whistle is quieter, matching its subtler impact.
    pub(crate) fn whistle_volume(self) -> f32 {
        match self {
            Self::Far => 34.0,
            Self::Mid => 46.0,
            Self::Near => 56.0,
            Self::Foreground => 62.0,
        }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Closed,
    PickCity,
    Preview { city: [f32; 2] },
}

fn random_estimate_threshold_tenths() -> u32 {
    TARGET_ESTIMATE_MIN_TENTHS + pick(TARGET_ESTIMATE_THRESHOLD_CHOICES) as u32
}

pub(crate) fn configure(enabled: bool) {
    ENABLED.store(enabled, Relaxed);
    if !enabled {
        LAMP_ON.store(false, Relaxed);
        clear_watch_arc();
        visual::clear_interrupted_warning();
    }
}

pub(crate) fn set_easy_lanyard(enabled: bool) {
    lanyard::set_easy(enabled);
}

/// Whether the map-fleet contact lamp should glow.
pub(crate) fn lamp_on() -> bool {
    ENABLED.load(Relaxed) && LAMP_ON.load(Relaxed)
}

/// One city's lamp condition: within the 100 km shelling range and scanned by the ground-mode FCR.
fn lamp_target(origin: [f32; 2], city: [f32; 2], radar: &Radar) -> bool {
    let distance = (origin[0] - city[0]).hypot(origin[1] - city[1]);
    distance.is_finite() && distance <= estimate::range_km() && radar.ground_fcr_scans(origin, city)
}

/// The profile's live location vector (`m_locations`), or `None` when unreadable.
///
/// # Safety
/// Call on the game thread during the live strategic map. The returned slice bounds are only
/// valid for the current callback.
unsafe fn profile_locations() -> Option<Range<usize>> {
    let get_profile: GetProfileFn = std::mem::transmute(GET_PROFILE);
    let profile = get_profile();
    if !plausible(profile) {
        return None;
    }
    let base = profile + offset_of!(Profile, locations);
    let begin = rd::<usize>(base)?;
    let end = rd::<usize>(base + size_of::<usize>())?;
    let bytes = end.checked_sub(begin)?;
    (plausible(begin)
        && bytes.is_multiple_of(size_of::<usize>())
        && bytes / size_of::<usize>() <= MAX_PROFILE_LOCATIONS
        && (bytes == 0 || readable_span(begin, bytes)))
    .then_some(begin..end)
}

/// The profile Location at `city`, or `None` if it is no longer in the live city list.
///
/// # Safety
/// Call on the game thread during the live strategic map.
unsafe fn city_location(city: [f32; 2]) -> Option<usize> {
    let locations = profile_locations()?;
    for slot in locations.step_by(size_of::<usize>()) {
        let location: usize = read(slot);
        if !plausible(location)
            || !readable_span(location, MAP_POSITION + size_of::<[f32; 2]>())
            || read::<u16>(location + NODE_CODE) != LOCATION_CLASS
        {
            continue;
        }
        let position: [f32; 2] = read(location + MAP_POSITION);
        if position.iter().all(|value| value.is_finite())
            && (position[0] - city[0]).abs() <= 0.01
            && (position[1] - city[1]).abs() <= 0.01
        {
            return Some(location);
        }
    }
    None
}

/// Arms the 1000-launched-shell city denial event through hf_events for the target city.
///
/// # Safety
/// Call on the game thread with `city` the target coordinates captured by the barrage.
unsafe fn trigger_city_event(city: [f32; 2]) {
    let Some(location) = city_location(city) else {
        log::warn!("CCU: city event skipped: no live Location at {city:?}");
        return;
    };
    let scheduled = crate::hf_events::schedule_city_event(location, CITY_EVENT_TRIGGER);
    log::info!(
        "CCU: city retaliation at {city:?} after {CITY_EVENT_ROUNDS} launched shells: {}",
        if scheduled {
            "scheduled"
        } else {
            "not scheduled"
        }
    );
}

/// Whether any profile city is within 100 km and scanned by the selected fleet's ground-mode FCR.
/// Independent of the shelling menu and of the selected target.
///
/// # Safety
/// Call on the game thread during the live strategic map.
unsafe fn lamp_contact() -> bool {
    let fleet: usize = read(PLAYER_ESCADRA);
    let Some((origin, radar)) = fleet_radar_snapshot(fleet) else {
        return false;
    };
    if !radar.on || !radar.ground_on || radar.fcr_range_km.min(radar.detection_range_km) <= 0.0 {
        return false;
    }
    let Some(locations) = profile_locations() else {
        return false;
    };
    for slot in locations.step_by(size_of::<usize>()) {
        let location: usize = read(slot);
        if !plausible(location)
            || !readable_span(location, MAP_POSITION + size_of::<[f32; 2]>())
            || read::<u16>(location + NODE_CODE) != LOCATION_CLASS
        {
            continue;
        }
        let city: [f32; 2] = read(location + MAP_POSITION);
        if city.iter().all(|coordinate| coordinate.is_finite()) && lamp_target(origin, city, &radar)
        {
            return true;
        }
    }
    false
}

/// Refreshes the contact lamp at most every [`LAMP_REFRESH_MS`] while the map is active.
///
/// # Safety
/// Call on the game thread with the campaign map live.
unsafe fn refresh_lamp(active: bool) {
    if !active {
        LAMP_ON.store(false, Relaxed);
        if let Ok(mut last) = LAMP_REFRESH.try_lock() {
            *last = None;
        }
        return;
    }
    let now = Instant::now();
    let Ok(mut last) = LAMP_REFRESH.try_lock() else {
        return;
    };
    if last.is_some_and(|at| now.duration_since(at).as_millis() < LAMP_REFRESH_MS.into()) {
        return;
    }
    *last = Some(now);
    drop(last);
    LAMP_ON.store(lamp_contact(), Relaxed);
}

/// Shipworks uses the same distance-only balance model as the campaign map.
const TEST_MAX_FLEETS: usize = 16;
const TEST_MAX_ROUNDS: u32 = 10_000;

// `ShellingApi` / `ShellingPreview` (`hf_ccu_shelling_v2`) are shared with ACES through
// `hf_mod_support::shelling` with explicit `abi_version`/`struct_size` headers and layout assertions.

/// # Safety
/// `out` must point to writable caller storage for one `ShellingPreview` whose `abi_version` and
/// `struct_size` header fields are initialized by the caller.
unsafe extern "C" fn test_preview(distance_km: f32, rounds: u32, out: *mut ShellingPreview) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        test_preview_inner(distance_km, rounds, out)
    }))
    .unwrap_or(0)
}

unsafe fn test_preview_inner(distance_km: f32, rounds: u32, out: *mut ShellingPreview) -> u8 {
    if out.is_null()
        || !readable_span(out as usize, size_of::<ShellingPreview>())
        || !writable_span(out as usize, size_of::<ShellingPreview>())
    {
        return 0;
    }
    // SAFETY: header span readability verified above; raw scalar header reads only, no reference
    // to the caller's buffer formed until abi_version and struct_size are validated.
    let base = out as *mut u8;
    let abi_version = base.cast::<u32>().read_unaligned();
    let struct_size = base.add(4).cast::<u32>().read_unaligned();
    if abi_version != SHELLING_ABI_VERSION || struct_size < size_of::<ShellingPreview>() as u32 {
        return 0;
    }
    let Some(preview) = compute_preview(distance_km, rounds) else {
        return 0;
    };
    let status = preview.status;
    // SAFETY: `out` was verified writable for a full ShellingPreview and header matches.
    out.write_unaligned(preview);
    status
}

fn compute_preview(distance_km: f32, rounds: u32) -> Option<ShellingPreview> {
    if !distance_km.is_finite() || distance_km < 0.0 || rounds == 0 {
        return None;
    }
    let solution = estimate::estimate(distance_km, rounds, 1.0, 0.0, false)?;
    let range_km = estimate::range_km();
    Some(match solution {
        Estimate::OutOfRange {
            distance_km,
            range_km,
        } => ShellingPreview {
            status: 1,
            distance_km,
            range_km,
            first_impact_minutes: 0.0,
            expected_hits: 0.0,
            any_hit_percent: 0.0,
            ..ShellingPreview::EMPTY
        },
        Estimate::InRange {
            first_impact_minutes,
            expected_hits,
            any_hit_percent,
            ..
        } => ShellingPreview {
            status: 2,
            distance_km,
            range_km,
            first_impact_minutes,
            expected_hits,
            any_hit_percent,
            ..ShellingPreview::EMPTY
        },
    })
}

/// Exact legacy `hf_ccu_shelling_v1` preview record (32 bytes on x86_64, no header). Kept so
/// older ACES releases keep working against new CCU; field values come from [`compute_preview`].
#[repr(C)]
pub struct LegacyShellingPreview {
    pub status: u8,
    pub reserved: [u8; 3],
    pub distance_km: f32,
    pub range_km: f32,
    pub first_impact_minutes: f32,
    pub expected_hits: f64,
    pub any_hit_percent: f64,
}

/// Exact legacy `hf_ccu_shelling_v1` table (16 bytes on x86_64, two function pointers).
#[repr(C)]
pub struct LegacyShellingApi {
    pub preview: unsafe extern "C" fn(f32, u32, *mut LegacyShellingPreview) -> u8,
    pub start: StartFn,
}

const _: () = {
    assert!(size_of::<LegacyShellingPreview>() == 32);
    assert!(offset_of!(LegacyShellingPreview, status) == 0);
    assert!(offset_of!(LegacyShellingPreview, reserved) == 1);
    assert!(offset_of!(LegacyShellingPreview, distance_km) == 4);
    assert!(offset_of!(LegacyShellingPreview, range_km) == 8);
    assert!(offset_of!(LegacyShellingPreview, first_impact_minutes) == 12);
    assert!(offset_of!(LegacyShellingPreview, expected_hits) == 16);
    assert!(offset_of!(LegacyShellingPreview, any_hit_percent) == 24);
    assert!(size_of::<LegacyShellingApi>() == 16);
    assert!(offset_of!(LegacyShellingApi, preview) == 0);
    assert!(offset_of!(LegacyShellingApi, start) == 8);
};

unsafe extern "C" fn test_preview_v1(
    distance_km: f32,
    rounds: u32,
    out: *mut LegacyShellingPreview,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        test_preview_v1_inner(distance_km, rounds, out)
    }))
    .unwrap_or(0)
}

unsafe fn test_preview_v1_inner(
    distance_km: f32,
    rounds: u32,
    out: *mut LegacyShellingPreview,
) -> u8 {
    if out.is_null()
        || !readable_span(out as usize, size_of::<LegacyShellingPreview>())
        || !writable_span(out as usize, size_of::<LegacyShellingPreview>())
    {
        return 0;
    }
    let Some(preview) = compute_preview(distance_km, rounds) else {
        return 0;
    };
    let legacy = LegacyShellingPreview {
        status: preview.status,
        reserved: [0; 3],
        distance_km: preview.distance_km,
        range_km: preview.range_km,
        first_impact_minutes: preview.first_impact_minutes,
        expected_hits: preview.expected_hits,
        any_hit_percent: preview.any_hit_percent,
    };
    let status = legacy.status;
    // SAFETY: `out` verified writable for one 32-byte LegacyShellingPreview above.
    out.write_unaligned(legacy);
    status
}

/// Stage a spectator shelling raid against borrowed Shipworks fleets.
///
/// # Safety
/// `fleets` points to `count` live Escadra pointers on the game thread at FIGHT's
/// level-load seam. The raid copies its own Links and never retains this slice.
unsafe extern "C" fn test_start(
    fleets: *const usize,
    count: usize,
    rounds: u32,
    distance_km: f32,
    seed: u64,
    incoming_direction: f32,
    target_side: f32,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        test_start_inner(
            fleets,
            count,
            rounds,
            distance_km,
            seed,
            incoming_direction,
            target_side,
        )
    }))
    .unwrap_or(0)
}

unsafe fn test_start_inner(
    fleets: *const usize,
    count: usize,
    rounds: u32,
    distance_km: f32,
    seed: u64,
    incoming_direction: f32,
    target_side: f32,
) -> u8 {
    if fleets.is_null()
        || count == 0
        || count > TEST_MAX_FLEETS
        || !readable_span(fleets as usize, count * size_of::<usize>())
        || rounds == 0
        || rounds > TEST_MAX_ROUNDS
        || !distance_km.is_finite()
        || distance_km < 0.0
    {
        return 0;
    }
    let fleets = std::slice::from_raw_parts(fleets, count);
    log::info!(
        "CCU: Shipworks shelling test: {rounds} rounds at {distance_km:.0} km, {} target fleets",
        fleets.len()
    );
    let shot = estimate::RoundShot {
        launch_clock: 0.0,
        impact_clock: estimate::flight_seconds(distance_km) / SECONDS_PER_HOUR,
        distance_km,
        speed_kmh: 0.0,
        hit_multiplier: 1.0,
        target_airborne: false,
    };
    encounter::start_from_test(
        fleets,
        encounter::Bombardment {
            shots: vec![shot; rounds as usize],
            seed,
            barrels: 6,
            incoming_direction,
            target_side,
            campaign: false,
        },
    )
    .into()
}

static SHELLING_API: ShellingApi = ShellingApi {
    abi_version: SHELLING_ABI_VERSION,
    struct_size: size_of::<ShellingApi>() as u32,
    preview: test_preview,
    start: test_start,
};

/// Versioned cross-mod entry point. Returns null while CCU is disabled; ACES validates
/// `abi_version` and `struct_size` before reading any function pointer.
#[no_mangle]
pub extern "C" fn hf_ccu_shelling_v2() -> *const ShellingApi {
    if ENABLED.load(Relaxed) {
        &SHELLING_API
    } else {
        std::ptr::null()
    }
}

static LEGACY_SHELLING_API: LegacyShellingApi = LegacyShellingApi {
    preview: test_preview_v1,
    start: test_start,
};

/// Legacy unheadered entry point retained for older ACES releases (`preview` + `start`, with the
/// original 32-byte `ShellingPreview` layout and semantics). Returns null while CCU is disabled.
#[no_mangle]
pub extern "C" fn hf_ccu_shelling_v1() -> *const LegacyShellingApi {
    if ENABLED.load(Relaxed) {
        &LEGACY_SHELLING_API
    } else {
        std::ptr::null()
    }
}

fn clear_watch_arc() {
    WATCH_ARC_ACTIVE.store(false, Relaxed);
}

/// Angle of one minute position on the watch dial (0 = 12 o'clock, advancing clockwise), wrapped
/// to `[-π, π]` using the same native Gfx_DrawArcRing convention as the hour-hand alert sector
/// (angle 0 points at 6 o'clock).
fn watch_minute_angle(minutes: f32) -> f32 {
    let minute_fraction = minutes.rem_euclid(60.0) / 60.0;
    let mut angle = minute_fraction * std::f32::consts::TAU + std::f32::consts::PI;
    while angle > std::f32::consts::PI {
        angle -= std::f32::consts::TAU;
    }
    while angle < -std::f32::consts::PI {
        angle += std::f32::consts::TAU;
    }
    angle
}

/// Sets `floatParam1` on the map HUD shader. The native `MAPMODE_CLOCK_HR` alert branch mutes it
/// to `0.0` for its overlay draw and restores `1.0` afterwards; matching that prevents the
/// previous marker body's value from tinting our arc/ticks.
unsafe fn set_map_hud_float(value: f32) {
    let Some(shader) = rd::<usize>(MAP_HUD_SHADER) else {
        return;
    };
    if !plausible(shader) {
        return;
    }
    let Some(property) = rd::<usize>(shader + 0x1c0) else {
        return;
    };
    if !plausible(property) {
        return;
    }
    let set: unsafe extern "win64" fn(usize, *const f32) = std::mem::transmute(PROPERTY_SET_FLOAT);
    set(property, &value);
}

/// Caches the selected escadra's active-barrage landing end (or, while a queued preview has a
/// target city and selected rounds, the projected landing end if fired now) for the watch render
/// hook. The arc is strictly per-escadra: switching selection swaps or removes it, and finished
/// barrages draw nothing while waiting for other same-city barrages or after landing.
unsafe fn refresh_watch_arc(menu: &Menu, fleet: Option<&Fleet>, clock: f64) {
    if !ENABLED.load(Relaxed) || !clock.is_finite() {
        clear_watch_arc();
        return;
    }
    let Some(selected) = current_selected_identity() else {
        clear_watch_arc();
        return;
    };
    let Some(state) = menu.state(selected) else {
        clear_watch_arc();
        return;
    };
    let end = if let Some(barrage) = state.barrage.as_ref() {
        match barrage.landing_window() {
            Some((_, end)) if end.is_finite() && end > clock => Some(end),
            _ => None,
        }
    } else if let (Some(fleet), Phase::Preview { city }) = (fleet, state.phase) {
        let rounds = state.planned;
        let distance = (fleet.position[0] - city[0]).hypot(fleet.position[1] - city[1]);
        let target_airborne = strike::garrison_airborne(city);
        let can_shell = rounds != 0
            && distance.is_finite()
            && target_in_range(fleet.position, city)
            && !too_fast(fleet.speed_mps)
            && matches!(
                estimate(
                    distance,
                    rounds,
                    fleet
                        .radar
                        .hit_multiplier(fleet.position, city, target_airborne),
                    speed_kmh(fleet.speed_mps),
                    target_airborne,
                ),
                Some(Estimate::InRange { .. })
            );
        if !can_shell {
            None
        } else {
            let firing_seconds = fleet.battery.firing_seconds(rounds);
            let duration_seconds = firing_seconds + estimate::flight_seconds(distance);
            let end = clock + duration_seconds / SECONDS_PER_HOUR;
            (duration_seconds.is_finite() && duration_seconds > 0.0 && end.is_finite())
                .then_some(end)
                .filter(|&end| end > clock)
        }
    } else {
        None
    };
    let Some(end) = end else {
        clear_watch_arc();
        return;
    };
    WATCH_ARC_END_CLOCK_BITS.store(end.to_bits(), Relaxed);
    WATCH_ARC_ACTIVE.store(true, Relaxed);
}

/// Called from the `MAPMODE_CLOCK_HR` render branch with the watch element in `RCX`. Draws only
/// discrete outer-ring minute ticks from the current minute to the selected escadra's shelling
/// end time, inside the 160x160 watch gauge (radii <= 80, no overscan). Each tick is either fully
/// on or absent; both the clock minute and remaining time are rounded to whole minutes.
unsafe extern "C" fn on_clock_hr_render(element: usize) {
    if catch_unwind(AssertUnwindSafe(|| on_clock_hr_render_inner(element))).is_err() {
        // Never leave the map HUD shader float muted if drawing panicked mid-pass.
        unsafe { set_map_hud_float(1.0) };
        log::error!("CCU: panic caught in clock render hook");
    }
}

unsafe fn on_clock_hr_render_inner(element: usize) {
    if !ENABLED.load(Relaxed) || !WATCH_ARC_ACTIVE.load(Relaxed) || read::<u8>(CAMPAIGN_MAP) == 0 {
        return;
    }
    if !plausible(element)
        || !readable_span(element, WATCH_ARC_ELEMENT_CENTER + size_of::<[f32; 2]>())
    {
        return;
    }
    let end_clock = f64::from_bits(WATCH_ARC_END_CLOCK_BITS.load(Relaxed));
    let now_clock = read::<f64>(CAMPAIGN_HOUR_CLOCK);
    let remaining_hours = end_clock - now_clock;
    if !remaining_hours.is_finite() || remaining_hours <= 0.0 {
        return;
    }
    let time_of_day = read::<f32>(TIME_OF_DAY);
    if !time_of_day.is_finite() {
        return;
    }
    let current_minute = ((time_of_day * 60.0).round() as i64).rem_euclid(60);
    let remaining_minutes = (remaining_hours * WATCH_ARC_FULL_TURN_MINUTES).round() as i64;
    if remaining_minutes <= 0 {
        return;
    }
    let full_turn_minutes = WATCH_ARC_FULL_TURN_MINUTES as i64;
    let base_ticks = remaining_minutes.min(full_turn_minutes);
    let overlap_ticks = (remaining_minutes - full_turn_minutes).clamp(0, full_turn_minutes);
    let draw: unsafe extern "win64" fn(usize, f32, f32, f32, f32, u32, f32, f32, f32, u8) =
        std::mem::transmute(DRAW_ARC_RING);
    let center = element + WATCH_ARC_ELEMENT_CENTER;
    set_map_hud_float(0.0);
    // One discrete tick per whole minute ahead of the rounded current minute.
    for step in 1..=base_ticks {
        let minute = (current_minute + step).rem_euclid(60) as f32;
        let angle = watch_minute_angle(minute);
        draw(
            center,
            WATCH_TICK_RADIUS_OUTER,
            WATCH_TICK_RADIUS_INNER,
            angle - WATCH_TICK_HALF_ANGLE,
            angle + WATCH_TICK_HALF_ANGLE,
            WATCH_TICK_COLOR,
            WATCH_TICK_ANGULAR_STEP,
            WATCH_TICK_ALPHA,
            WATCH_TICK_ALPHA,
            1,
        );
    }
    // Minutes beyond the first hour overlap the same dial positions; draw that pass in a
    // brighter yellow so the overlap is visible instead of silently clamping.
    for step in 1..=overlap_ticks {
        let minute = (current_minute + step).rem_euclid(60) as f32;
        let angle = watch_minute_angle(minute);
        draw(
            center,
            WATCH_TICK_RADIUS_OUTER,
            WATCH_TICK_RADIUS_INNER,
            angle - WATCH_TICK_HALF_ANGLE,
            angle + WATCH_TICK_HALF_ANGLE,
            WATCH_OVERLAP_COLOR,
            WATCH_TICK_ANGULAR_STEP,
            WATCH_TICK_ALPHA,
            WATCH_TICK_ALPHA,
            1,
        );
    }
    set_map_hud_float(1.0);
}

/// Installs the post-simulation map visualization and tactical raid.
///
/// # Safety
/// Call during serialized initialization after verifying the Steam 1.163 image base.
/// The fixed seam must remain mapped; patchy rejects a conflicting patch.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    // Intercept the clock's `Get_Profile_` call: it is the single point every rendered
    // `MAPMODE_CLOCK_HR` element enters, and preserves the element in R15 for our overlay.
    let mut watch_render = Trampoline::new();
    watch_render.bytes(&[0x4c, 0x89, 0xf9]); // mov rcx, r15
    watch_render.absolute_call(on_clock_hr_render as *const ());
    watch_render.absolute_call(GET_PROFILE as *const ());
    watch_render.absolute_jump(WATCH_RENDER_RESUME);
    session
        .detour_trampoline(WATCH_RENDER_HOOK, 5, watch_render)
        .map_err(|error| error.to_string())?;
    let mut map_frame = Trampoline::new();
    map_frame.preserved_call(on_map_frame as *const (), &[], &[], ReturnType::None);
    map_frame.absolute_call(FLUSH as *const ());
    map_frame.relative_jump(MAP_FRAME_SEAM + 5);
    session
        .detour_trampoline(MAP_FRAME_SEAM, 5, map_frame)
        .map_err(|error| error.to_string())?;
    let mut map_overlay = Trampoline::new();
    map_overlay.preserved_call(on_map_overlay_post as *const (), &[], &[], ReturnType::None);
    map_overlay.absolute_call(FLUSH as *const ());
    map_overlay.relative_jump(MAP_OVERLAY_SEAM + 5);
    session
        .detour_trampoline(MAP_OVERLAY_SEAM, 5, map_overlay)
        .map_err(|error| error.to_string())?;
    // Replace the per-fleet stats-recalculation call before the native movement update, then
    // force held fleets' freshly recomputed map speed to 0. On release the same native call
    // naturally restores the fleet's speed from its ships.
    let mut recalc = Trampoline::new();
    recalc.absolute_call(ESCADRA_RECALCULATE_STATS as *const ());
    recalc.preserved_call(
        on_fleet_stats_recalculated as *const (),
        &[0x48, 0x89, 0xf1], // mov rcx, rsi (fleet pointer for the callback)
        &[],
        ReturnType::None,
    );
    recalc.relative_jump(UPDATE_STRATEGIC_FLEET_RECALC_CALL + 5);
    session
        .detour_trampoline(UPDATE_STRATEGIC_FLEET_RECALC_CALL, 5, recalc)
        .map_err(|error| error.to_string())?;
    lanyard::install(session)?;
    encounter::install(session)
}

/// Runs after the map simulation and the map's own draws, before the map's fisheye and CRT
/// post-processes, on the game thread.
unsafe extern "C" fn on_map_frame() {
    if catch_unwind(AssertUnwindSafe(|| on_map_frame_inner())).is_err() {
        log::error!("CCU: panic caught in map render overlay hook");
    }
}

unsafe fn on_map_frame_inner() {
    if !ENABLED.load(Relaxed) || read::<u8>(CAMPAIGN_MAP) == 0 {
        return;
    }
    visual::begin_map_frame();
    // Read/sample the native panel-shake state before the map scene draws; native
    // `Gui_ApplyMapModePanelShake` moves the panels.
    crate::map_overlay::apply_panel_shake_at_render();
    // The overlay belongs to the map screen itself, not to the firing plan, so it is drawn
    // before the menu snapshot and independently of whether a fleet is selected. It keeps its own
    // `map_ready` gate, which keeps it off the intro and every other dialogue scene that renders
    // over the map.
    let selected_id = current_selected_identity();
    let (
        selecting,
        targeting_fleet,
        target_city,
        speed_warning,
        target_card,
        interrupted,
        barrage_running,
    ) = {
        let Ok(menu) = MENU.try_lock() else {
            return;
        };
        if let Some((fleet_id, state)) =
            selected_id.and_then(|fleet| menu.state(fleet).map(|state| (fleet, state)))
        {
            let (targeting, city) = match state.phase {
                Phase::Closed => (None, None),
                Phase::PickCity => (selected_id, None),
                Phase::Preview { city } => (selected_id, Some(city)),
            };
            let speed_warning = match state.phase {
                Phase::Preview { city } => state.speed_warning.filter(|&warned| warned == city),
                _ => None,
            };
            let target_card =
                state
                    .target_city
                    .zip(state.target_selected_at)
                    .map(|(city, selected_at)| {
                        (
                            fleet_id,
                            city,
                            selected_at,
                            state.planned,
                            state.target_estimate_tenths,
                            state.target_estimate_threshold_tenths,
                            state.target_estimate_retyped_at,
                            state.target_estimate_updated_at,
                            state.target_adjust_at,
                        )
                    });
            let interrupted = state
                .barrage
                .as_ref()
                .is_some_and(|barrage| barrage.aborted)
                || visual::interrupted_warning_active(fleet_id)
                || state.interrupted_at.is_some_and(|at| {
                    Instant::now().saturating_duration_since(at).as_millis() < NOTICE_MS.into()
                });
            (
                state.selecting(),
                targeting,
                city,
                speed_warning,
                target_card,
                interrupted,
                state.barrage.is_some(),
            )
        } else {
            (false, None, None, None, None, false, false)
        }
    };
    // SAFETY: the seam runs on the game thread with the native renderer active, before the map's
    // fisheye/CRT post-processes. The menu snapshot holds no lock across renderer calls.
    let selected_targeting =
        targeting_fleet.filter(|fleet| map_ready() && read::<usize>(PLAYER_ESCADRA) == fleet.0);
    let selected_fleet = selected_targeting.and_then(|fleet| live_fleet(fleet));
    // The targeting arrow is drawn at the post-ps_main seam (`on_map_overlay_post`) so its
    // cursor endpoint shares the cursor's unwarped screen space, matching native MISSILE_MARK.
    // The shelling radius around the fleet the selection belongs to follows the native
    // `displayLables` player range circles: red while the target is out of reach, white once it
    // is inside the range.
    if selecting {
        if let Some(fleet) = selected_fleet {
            let range = estimate::range_km();
            if let Some(centre) = visual::range_circle_centre(fleet) {
                let in_range = match target_city {
                    // A picked city: the ring says whether its firing solution is in range.
                    Some(city) => visual::target_screen_position(city)
                        .is_some_and(|tip| visual::ring_contains(centre, range, tip)),
                    // Still picking: red only while the arrow reaches outside the ring.
                    None => visual::cursor_pre_fisheye_tip()
                        .is_some_and(|tip| visual::ring_contains(centre, range, tip)),
                };
                visual::draw_range_ring(centre, range, in_range);
            }
        }
    }
    // The targeting arrow is drawn in the same pre-fisheye target as the white marker and the
    // range ring, so `ps_fisheye` warps it with them; its cursor tip is inverse-mapped back into
    // this target so it still lands exactly on the unwarped cursor.
    draw_overlay_arrow();
    // Terminal card next to the selected artillery target. Its typewriter state follows the
    // selection instant and only advances at the two closest zoom levels. The estimate holds
    // while the player is adjusting shell count, then updates only when it differs from the
    // shown value by a fresh random 1.1..=2.4-hit deadband; the static labels never retype, and
    // the damage-face count follows every full 1000 planned shells. `CIV.DMG:` and faces are
    // shown and start animating only once the target is in range and at least 1000 shells are
    // selected; dropping below 1000 runs the reverse decode-away animation.
    if let Some((
        fleet_id,
        city,
        selected_at,
        planned,
        mut displayed_tenths,
        threshold_tenths,
        retyped_at,
        updated_at,
        adjusted_at,
    )) = target_card
    {
        let mut retyped_at = retyped_at;
        let target_airborne = strike::garrison_airborne(city);
        if !barrage_running {
            if let Some(fleet) = selected_fleet {
                let candidate = target_estimated_hits_tenths(fleet, city, planned, target_airborne);
                let now = Instant::now();
                let settled = adjusted_at
                    .is_none_or(|at| now.saturating_duration_since(at) >= TARGET_ESTIMATE_SETTLE);
                let cooldown_ready = updated_at.is_none_or(|at| {
                    now.saturating_duration_since(at) >= TARGET_ESTIMATE_RERENDER_COOLDOWN
                });
                if settled
                    && cooldown_ready
                    && candidate.abs_diff(displayed_tenths) >= threshold_tenths
                {
                    if let (Some(identity), Ok(mut menu)) = (selected_id, MENU.try_lock()) {
                        if let Some(state) = menu.escadras.get_mut(&identity) {
                            if state.target_city == Some(city)
                                && state.target_selected_at == Some(selected_at)
                                && state.barrage.is_none()
                            {
                                state.target_estimate_tenths = candidate;
                                state.target_estimate_threshold_tenths =
                                    random_estimate_threshold_tenths();
                                state.target_estimate_retyped_at = Some(now);
                                state.target_estimate_updated_at = Some(now);
                                displayed_tenths = candidate;
                                retyped_at = Some(now);
                            }
                        }
                    }
                }
            }
        }
        let range_state = selected_fleet
            .and_then(|fleet| fleet_radar_snapshot(fleet))
            .map(|(position, _)| target_in_range(position, city));
        let in_range = range_state == Some(true);
        let out_of_range = !barrage_running && range_state == Some(false);
        let card_warning = if out_of_range {
            visual::CardWarning::OutOfRange
        } else if speed_warning.is_some() {
            visual::CardWarning::TooFast
        } else {
            visual::CardWarning::None
        };
        let show_civ_damage = in_range && planned >= SHELLS_PER_FACE;
        visual::draw_target_card(
            fleet_id,
            city,
            selected_at,
            displayed_tenths,
            retyped_at,
            show_civ_damage.then_some(planned / SHELLS_PER_FACE),
            card_warning,
            interrupted,
        );
    }
    // Every fleet's barrage visualization continues even while another fleet is selected.
    let clock = read(CAMPAIGN_HOUR_CLOCK);
    for fleet in visual::active_fleets() {
        let marker = firing_fleet_marker(fleet);
        visual::draw_with_clock_for(fleet, clock, marker);
    }
    // Linger the interruption warning after the target card / visualization has gone.
    if map_ready() {
        visual::draw_lingering_interrupted_warning();
    }
}

/// Runs after `ps_main` and the `MAPMODE_FLEET` re-draw, before that flush. Draws the lanyard in
/// raw post-`ps_main` screen coordinates; the map-anchored shelling arrow is drawn pre-fisheye in
/// `on_map_frame`.
unsafe extern "C" fn on_map_overlay_post() {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !ENABLED.load(Relaxed) || read::<u8>(CAMPAIGN_MAP) == 0 {
            return;
        }
        lanyard::draw();
    }));
}

unsafe fn draw_overlay_arrow() {
    let selected_id = current_selected_identity();
    let arrow = {
        let Ok(menu) = MENU.try_lock() else {
            return;
        };
        let Some(identity) = selected_id else {
            return;
        };
        let Some(state) = menu.state(identity) else {
            return;
        };
        match state.phase {
            Phase::PickCity => Some((identity, None)),
            Phase::Preview { city } => Some((identity, Some(city))),
            Phase::Closed => None,
        }
    };
    let Some((fleet, target_city)) = arrow
        .filter(|(fleet, _)| map_ready() && read::<usize>(PLAYER_ESCADRA) == fleet.0)
        .and_then(|(fleet, city)| live_fleet(fleet).map(|live| (live, city)))
    else {
        return;
    };
    let Some(origin) = visual::marker_screen_position(fleet) else {
        return;
    };
    match target_city.and_then(|city| visual::target_screen_position(city)) {
        Some(tip) => visual::draw_arrow(origin, tip),
        None => visual::draw_targeting_arrow(origin),
    }
}

/// The current profile's bounded fleet pointer slot range.
///
/// # Safety
/// Call from a live campaign callback. Use the range only in this callback, before any native
/// operation that could replace or mutate the fleet vector.
unsafe fn campaign_fleet_slots() -> Option<Range<usize>> {
    let get_profile: GetProfileFn = std::mem::transmute(GET_PROFILE);
    let profile = get_profile();
    if !plausible(profile) {
        return None;
    }
    let begin = rd::<usize>(profile + PROFILE_FLEETS_BEGIN)?;
    let end = rd::<usize>(profile + PROFILE_FLEETS_END)?;
    let bytes = end.checked_sub(begin)?;
    (plausible(begin)
        && bytes.is_multiple_of(size_of::<usize>())
        && bytes / size_of::<usize>() <= MAX_PROFILE_FLEETS
        && (bytes == 0 || readable_span(begin, bytes)))
    .then_some(begin..end)
}

/// Read the original battery's drawn marker (world position and high-zoom parallax depth), not
/// the newly selected fleet's marker.
///
/// Uses `visual::drawn_fleet_marker` (`fleet + 0x150` when zoomed out, flagship body in high
/// zoom) so the targeting arrow and shell launch origins agree on the drawn white fleet marker.
/// The range ring instead follows the native `displayLables` range-circle centre.
///
/// # Safety
/// Called on the live map seam. Revalidate against the current selection or campaign roster
/// before reading the captured address; only scalar position/depth is returned to the visual plan.
unsafe fn firing_fleet_marker(identity: (usize, i64)) -> Option<visual::FleetMarker> {
    let fleet = live_fleet(identity)?;
    visual::drawn_fleet_marker(fleet)
}

/// The live escadra behind a planned fleet identity, or `None` once it is gone or no longer part of
/// the selection or the campaign roster. The pointer stays game-owned and is only valid for the
/// current callback.
///
/// # Safety
/// Called on the live map seam; revalidate the identity before every read.
unsafe fn live_fleet((fleet, id): FleetId) -> Option<usize> {
    if read::<usize>(PLAYER_ESCADRA) != fleet
        && !campaign_fleet_slots()?
            .step_by(size_of::<usize>())
            .any(|slot| read::<usize>(slot) == fleet)
    {
        return None;
    }
    (plausible(fleet)
        && readable_span(fleet, ESCADRA_READ_SPAN)
        && read::<u16>(fleet + NODE_CODE) == ESCADRA_CLASS
        && read::<i64>(fleet + offset_of!(Node, id)) == id)
        .then_some(fleet)
}

/// The current selected fleet's session identity, with only cheap class/span checks. UI callers use
/// it to look up that escadra's own shelling state without doing battery/radar work.
///
/// # Safety
/// Call on the game thread during the live strategic map.
unsafe fn current_selected_identity() -> Option<FleetId> {
    let fleet: usize = read(PLAYER_ESCADRA);
    (plausible(fleet)
        && readable_span(fleet, ESCADRA_READ_SPAN)
        && read::<u16>(fleet + NODE_CODE) == ESCADRA_CLASS)
        .then(|| (fleet, read::<i64>(fleet + offset_of!(Node, id))))
}

pub(crate) unsafe fn map_ready() -> bool {
    // SAFETY: fixed image globals for Steam 1.163. The game-thread caller serializes UI access.
    // `MAP_TARGET_TOOL` is the missile-aiming latch, not a dialogue: the panels stay on screen
    // while it is set, so it must not hide the overlay. `ACTIVE_DIALOG` is a drag-capture element,
    // also not a dialogue; clicks over the overlay are handled by the input hook.
    read::<u8>(CAMPAIGN_MAP) != 0
        && read::<u8>(MAP_DIALOGUE) == 0
        && read::<u8>(IN_COMBAT) == 0
        && read::<u8>(MAP_DETACH) == 0
        && read::<u8>(SCENE_FLAGS[2]) == 0
}

fn remaining(barrage: &Barrage, clock: f64) -> Option<f64> {
    let start_clock = barrage.start_clock?;
    (clock.is_finite() && clock >= start_clock).then_some(
        barrage.firing_seconds + barrage.flight_seconds - (clock - start_clock) * SECONDS_PER_HOUR,
    )
}

struct ActiveShelling {
    owner: FleetId,
    city: [f32; 2],
}

/// Whether `fleet` is a live player-side escadra, returning its stable identity.
///
/// # Safety
/// Call on the game thread with a map object pointer from the live campaign roster or a native
/// map-tick callback.
unsafe fn player_fleet_identity(fleet: usize) -> Option<FleetId> {
    if !plausible(fleet)
        || !readable_span(fleet, ESCADRA_READ_SPAN)
        || read::<u16>(fleet + NODE_CODE) != ESCADRA_CLASS
    {
        return None;
    }
    let side = strike::side_of(fleet);
    if !side.is_finite() || side <= 0.0 {
        return None;
    }
    Some((fleet, read::<i64>(fleet + offset_of!(Node, id))))
}

/// Clears every held fleet, e.g. on an off-map transition, clock jump or reset. No speed write
/// is needed: the next native aggregate-stat recomputation restores the fleet's natural speed.
unsafe fn release_all_entry_holds() {
    let mut holds = match ENTRY_HOLDS.lock() {
        Ok(holds) => holds,
        Err(poisoned) => poisoned.into_inner(),
    };
    holds.targets.clear();
    holds.held.clear();
    ENTRY_HOLD_DIALOGUE_PENDING.store(false, Relaxed);
}

/// Minimum distance from `point` to the closed segment `[start, end]`.
fn segment_point_distance(start: [f32; 2], end: [f32; 2], point: [f32; 2]) -> f32 {
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    let length_sq = dx * dx + dy * dy;
    if !length_sq.is_finite() || length_sq <= 1e-6 {
        return (point[0] - start[0]).hypot(point[1] - start[1]);
    }
    let t = (((point[0] - start[0]) * dx + (point[1] - start[1]) * dy) / length_sq).clamp(0.0, 1.0);
    (point[0] - (start[0] + dx * t)).hypot(point[1] - (start[1] + dy * t))
}

/// Whether the city under `target.city` is shelled by someone other than `identity` and lies within
/// `ENTRY_HOLD_RADIUS_KM` of `position`, and the fleet is still moving toward the city rather than
/// flying past or leaving.
///
/// Geometry (audit H3): a fleet whose destination lies inside the hold zone stays held (including a
/// stationary fleet already inside the zone with no move displacement). When the destination lies
/// outside the zone (a different city 300 km away, for example), hold only if the movement segment
/// `[position, destination]` actually gets meaningfully closer to the city than `position` — by at
/// least `ENTRY_HOLD_APPROACH_MARGIN_KM` — and allow tangential fly-by/escape segments to pass. A
/// fleet whose move destination is unreadable fails closed (stays held). A fleet that is itself
/// shelling that city keeps its own close-range handoff.
fn entry_hold_blocks(
    targets: &[ActiveShelling],
    identity: FleetId,
    position: [f32; 2],
    target_position: Option<[f32; 2]>,
) -> bool {
    targets.iter().any(|target| {
        if target.owner == identity
            || targets
                .iter()
                .any(|own| own.owner == identity && same_shelling_city(own.city, target.city))
        {
            return false;
        }
        let distance = (position[0] - target.city[0]).hypot(position[1] - target.city[1]);
        if !distance.is_finite() || distance > ENTRY_HOLD_RADIUS_KM {
            return false;
        }
        let Some(destination) = target_position.filter(|dest| dest.iter().all(|v| v.is_finite()))
        else {
            // If the move destination is unreadable, fail safe by keeping the hold.
            return true;
        };
        let destination_distance =
            (destination[0] - target.city[0]).hypot(destination[1] - target.city[1]);
        if destination_distance.is_finite() && destination_distance <= ENTRY_HOLD_RADIUS_KM {
            return true;
        }
        let closest = segment_point_distance(position, destination, target.city);
        closest.is_finite() && closest + ENTRY_HOLD_APPROACH_MARGIN_KM < distance
    })
}

/// Runs immediately after `Escadra_RecalculateAggregateStats` for one fleet inside
/// `UpdateStrategicFleet`, before the native movement update consumes `m_velocity`. This is the
/// authoritative 20 km entry-hold check: it runs on every native map tick even under time acceleration.
///
/// # Safety
/// Called by the installed call-site trampoline on the game thread with `RSI` = the fleet pointer.
unsafe extern "C" fn on_fleet_stats_recalculated(fleet: usize) {
    if !ENABLED.load(Relaxed) || fleet == 0 {
        return;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let Some(identity) = player_fleet_identity(fleet) else {
            return;
        };
        let Ok(mut holds) = ENTRY_HOLDS.try_lock() else {
            return;
        };
        if holds.targets.is_empty() {
            if !holds.held.is_empty() {
                let released: Vec<FleetId> = holds.held.keys().copied().collect();
                holds.held.clear();
                for identity in released {
                    log::info!(
                        "CCU: resuming escadra {:#x}/{}: no city under another escadra's barrage",
                        identity.0,
                        identity.1
                    );
                }
            }
            return;
        }
        let position: [f32; 2] = read(fleet + MAP_POSITION);
        if !position.iter().all(|coordinate| coordinate.is_finite()) {
            return;
        }
        let target_position = rd::<[f32; 2]>(fleet + MAP_TARGET_POSITION)
            .filter(|destination| destination.iter().all(|coordinate| coordinate.is_finite()));
        let blocked = entry_hold_blocks(&holds.targets, identity, position, target_position);
        if blocked {
            if holds.held.insert(identity, ()).is_none() {
                ENTRY_HOLD_DIALOGUE_PENDING.store(true, Relaxed);
                log::info!(
                    "CCU: holding escadra {:#x}/{} at {:.0} km: city under another escadra's barrage",
                    identity.0,
                    identity.1,
                    ENTRY_HOLD_RADIUS_KM
                );
            }
            if writable_span(fleet + MAP_SPEED, size_of::<f32>()) {
                ((fleet + MAP_SPEED) as *mut f32).write_volatile(0.0);
            }
        } else if holds.held.remove(&identity).is_some() {
            log::info!(
                "CCU: resuming escadra {:#x}/{}: moving away or shelling ended",
                identity.0,
                identity.1
            );
        }
    }));
    if outcome.is_err() {
        log::error!("CCU: caught a panic while updating a held escadra");
    }
}

fn active_shelling_targets(menu: &Menu, clock: f64) -> Vec<ActiveShelling> {
    menu.escadras
        .iter()
        .filter_map(|(&owner, state)| {
            let barrage = state.barrage.as_ref()?;
            remaining(barrage, clock)
                .is_some_and(|left| left > 0.0)
                .then_some(ActiveShelling {
                    owner,
                    city: barrage.city,
                })
        })
        .collect()
}

/// Refreshes the active-barrage target snapshot used by the per-fleet native hold hook. The
/// per-fleet checks themselves run inside `UpdateStrategicFleet` so time compression cannot skip
/// the hold radius between GUI ticks.
///
/// # Safety
/// Call on the game thread while `menu` reflects the live campaign roster.
unsafe fn refresh_entry_hold_targets(menu: &Menu, clock: f64) {
    let targets = active_shelling_targets(menu, clock);
    let Ok(mut holds) = ENTRY_HOLDS.try_lock() else {
        return;
    };
    holds.targets = targets;
}

/// Shows Pyotr's one-answer hold notice on the live map through the hf_events runtime. Pending
/// stays armed while the map is not ready so an open native screen is never overwritten.
///
/// # Safety
/// Call on the game thread with the campaign map live.
unsafe fn show_entry_hold_dialogue() {
    if !ENTRY_HOLD_DIALOGUE_PENDING.load(Relaxed) || !map_ready() {
        return;
    }
    if !ENTRY_HOLD_DIALOGUE_PENDING.swap(false, Relaxed) {
        return;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        crate::hf_events::show_event(c"city_under_bombardment")
    }));
    match outcome {
        Ok(true) => log::info!("CCU: hf_events displayed Pyotr city-under-bombardment notice"),
        Ok(false) => log::warn!(
            "CCU: hf_events could not show `city_under_bombardment`; is the pack staged?"
        ),
        Err(_) => log::error!("CCU: caught a panic while showing city-under-bombardment dialogue"),
    }
}

/// Current launch-time accuracy parameters for `barrage`: live distance, firing speed in km/h
/// and FCR multiplier in the target's current domain. Falls back to the drawn firing origin with
/// no fire control if the fleet snapshot cannot be read.
///
/// # Safety
/// Called on the game thread with `barrage.fleet` revalidated as a live escadra.
unsafe fn launch_solution(barrage: &Barrage, target_airborne: bool) -> (f32, f64, f64) {
    if let Some(fleet) = live_fleet(barrage.fleet) {
        if let Some((position, radar)) = fleet_radar_snapshot(fleet) {
            let distance = (position[0] - barrage.city[0]).hypot(position[1] - barrage.city[1]);
            let speed_mps: f32 = read(fleet + MAP_SPEED);
            let multiplier = radar.hit_multiplier(position, barrage.city, target_airborne);
            return (distance, speed_kmh(speed_mps), multiplier);
        }
    }
    let distance = (barrage.origin[0] - barrage.city[0]).hypot(barrage.origin[1] - barrage.city[1]);
    (distance, 0.0, 1.0)
}

/// # Safety
/// Called on the game thread for the current barrage. No stock pointer survives
/// the callback; the profile identity is checked before each debit.
unsafe fn charge_launched(barrage: &mut Barrage, clock: f64) -> bool {
    let Some(start) = barrage.start_clock else {
        return true;
    };
    if !clock.is_finite() || clock < start {
        return false;
    }
    // Mid-flight scrambles still update the target state stored on rounds that have not impacted
    // yet; once a round reaches its impact clock that snapshot is frozen.
    if barrage.shots.iter().any(|shot| clock < shot.impact_clock) {
        let airborne = strike::garrison_airborne(barrage.city);
        for shot in &mut barrage.shots {
            if clock < shot.impact_clock {
                shot.target_airborne = airborne;
            }
        }
    }
    let elapsed = (clock - start) * SECONDS_PER_HOUR;
    let period = barrage.firing_seconds / f64::from(barrage.rounds);
    let launched = estimate::launched_rounds(elapsed, period, barrage.rounds);
    let debit = launched.saturating_sub(barrage.spent_rounds);
    if debit == 0 {
        return true;
    }
    if hgbb_stock::spend(barrage.profile, debit).is_none() {
        return false;
    }
    let target_airborne = strike::garrison_airborne(barrage.city);
    let (distance_km, speed_kmh, hit_multiplier) = launch_solution(barrage, target_airborne);
    let impact_clock = clock + estimate::flight_seconds(distance_km) / SECONDS_PER_HOUR;
    let shot = estimate::RoundShot {
        launch_clock: clock,
        impact_clock,
        distance_km,
        speed_kmh,
        hit_multiplier,
        target_airborne,
    };
    let first_index = barrage.spent_rounds;
    if first_index == 0 {
        log::info!(
            "CCU: shelling first shot: {:.0} km, {:.1} km/h, fire control x{:.2}, target airborne={target_airborne}",
            shot.distance_km,
            shot.speed_kmh,
            shot.hit_multiplier,
        );
    }
    for index in first_index..launched {
        barrage.shots.push(shot);
        if estimate::reference_round_hits(barrage.seed, index, &shot) {
            visual::record_round(barrage.fleet, index, true);
        }
    }
    barrage.spent_rounds = launched;
    if !barrage.city_event_triggered && barrage.spent_rounds >= CITY_EVENT_ROUNDS {
        barrage.city_event_triggered = true;
        trigger_city_event(barrage.city);
    }
    true
}

/// Starts the barrage's map visualization: the firing plan and its per-round flight begin at
/// `clock`. FIRE calls this immediately, so shells leave the battery on the press; the tick keeps
/// a fallback for a barrage whose clock was not usable at that moment. Effective map hits are no
/// longer pre-rolled: each launched `RoundShot` records its own result as it leaves the battery.
///
/// # Safety
/// Called on the game thread for the current barrage. `visual::begin` only copies the coordinates
/// and composition it is given.
unsafe fn begin_firing(barrage: &mut Barrage, clock: f64) {
    barrage.start_clock = Some(clock);
    let battery = &barrage.battery;
    log::info!(
        "CCU: shelling barrage started: {:.0} min, {} rounds, {} mounts, {} barrels at {:?}",
        barrage.firing_seconds / 60.0,
        barrage.rounds,
        battery.mounts,
        battery.barrels,
        barrage.city,
    );
    visual::begin(
        barrage.fleet,
        barrage.origin,
        barrage.city,
        clock,
        barrage.firing_seconds,
        visual::Composition::new(
            battery.mounts,
            barrage.rounds,
            battery.sound_weight,
            barrage.firing_seconds,
        ),
        barrage.seed,
    );
}

/// A live Creature view: a ship property in a fleet can also point at a map missile,
/// which must never reach part traversal or `CalculateStats`.
///
/// # Safety
/// Call on the game thread with a pointer obtained from a live fleet property. This is a
/// class/span check, not proof that the object survives beyond the current callback.
pub(super) unsafe fn is_ship(ship: usize) -> bool {
    plausible(ship)
        && readable_span(ship, size_of::<Creature>())
        && read::<u8>(ship + NODE_CODE) & CREATURE_CLASS == CREATURE_CLASS
}

/// One borrowed target per fleet property, including zero for an unresolved
/// entry. Callers preparing a native encounter must not skip unresolved entries.
///
/// # Safety
/// Call on the game thread while `fleet` is a live Escadra. The returned pointers are
/// borrowed game objects and must be revalidated before each later native read.
unsafe fn fleet_ships(fleet: usize) -> Option<Vec<usize>> {
    if !plausible(fleet)
        || !readable_span(fleet, ESCADRA_READ_SPAN)
        || read::<u16>(fleet + NODE_CODE) != ESCADRA_CLASS
    {
        return None;
    }
    let children = fleet + offset_of!(Node, children);
    let count: usize = read(children + offset_of!(ShipProperties, length));
    if count == 0 || count > SHIP_LIST_LIMIT {
        return None;
    }
    let head: usize = read(children + offset_of!(ShipProperties, head));
    let mut entry: usize = rd(head)?;
    let linked: unsafe extern "C" fn(usize) -> usize =
        std::mem::transmute(GET_PROPERTY_LINKED_OBJECT);
    let mut ships = Vec::with_capacity(count);
    for _ in 0..count {
        if entry == head || !plausible(entry) || !readable_span(entry, size_of::<ShipProperty>()) {
            return None;
        }
        let property: usize = read(entry + offset_of!(ShipProperty, value));
        if !plausible(property) || !readable_span(property, LIVE_PROPERTY_SPAN) {
            return None;
        }
        // SAFETY: this is a Property from the fleet's live children list. The native
        // getter walks its own live links; it doesn't transfer ownership or mutate the fleet.
        ships.push(linked(property));
        entry = read(entry + offset_of!(ShipProperty, next));
    }
    (entry == head).then_some(ships)
}

/// The selected fleet's map position and radar snapshot.
///
/// # Safety
/// Call on the game thread during the live strategic map.
unsafe fn fleet_radar_snapshot(fleet: usize) -> Option<([f32; 2], Radar)> {
    if !plausible(fleet) || !readable_span(fleet, ESCADRA_RADAR_SPAN) {
        return None;
    }
    let position: [f32; 2] = read(fleet + MAP_POSITION);
    if !position.iter().all(|coordinate| coordinate.is_finite()) {
        return None;
    }
    let sector_angle: f32 = read(fleet + MAP_RADAR_SECTOR);
    let radar = Radar {
        on: read::<f32>(fleet + MAP_RADAR_ON) != 0.0,
        ground_on: read::<u8>(fleet + MAP_RADAR_GROUND_ON) != 0,
        sector_on: read::<u8>(fleet + MAP_RADAR_SECTOR_ON) != 0 && sector_angle.is_finite(),
        sector_angle,
        detection_range_km: finite_km(read(fleet + MAP_TELE_RADAR)),
        fcr_range_km: finite_km(read(fleet + MAP_TELE_TRACKING)),
    };
    Some((position, radar))
}

fn estimate_hits_tenths(
    position: [f32; 2],
    radar: &Radar,
    city: [f32; 2],
    rounds: u32,
    speed_kmh: f64,
    target_airborne: bool,
) -> u32 {
    if rounds == 0 {
        return 0;
    }
    let distance = (position[0] - city[0]).hypot(position[1] - city[1]);
    let hit_multiplier = radar.hit_multiplier(position, city, target_airborne);
    match estimate(distance, rounds, hit_multiplier, speed_kmh, target_airborne) {
        Some(Estimate::InRange { expected_hits, .. }) if expected_hits.is_finite() => {
            (expected_hits.clamp(0.0, 99_999.9) * 10.0).round() as u32
        }
        _ => 0,
    }
}

/// The `EST.HIT` value shown on the target card, in tenths so the card can format one
/// decimal without float drift: expected hits for the planned rounds at the current firing
/// distance and fire-control multiplier. Zero rounds, an out-of-range target or an invalid
/// solution display `0.0`.
///
/// # Safety
/// Call on the live map seam with `fleet` a live escadra revalidated in this callback.
unsafe fn target_estimated_hits_tenths(
    fleet: usize,
    city: [f32; 2],
    rounds: u32,
    target_airborne: bool,
) -> u32 {
    let Some((position, radar)) = fleet_radar_snapshot(fleet) else {
        return 0;
    };
    let speed_mps: f32 = read(fleet + MAP_SPEED);
    estimate_hits_tenths(
        position,
        &radar,
        city,
        rounds,
        speed_kmh(speed_mps),
        target_airborne,
    )
}

/// Snapshot the active friendly fleet and the rounds its working 180 mm mounts can fire.
///
/// # Safety
/// Call only on the input thread during the live strategic map. The selected fleet
/// and its property links remain owned by the game and valid for this synchronous read.
unsafe fn selected_fleet() -> Option<Fleet> {
    let fleet: usize = read(PLAYER_ESCADRA);
    let (position, radar) = fleet_radar_snapshot(fleet)?;
    let speed_mps: f32 = read(fleet + MAP_SPEED);
    if !speed_mps.is_finite() {
        return None;
    }
    let mut battery = Battery::default();
    let mut ship_ids = Vec::new();
    for ship in fleet_ships(fleet)? {
        if !is_ship(ship) {
            continue;
        }
        ship_ids.push((ship, read::<i64>(ship + offset_of!(Node, id))));
        let ships_guns = battery_stats(ship)?;
        battery.reload_rate += ships_guns.reload_rate;
        battery.loaded_only_rate += ships_guns.loaded_only_rate;
        battery.loaded_only_rounds = battery
            .loaded_only_rounds
            .saturating_add(ships_guns.loaded_only_rounds);
        battery.load_capacity = battery
            .load_capacity
            .saturating_add(ships_guns.load_capacity);
        battery.mounts = battery.mounts.saturating_add(ships_guns.mounts);
        battery.barrels = battery.barrels.saturating_add(ships_guns.barrels);
        battery.sound_weight = battery.sound_weight.saturating_add(ships_guns.sound_weight);
    }
    (battery.mounts != 0).then(|| Fleet {
        identity: (fleet, read::<i64>(fleet + offset_of!(Node, id))),
        position,
        speed_mps,
        battery,
        radar,
        ship_ids,
    })
}

/// # Safety
/// `ship` is the current game-thread creature behind a fleet property. Parts and stat
/// records remain game-owned; this function only copies scalar fields and raw pointers.
unsafe fn battery_stats(ship: usize) -> Option<Battery> {
    if !plausible(ship)
        || !readable_span(ship, size_of::<Creature>())
        || read::<u8>(ship + NODE_CODE) & CREATURE_CLASS != CREATURE_CLASS
    {
        return None;
    }
    let get_stats: unsafe extern "C" fn(i32) -> usize = std::mem::transmute(GET_STATS);
    let mut battery = Battery::default();
    for offset in [
        offset_of!(Creature, gun_group_0),
        offset_of!(Creature, gun_group_1),
    ] {
        let group = ship + offset;
        // CVec's pointers are private upstream: initialized begin, end, then capacity.
        let begin: usize = read(group);
        let end: usize = read(group + size_of::<usize>());
        let bytes = end.checked_sub(begin)?;
        if bytes == 0 {
            continue;
        }
        if !bytes.is_multiple_of(size_of::<Link>())
            || bytes / size_of::<Link>() > SHIP_LIST_LIMIT
            || !plausible(begin)
            || !readable_span(begin, bytes)
        {
            return None;
        }
        for link in (begin..end).step_by(size_of::<Link>()) {
            let gun: usize = read(link + offset_of!(Link, target));
            if !plausible(gun) || !readable_span(gun, offset_of!(Body, health) + size_of::<f32>()) {
                continue;
            }
            let health: f32 = read(gun + offset_of!(Body, health));
            if read::<i32>(gun + OFF_ACTIVE) == 0 || !health.is_finite() || health <= 0.0 {
                continue;
            }
            // SAFETY: this is a borrowed gun Body from one of the mutually exclusive
            // native gun groups. GetStats bounds-checks its scalar part index.
            let stats = get_stats(read(gun + offset_of!(Body, part_index)));
            if !plausible(stats)
                || !readable_span(stats + offset_of!(PartStats, caliber), STAT_WEAPON_SPAN)
                || read::<i32>(stats + offset_of!(PartStats, caliber)) != CALIBER_180_MM
            {
                continue;
            }
            let capacity = read::<i32>(stats + offset_of!(PartStats, magazine_capacity));
            let reload_time = read(stats + offset_of!(PartStats, reload_time));
            if let Some(rate) = mount_rate(capacity, reload_time, read(stats + STAT_WEAPON_RATE)) {
                // Steam Libraries/OL.seria: these are the stock Sarmat and Squall OIDs.
                // Magazine capacity remains independent of barrel count for modified guns.
                // The barrage load cap is per mount and summed across a ship and the fleet.
                let (barrels, load_limit) =
                    match crate::memory::native_string(gun + offset_of!(Body, oid))
                        .as_deref()
                        .map(CStr::to_bytes)
                    {
                        Some(b"MDL_CANNON_180_2") => (2, LOAD_LIMIT_2_180.load(Relaxed)),
                        Some(b"MDL_CANNON_305_2") => (6, LOAD_LIMIT_SQUALL.load(Relaxed)),
                        _ => (1, LOAD_LIMIT_1_180.load(Relaxed)),
                    };
                battery.load_capacity = battery.load_capacity.saturating_add(load_limit);
                if reload_time == 0.0 {
                    battery.loaded_only_rate += rate;
                    battery.loaded_only_rounds =
                        battery.loaded_only_rounds.saturating_add(capacity as u32);
                } else {
                    battery.reload_rate += rate;
                }
                battery.mounts += 1;
                battery.barrels += barrels;
                battery.sound_weight = battery.sound_weight.saturating_add(capacity.max(0) as u32);
            }
        }
    }
    Some(battery)
}

/// Native current level-script name (`g_levelScriptName`, an MSVC string; the `LVL_SCRIPT` key
/// from the loaded level).
const LEVEL_SCRIPT_NAME: usize = 0x1_403c_2b80;
/// Pending level request (`SeriaToLoad`, an MSVC string) written by `Scene_RequestLevelLoad`.
const PENDING_LEVEL_NAME: usize = 0x1_403c_1390;

fn combat_reason_for_level_name(name: &[u8]) -> Option<&'static str> {
    match name {
        b"Missile.seria" => Some("missile attack"),
        b"Bombers.seria" => Some("air raid"),
        b"Combat.seria" => Some("fleet combat"),
        _ => None,
    }
}

fn combat_reason_for_script_name(name: &[u8]) -> Option<&'static str> {
    match name {
        b"SCR_MISSILE" => Some("missile attack"),
        b"SCR_BOMBERS" => Some("air raid"),
        b"SCR_COMBAT" => Some("fleet combat"),
        _ => None,
    }
}

/// Returns the native combat scene about to open according to the pending `SeriaToLoad` name.
unsafe fn pending_native_combat_scene() -> Option<&'static str> {
    let pending = crate::memory::native_string(PENDING_LEVEL_NAME)?;
    combat_reason_for_level_name(pending.to_bytes())
}

/// Returns the native combat scene named by the loaded level's `LVL_SCRIPT`.
unsafe fn script_native_combat_scene() -> Option<&'static str> {
    let script = crate::memory::native_string(LEVEL_SCRIPT_NAME)?;
    combat_reason_for_script_name(script.to_bytes())
}

/// Returns the native combat scene about to open or currently active, if it should interrupt an
/// active barrage. CCU's own shelling raid also loads `Missile.seria`; callers must exclude
/// `encounter::scene_active()`.
unsafe fn native_combat_scene() -> Option<&'static str> {
    pending_native_combat_scene().or_else(|| script_native_combat_scene())
}

/// Whether a latched native combat scene has moved on to a non-map destination (title, editor,
/// preselect, etc.) instead of the transient loading gap or the return to `Map.seria`.
unsafe fn left_native_combat_for_non_map() -> bool {
    if let Some(pending) = crate::memory::native_string(PENDING_LEVEL_NAME) {
        let bytes = pending.to_bytes();
        if !bytes.is_empty() {
            return !matches!(
                bytes,
                b"Missile.seria" | b"Bombers.seria" | b"Combat.seria" | b"Map.seria"
            );
        }
    }
    if let Some(script) = crate::memory::native_string(LEVEL_SCRIPT_NAME) {
        let bytes = script.to_bytes();
        if !bytes.is_empty() {
            return !matches!(
                bytes,
                b"SCR_MISSILE" | b"SCR_BOMBERS" | b"SCR_COMBAT" | b"SCR_MAP"
            );
        }
    }
    false
}

/// Whether `barrage` belongs to one of the player escadras staged in the native scene.
/// Identity matching is primary; ship overlap covers an escadra that merged with a staged fleet
/// between the barrage snapshot and scene entry.
unsafe fn barrage_in_scene(barrage: &Barrage, involved: &[FleetId]) -> bool {
    if involved.contains(&barrage.fleet) {
        return true;
    }
    involved.iter().any(|&(fleet, id)| {
        live_fleet((fleet, id)).is_some_and(|fleet| {
            fleet_ship_ids(fleet)
                .is_some_and(|ships| ships.iter().any(|ship| barrage.ship_ids.contains(ship)))
        })
    })
}

/// Interrupts the active barrages owned by the player escadras involved in a native tactical
/// scene. Unrelated escadras keep shelling across the scene. Already-launched rounds keep their
/// landing tail, exactly like the speed/range/ABORT interruptions.
unsafe fn interrupt_barrages_for_scene(
    menu: &mut Menu,
    involved: &[FleetId],
    clock: f64,
    reason: &str,
) {
    let mut changed = false;
    for state in menu.escadras.values_mut() {
        let matches = state
            .barrage
            .as_ref()
            .is_some_and(|barrage| !barrage.aborted && barrage_in_scene(barrage, involved));
        if matches {
            interrupt_barrage(state, clock, reason);
            changed = true;
        }
    }
    if changed {
        menu.last_refresh = None;
    }
}

/// Called by the existing game-thread GUI input callback, before rendering.
unsafe fn reset_when_off_map() {
    LAMP_ON.store(false, Relaxed);
    clear_watch_arc();
    lanyard::reset();
    // A CCU shelling raid temporarily leaves the campaign map for Missile.seria. Native missile
    // attacks, air raids and fleet combat also open tactical scenes: they interrupt active
    // barrages first, then preserve the ОБСТРЕЛ ПРЕРВАН warning across the scene so it resumes at
    // its city-relative anchor when the map returns. Other escadras' waiting barrages pause across
    // a CCU raid and keep their reservations; only untracked previews are discarded. Any other
    // departure from the map clears all shelling state.
    let ccu_raid = encounter::scene_active();
    let native_scene = if ccu_raid {
        None
    } else {
        native_combat_scene()
    };
    if let Some(reason) = native_scene {
        if !NATIVE_COMBAT_SCENE.swap(true, Relaxed) {
            log::info!("CCU: native combat scene ({reason}) interrupts shelling");
        }
    }
    let latched =
        !ccu_raid && NATIVE_COMBAT_SCENE.load(Relaxed) && !left_native_combat_for_non_map();
    if ccu_raid || native_scene.is_some() || latched {
        if let Ok(mut menu) = MENU.try_lock() {
            if let Some(reason) = native_scene {
                let clock: f64 = read(CAMPAIGN_HOUR_CLOCK);
                let involved = encounter::escadra_fleets_in_scene();
                interrupt_barrages_for_scene(&mut menu, &involved, clock, reason);
            }
            menu.last_refresh = None;
            menu.last_control_click = None;
            for state in menu.escadras.values_mut() {
                if state.barrage.is_none() {
                    *state = EscadraState::new();
                }
            }
        }
        visual::suspend_interrupted_warning_for_scene();
        return;
    }
    NATIVE_COMBAT_SCENE.store(false, Relaxed);
    release_all_entry_holds();
    visual::clear_interrupted_warning();
    if let Ok(mut menu) = MENU.try_lock() {
        menu.escadras.clear();
        menu.last_clock = None;
        menu.last_refresh = None;
        menu.last_control_click = None;
    }
    visual::clear_all();
}

/// Clears every escadra's shelling state and releases all reservations.
unsafe fn reset_all_state() {
    release_all_entry_holds();
    if let Ok(mut menu) = MENU.try_lock() {
        menu.escadras.clear();
        menu.last_clock = None;
        menu.last_refresh = None;
        menu.last_control_click = None;
    }
    clear_watch_arc();
    visual::clear_interrupted_warning();
    lanyard::reset();
    visual::clear_all();
}

/// A loaded campaign clock must not inherit the previous firing plan.
unsafe fn reset_after_clock_jump(menu: &mut Menu, preserve_interrupted_warning: bool) {
    release_all_entry_holds();
    menu.escadras.clear();
    menu.last_refresh = None;
    menu.last_control_click = None;
    clear_watch_arc();
    if !preserve_interrupted_warning {
        visual::clear_interrupted_warning();
    }
    lanyard::reset();
    visual::clear_all();
}

/// Drops queued preview reservations for escadras that are no longer in the live campaign roster.
/// Active barrages keep their existing end-of-barrage handling even if their fleet disappeared.
unsafe fn prune_stale_previews(menu: &mut Menu) {
    // Do not release reservations on a transient roster read failure.
    if campaign_fleet_slots().is_none() {
        return;
    }
    menu.escadras
        .retain(|identity, state| state.barrage.is_some() || live_fleet(*identity).is_some());
}

/// The firing fleet's current ships by stable identity, allowing an emptied fleet list.
///
/// # Safety
/// Game thread with `fleet` a live Escadra for this callback.
unsafe fn fleet_ship_ids(fleet: usize) -> Option<Vec<ShipId>> {
    if !plausible(fleet)
        || !readable_span(fleet, ESCADRA_READ_SPAN)
        || read::<u16>(fleet + NODE_CODE) != ESCADRA_CLASS
    {
        return None;
    }
    let children = fleet + offset_of!(Node, children);
    if read::<usize>(children + offset_of!(ShipProperties, length)) == 0 {
        return Some(Vec::new());
    }
    let ships = fleet_ships(fleet)?;
    Some(
        ships
            .into_iter()
            .filter_map(|ship| {
                is_ship(ship).then(|| (ship, read::<i64>(ship + offset_of!(Node, id))))
            })
            .collect(),
    )
}

/// Whether a previously tracked ship still exists under the same native id and has a working
/// 180 mm gun.
///
/// # Safety
/// Game thread; the pointer is only probed after lifecycle and id validation.
unsafe fn split_ship_has_180mm((ship, id): ShipId) -> bool {
    is_ship(ship)
        && read::<i64>(ship + offset_of!(Node, id)) == id
        && battery_stats(ship).is_some_and(|battery| battery.mounts > 0)
}

/// A barrage aborts as soon as its firing fleet breaks a firing condition: speed above 100 km/h,
/// the fleet beyond the 100 km range from the target city, or a split-off ship carrying a working
/// 180 mm gun. Splitting off ships without 180 mm guns leaves the barrage running. The normal
/// tick continues afterwards with normal map movement/encounters and UI refresh.
unsafe fn abort_barrage_if_conditions_broken(menu: &mut Menu, active: bool, clock: f64) {
    if !active {
        return;
    }
    let mut changed = false;
    for state in menu.escadras.values_mut() {
        let Some(barrage) = state.barrage.as_mut() else {
            continue;
        };
        if barrage.aborted || !remaining(barrage, clock).is_some_and(|left| left > 0.0) {
            continue;
        }
        let Some(fleet) = live_fleet(barrage.fleet) else {
            continue;
        };
        let speed_mps: f32 = read(fleet + MAP_SPEED);
        let reason = if speed_mps.is_finite() && too_fast(speed_mps) {
            Some(format!(
                "firing fleet speed {:.1} km/h exceeds the {:.0} km/h limit",
                speed_mps * 3.6,
                MAX_FIRING_SPEED_KMH
            ))
        } else {
            let position: [f32; 2] = read(fleet + MAP_POSITION);
            let distance = position
                .iter()
                .all(|coordinate| coordinate.is_finite())
                .then(|| (position[0] - barrage.city[0]).hypot(position[1] - barrage.city[1]));
            match distance {
                Some(distance) if distance.is_finite() && distance > estimate::range_km() => {
                    Some(format!(
                        "firing fleet distance {distance:.1} km exceeds the {:.0} km range",
                        estimate::range_km()
                    ))
                }
                _ => {
                    let mut split_armed = None;
                    if let Some(current_ids) = fleet_ship_ids(fleet) {
                        let mut retained = Vec::with_capacity(barrage.ship_ids.len());
                        for &ship_id in &barrage.ship_ids {
                            if current_ids.contains(&ship_id) {
                                retained.push(ship_id);
                            } else if split_armed.is_none() && split_ship_has_180mm(ship_id) {
                                split_armed =
                                    Some("a split-off ship carries a 180 mm gun".to_string());
                            }
                        }
                        if split_armed.is_none() {
                            barrage.ship_ids = retained;
                        }
                    }
                    split_armed
                }
            }
        };
        let Some(reason) = reason else {
            continue;
        };
        interrupt_barrage(state, clock, &reason);
        changed = true;
    }
    if changed {
        menu.last_refresh = None;
    }
}

/// One barrage (or a same-city combined group) that needs the native single-raid scene.
struct RaidRequest {
    fleets: Vec<usize>,
    volume: encounter::Bombardment,
    city: [f32; 2],
    /// Set for a close-range handoff with the number of launched rounds; `None` is a completed
    /// barrage. A close-range handoff with zero launched rounds only reports `BARRAGE ABORTED`.
    close_rounds: Option<u32>,
}

/// A barrage's landing interval used to decide whether same-city barrages form one combined
/// damage event.
struct LandingEntry {
    fleet: FleetId,
    city: [f32; 2],
    start: f64,
    end: f64,
    finished: bool,
}

fn same_shelling_city(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() <= 0.01 && (a[1] - b[1]).abs() <= 0.01
}

/// Finalizes finished barrages into single-raid requests, combining same-city barrages whose
/// landing windows overlap. A finished barrage waits while any overlapping same-city barrage is
/// still firing/landing; once the whole overlap group is finished, all its shots become one
/// combined damage event. Non-overlapping same-city barrages stay separate events.
unsafe fn finalize_completed_raids(menu: &mut Menu, clock: f64) -> Option<RaidRequest> {
    let mut entries = Vec::new();
    for (&fleet, state) in &menu.escadras {
        let Some(barrage) = state.barrage.as_ref() else {
            continue;
        };
        let Some((start, end)) = barrage.landing_window() else {
            continue;
        };
        let finished = remaining(barrage, clock).is_some_and(|left| left <= 0.0);
        entries.push(LandingEntry {
            fleet,
            city: barrage.city,
            start,
            end,
            finished,
        });
    }
    if !entries.iter().any(|entry| entry.finished) {
        return None;
    }
    let mut visited = vec![false; entries.len()];
    for seed_index in 0..entries.len() {
        if visited[seed_index] {
            continue;
        }
        let mut component = Vec::new();
        let mut stack = vec![seed_index];
        visited[seed_index] = true;
        while let Some(index) = stack.pop() {
            component.push(index);
            let (city, start, end) = {
                let entry = &entries[index];
                (entry.city, entry.start, entry.end)
            };
            for other in 0..entries.len() {
                if visited[other] {
                    continue;
                }
                let candidate = &entries[other];
                if same_shelling_city(city, candidate.city)
                    && start <= candidate.end
                    && candidate.start <= end
                {
                    visited[other] = true;
                    stack.push(other);
                }
            }
        }
        let finished_any = component.iter().any(|&index| entries[index].finished);
        let all_finished = component.iter().all(|&index| entries[index].finished);
        if !finished_any || !all_finished {
            continue;
        }
        component.sort_by(|&a, &b| {
            entries[a]
                .start
                .total_cmp(&entries[b].start)
                .then_with(|| entries[a].fleet.cmp(&entries[b].fleet))
        });
        let ids: Vec<FleetId> = component
            .iter()
            .map(|&index| entries[index].fleet)
            .collect();
        let city = entries[component[0]].city;
        let fleets = strike::garrison_fleets(city);
        let mut shots = Vec::new();
        let mut seed = 0_u64;
        let mut incoming_direction = -1.0_f32;
        let mut rounds = 0_u32;
        let mut barrels = 0_u32;
        for (position, &fleet) in ids.iter().enumerate() {
            let Some(state) = menu.escadras.get_mut(&fleet) else {
                continue;
            };
            let Some(mut barrage) = state.barrage.take() else {
                continue;
            };
            if position == 0 {
                seed = barrage.seed;
                incoming_direction = if barrage.origin[0] <= city[0] {
                    -1.0
                } else {
                    1.0
                };
            }
            rounds = rounds.saturating_add(barrage.rounds);
            barrels = barrels.saturating_add(barrage.battery.barrels);
            shots.append(&mut barrage.shots);
            state.phase = Phase::Closed;
            state.clear_target();
        }
        menu.last_refresh = None;
        if fleets.is_empty() {
            let message = "BARRAGE: NO GARRISON";
            if ids.len() > 1 {
                log::info!(
                    "CCU: {message} at {city:?} ({} combined escadras)",
                    ids.len()
                );
            } else {
                log::info!("CCU: {message} at {city:?}");
            }
            continue;
        }
        if ids.len() > 1 {
            log::info!(
                "CCU: combined shelling event at {city:?}: {} escadras, {} composed rounds, {} launched shots combined",
                ids.len(),
                rounds,
                shots.len(),
            );
        }
        let volume = encounter::Bombardment {
            shots,
            seed,
            barrels,
            incoming_direction,
            target_side: -1.0,
            campaign: true,
        };
        return Some(RaidRequest {
            fleets,
            volume,
            city,
            close_rounds: None,
        });
    }
    None
}

/// Advances every active barrage independently: starts its visualization, debits launched rounds,
/// clears lost/failed barrages, and returns the first raid handoff that must run outside the menu
/// lock. Other barrages keep running while one escalates to the tactical scene.
unsafe fn advance_barrages(
    menu: &mut Menu,
    active: bool,
    clock: f64,
    wall_now: Instant,
) -> Option<RaidRequest> {
    let raid_busy = encounter::scene_active();
    let mut request = None;
    let mut changed = false;
    for (&fleet_id, state) in menu.escadras.iter_mut() {
        let Some(mut barrage) = state.barrage.take() else {
            continue;
        };
        if barrage.start_clock.is_none()
            && active
            && clock.is_finite()
            && wall_now >= barrage.next_report
        {
            begin_firing(&mut barrage, clock);
        }
        if !charge_launched(&mut barrage, clock) {
            state.phase = Phase::Closed;
            state.clear_target();
            visual::clear(fleet_id);
            changed = true;
            continue;
        }
        if active && !raid_busy && barrage.start_clock.is_some() {
            let close_distance = live_fleet(barrage.fleet)
                .and_then(|fleet| rd::<[f32; 2]>(fleet + MAP_POSITION))
                .filter(|position| position.iter().all(|value| value.is_finite()))
                .map(|position| {
                    (position[0] - barrage.city[0]).hypot(position[1] - barrage.city[1])
                })
                .filter(|distance| *distance <= CLOSE_RANGE_ABORT_KM);
            if let Some(distance) = close_distance {
                let city = barrage.city;
                let fleets = strike::garrison_fleets(city);
                if !fleets.is_empty() {
                    let shots = std::mem::take(&mut barrage.shots);
                    let rounds = u32::try_from(shots.len()).unwrap_or(u32::MAX);
                    let firing_range = shots.last().map_or(0.0, |shot| shot.distance_km.max(0.0));
                    let volume = encounter::Bombardment {
                        shots,
                        seed: barrage.seed,
                        barrels: barrage.battery.barrels,
                        incoming_direction: if barrage.origin[0] <= city[0] {
                            -1.0
                        } else {
                            1.0
                        },
                        target_side: -1.0,
                        campaign: true,
                    };
                    log::info!(
                        "CCU: shelling aborted at {distance:.2} km: {rounds} of {} rounds launched, opening shelling view at {firing_range:.0} km firing range",
                        barrage.rounds,
                    );
                    state.phase = Phase::Closed;
                    state.clear_target();
                    visual::clear(fleet_id);
                    request = Some(RaidRequest {
                        fleets,
                        volume,
                        city,
                        close_rounds: Some(rounds),
                    });
                    changed = true;
                    break;
                }
            }
        }
        if remaining(&barrage, clock).is_none() && barrage.start_clock.is_some() {
            state.phase = Phase::Closed;
            state.clear_target();
            visual::clear(fleet_id);
            changed = true;
            continue;
        }
        state.barrage = Some(barrage);
    }
    if request.is_none() && active && !raid_busy {
        request = finalize_completed_raids(menu, clock);
    }
    if changed {
        menu.last_refresh = None;
    }
    request
}

/// Starts the single native raid scene for a completed/close-range barrage or a combined group.
/// The level loader may invalidate the campaign GUI, so the caller returns immediately after this.
unsafe fn launch_raid_request(request: RaidRequest) {
    let RaidRequest {
        fleets,
        volume,
        city,
        close_rounds,
    } = request;
    let (started, message) = if let Some(rounds) = close_rounds {
        if rounds != 0 && encounter::start(&fleets, volume) {
            (true, None)
        } else if rounds == 0 {
            let message = "BARRAGE ABORTED";
            log::info!("CCU: close-range shelling handoff failed: {message} at {city:?}");
            (false, Some(message))
        } else {
            let message = "BOMBARDMENT COULD NOT START";
            log::info!("CCU: close-range shelling handoff failed: {message} at {city:?}");
            (false, Some(message))
        }
    } else if encounter::start(&fleets, volume) {
        (true, None)
    } else {
        let message = "BOMBARDMENT COULD NOT START";
        log::info!("CCU: {message} at {city:?}");
        (false, Some(message))
    };
    if started {
        return;
    }
    if let Some(message) = message {
        log::info!("CCU: shelling raid handoff did not start: {message} at {city:?}");
    }
}

unsafe fn due_barrage_report(
    barrage: &mut Barrage,
    active: bool,
    clock: f64,
    wall_now: Instant,
) -> Option<BarrageReport> {
    if barrage.aborted || !active || barrage.start_clock.is_none() || wall_now < barrage.next_report
    {
        return None;
    }
    let weight = barrage.battery.sound_weight;
    if barrage.loud_report_pending {
        barrage.loud_report_pending = false;
        barrage.next_report = wall_now + WallDuration::from_millis(LOUD_SHOT_DELAY_MS);
        return Some(BarrageReport::Loud(weight));
    }
    if barrage.opening_reports_left > 0 {
        barrage.opening_reports_left -= 1;
        let gap = if barrage.opening_reports_left > 0 {
            OPENING_SHOT_GAP_MS
        } else {
            (SOUND_GAP_MS + pick(SOUND_JITTER_MS)) as u64
        };
        barrage.next_report = wall_now + WallDuration::from_millis(gap);
        return Some(BarrageReport::Opening(weight));
    }
    if read::<usize>(PLAYER_ESCADRA) != barrage.fleet.0
        || !remaining(barrage, clock).is_some_and(|left| left > barrage.flight_seconds)
    {
        return None;
    }
    if barrage.burst_reports_left == 0 {
        barrage.burst_reports_left = 2 + pick(4);
    }
    barrage.burst_reports_left -= 1;
    let gap = if barrage.burst_reports_left > 0 {
        OPENING_SHOT_GAP_MS
    } else {
        (SOUND_GAP_MS + pick(SOUND_JITTER_MS)) as u64
    };
    barrage.next_report = wall_now + WallDuration::from_millis(gap);
    Some(BarrageReport::Burst(weight))
}

unsafe fn play_barrage_report(report: BarrageReport) {
    // SAFETY: game-thread animation callback outside MENU lock; GUI root is live.
    match report {
        BarrageReport::Loud(weight) => sound::shelling_loud_shot(weight),
        BarrageReport::Opening(weight) => sound::shelling_opening_shot(weight),
        BarrageReport::Burst(weight) => sound::shelling_burst_shot(weight),
    }
}

struct PreviewView {
    fleet: Option<Fleet>,
    phase: Display,
    barrage_busy: bool,
    has_barrage: bool,
    preview_airborne: bool,
}

fn empty_preview() -> PreviewView {
    PreviewView {
        fleet: None,
        phase: Display::Closed,
        barrage_busy: false,
        has_barrage: false,
        preview_airborne: false,
    }
}

unsafe fn snapshot_preview(menu: &mut Menu, active: bool) -> PreviewView {
    let selected_id = current_selected_identity();
    let fleet = if active { selected_fleet() } else { None };
    let Some(fleet) = fleet else {
        // The selected fleet is unavailable or no longer eligible; close only its transient
        // preview while leaving other escadras' plans and any active barrage state untouched.
        if let Some(identity) = selected_id {
            if let Some(state) = menu.escadras.get_mut(&identity) {
                state.phase = Phase::Closed;
                state.speed_warning = None;
                if state.barrage.is_none() {
                    state.target_selected_at = None;
                    state.target_city = None;
                }
            }
        }
        return empty_preview();
    };
    let state = menu.state_mut(fleet.identity);
    let still_too_fast = too_fast(fleet.speed_mps);
    let preview_city = match state.phase {
        Phase::Preview { city } => Some(city),
        _ => None,
    };
    let preview_airborne = match preview_city {
        Some(city) => strike::garrison_airborne(city),
        None => false,
    };
    let preview_in_range = Some(fleet.position)
        .zip(preview_city)
        .is_some_and(|(position, city)| target_in_range(position, city));
    if still_too_fast && preview_in_range {
        state.speed_warning = preview_city;
    } else {
        state.speed_warning = None;
    }
    let barrage_busy = state.barrage.is_some();
    let selected_barrage = state
        .barrage
        .as_ref()
        .filter(|barrage| !barrage.aborted && barrage.fleet == fleet.identity);
    let has_barrage = selected_barrage.is_some();
    let phase = match state.phase {
        Phase::Closed => Display::Closed,
        Phase::PickCity => Display::PickCity,
        Phase::Preview { city } => Display::Preview {
            city,
            rounds: state.planned,
        },
    };
    PreviewView {
        fleet: Some(fleet),
        phase,
        barrage_busy,
        has_barrage,
        preview_airborne,
    }
}

unsafe fn lanyard_should_arm(
    previewing: bool,
    barrage_busy: bool,
    fleet: Option<&Fleet>,
    phase: Display,
    stock: u32,
    preview_airborne: bool,
    clock: f64,
) -> bool {
    let (true, Some(fleet), Display::Preview { city, rounds }) =
        (previewing && !barrage_busy, fleet, phase)
    else {
        return false;
    };
    let rounds = rounds.min(fleet.battery.round_limit(stock));
    let distance = (fleet.position[0] - city[0]).hypot(fleet.position[1] - city[1]);
    let hit_multiplier = fleet
        .radar
        .hit_multiplier(fleet.position, city, preview_airborne);
    rounds > 0
        && !too_fast(fleet.speed_mps)
        && matches!(
            estimate(
                distance,
                rounds,
                hit_multiplier,
                speed_kmh(fleet.speed_mps),
                preview_airborne,
            ),
            Some(Estimate::InRange { .. })
        )
        && clock.is_finite()
        && hgbb_stock::profile().is_some()
}

pub(crate) unsafe fn tick() {
    if !ENABLED.load(Relaxed) {
        LAMP_ON.store(false, Relaxed);
        clear_watch_arc();
        lanyard::reset();
        return;
    }
    // Leaving the campaign map discards untracked previews and non-CCU shelling state; a CCU raid
    // keeps other escadras' waiting barrages paused across the tactical scene.
    if read::<u8>(CAMPAIGN_MAP) == 0 {
        reset_when_off_map();
        return;
    }
    let ccu_raid = encounter::scene_active();
    let active_combat = if ccu_raid {
        None
    } else {
        pending_native_combat_scene().or_else(|| script_native_combat_scene())
    };
    if let Some(reason) = active_combat {
        if !NATIVE_COMBAT_SCENE.swap(true, Relaxed) {
            log::info!("CCU: native combat scene ({reason}) interrupts shelling");
        }
        let clock: f64 = read(CAMPAIGN_HOUR_CLOCK);
        if let Ok(mut menu) = MENU.try_lock() {
            let involved = encounter::escadra_fleets_in_scene();
            interrupt_barrages_for_scene(&mut menu, &involved, clock, reason);
        }
        visual::suspend_interrupted_warning_for_scene();
        return;
    }
    let returning_from_native_combat = NATIVE_COMBAT_SCENE.swap(false, Relaxed);
    hgbb_stock::grant_starting_stock();
    let abandoned_raid = encounter::reset_abandoned_on_map();
    encounter::mark_map_live();
    if abandoned_raid {
        reset_all_state();
    }
    crate::objective_text::clear_of_hud();
    let active = map_ready();
    if active {
        visual::resume_interrupted_warning_on_map(Instant::now());
    }
    refresh_lamp(active);
    // The lanyard's rope physics and pull gesture run every frame, before the 200 ms preview
    // refresh throttle below.
    let selected_id = current_selected_identity();
    let previewing = {
        let Ok(menu) = MENU.try_lock() else {
            return;
        };
        active
            && selected_id
                .and_then(|fleet| menu.state(fleet))
                .is_some_and(|state| {
                    state.barrage.is_none() && matches!(state.phase, Phase::Preview { .. })
                })
    };
    if lanyard::update(previewing) && fire_from_lanyard() {
        return;
    }
    let Ok(mut menu) = MENU.try_lock() else {
        return;
    };
    let wall_now = Instant::now();
    let clock: f64 = read(CAMPAIGN_HOUR_CLOCK);
    let previous_clock = menu.last_clock;
    let clock_reset = previous_clock
        .is_some_and(|previous| clock.is_finite() && previous.is_finite() && clock < previous);
    menu.last_clock = clock.is_finite().then_some(clock);
    if clock_reset {
        log::info!(
            "CCU: campaign clock jumped back {:.6} -> {:.6}; clearing shelling state (preserve_warning={returning_from_native_combat})",
            previous_clock.unwrap_or(f64::NAN),
            clock
        );
        reset_after_clock_jump(&mut menu, returning_from_native_combat);
    }
    if active {
        prune_stale_previews(&mut menu);
    }
    abort_barrage_if_conditions_broken(&mut menu, active, clock);
    refresh_entry_hold_targets(&menu, clock);
    if let Some(request) = advance_barrages(&mut menu, active, clock, wall_now) {
        drop(menu);
        launch_raid_request(request);
        return;
    }
    let reports: Vec<BarrageReport> = menu
        .escadras
        .values_mut()
        .filter_map(|state| {
            state
                .barrage
                .as_mut()
                .and_then(|barrage| due_barrage_report(barrage, active, clock, wall_now))
        })
        .collect();
    if !reports.is_empty() {
        drop(menu);
        for report in reports {
            play_barrage_report(report);
        }
        let Ok(locked) = MENU.try_lock() else {
            return;
        };
        menu = locked;
    }
    if active {
        if menu.last_refresh.is_some_and(|last| {
            wall_now.duration_since(last).as_millis() < PREVIEW_REFRESH_MS.into()
        }) {
            drop(menu);
            show_entry_hold_dialogue();
            return;
        }
        menu.last_refresh = Some(wall_now);
    } else {
        menu.last_refresh = None;
    }
    let view = snapshot_preview(&mut menu, active);
    if active {
        refresh_watch_arc(&menu, view.fleet.as_ref(), clock);
    } else {
        clear_watch_arc();
    }
    let aborted_owners: BTreeSet<FleetId> = menu
        .escadras
        .iter()
        .filter_map(|(&fleet, state)| {
            state
                .barrage
                .as_ref()
                .is_some_and(|barrage| barrage.aborted)
                .then_some(fleet)
        })
        .collect();
    visual::prune_interrupted_warning(wall_now, &aborted_owners);
    let fleet_identity = view.fleet.as_ref().map(|fleet| fleet.identity);
    let reserved_others = fleet_identity.map(|fleet| menu.reserved_excluding(fleet));
    let total_reserved = menu.total_reserved();
    drop(menu);
    show_entry_hold_dialogue();

    let total_stock = hgbb_stock::available();
    let available = match reserved_others {
        Some(reserved) => total_stock.saturating_sub(reserved),
        None => total_stock.saturating_sub(total_reserved),
    };
    let previewing =
        view.fleet.is_some() && matches!(view.phase, Display::Preview { .. }) && !view.has_barrage;
    let stock = if previewing { available } else { 0 };
    let lanyard_armed = lanyard_should_arm(
        previewing,
        view.barrage_busy,
        view.fleet.as_ref(),
        view.phase,
        stock,
        view.preview_airborne,
        clock,
    );
    lanyard::set_armed(lanyard_armed);
}

#[derive(Clone, Copy)]
enum Display {
    Closed,
    PickCity,
    Preview { city: [f32; 2], rounds: u32 },
}

/// Opens the shelling menu exactly as a left click on `ALLY_SHELLING` does.
///
/// The map overlay's panel button calls this, so the two controls behave the same. `on_click` only
/// reads `gui` on the `MAP_LOCATION` path, which a `BUTTON` click never reaches, so no element is
/// passed.
///
/// # Safety
/// Game thread with the campaign map live.
pub(crate) unsafe fn open_menu() -> bool {
    on_click(SHELLING_BUTTON, 0, 1)
}

/// The number of shells the map overlay's counter shows for the selected escadra.
///
/// Outside an open artillery selection it is the physical stock minus every *other* escadra's
/// reservations (queued selections plus unlaunched barrage rounds). The selected escadra's own
/// reservation is excluded, so its counter trickles down as its own guns launch rounds, drops
/// immediately when another escadra queues shells or reserves barrage rounds, and jumps back up
/// when another escadra cancels/aborts and releases its reservation. While the selection is open
/// it is still the amount that will be fired, capped at that same available value.
///
/// # Safety
/// Game thread with the campaign map live.
pub(crate) unsafe fn counter_shells() -> u32 {
    let stock = hgbb_stock::available();
    if !ENABLED.load(Relaxed) {
        return stock;
    }
    let selected_id = current_selected_identity();
    let Ok(menu) = MENU.try_lock() else {
        return stock;
    };
    let available = match selected_id {
        Some(fleet) => stock.saturating_sub(menu.reserved_excluding(fleet)),
        None => stock.saturating_sub(menu.total_reserved()),
    };
    let Some(state) = selected_id.and_then(|fleet| menu.state(fleet)) else {
        return available;
    };
    if !state.selecting() {
        return available;
    }
    let planned = state.planned;
    drop(menu);
    // No lock is held across the native reads of the selected fleet.
    selected_fleet().map_or(planned, |fleet| {
        planned.min(fleet.battery.round_limit(available))
    })
}

/// Changes the amount the artillery selection will fire by `steps` adjustments of `step` shells.
///
/// This is what the map overlay's two knobs call, one adjustment at a time. It is inert unless the
/// selection is open, so the knobs only turn the amount between pressing the artillery button and
/// starting to fire, and the cap is the one the menu's own round buttons use.
///
/// # Safety
/// Game thread with the campaign map live.
pub(crate) unsafe fn adjust_rounds(steps: i32, step: u32) {
    if steps == 0 || step == 0 || !ENABLED.load(Relaxed) {
        return;
    }
    let Ok(mut menu) = MENU.try_lock() else {
        return;
    };
    let Some(fleet) = selected_fleet() else {
        return;
    };
    let available = hgbb_stock::available().saturating_sub(menu.reserved_excluding(fleet.identity));
    let limit = fleet.battery.round_limit(available);
    {
        let state = menu.state_mut(fleet.identity);
        if !state.selecting() {
            return;
        }
        state.adjust(i64::from(steps) * i64::from(step), limit);
    }
    menu.last_refresh = None;
}

/// Validates and starts the previewed barrage for one escadra. Returns the battery sound weight
/// on success. `available` is the physical stock after other escadras' reservations; the new
/// barrage's unlaunched rounds enter the ledger as this escadra's own reservation.
///
/// # Safety
/// Call on the game thread with `fleet` the live escadra for `state`.
unsafe fn start_preview_barrage(
    state: &mut EscadraState,
    fleet: &Fleet,
    available: u32,
) -> Option<u32> {
    let city = match state.phase {
        Phase::Preview { city } => city,
        _ => return None,
    };
    if state.barrage.is_some() {
        return None;
    }
    let rounds = state.planned.min(fleet.battery.round_limit(available));
    if rounds == 0 {
        return None;
    }
    let distance = (fleet.position[0] - city[0]).hypot(fleet.position[1] - city[1]);
    let target_airborne = strike::garrison_airborne(city);
    let hit_multiplier = fleet
        .radar
        .hit_multiplier(fleet.position, city, target_airborne);
    let firing_speed_kmh = speed_kmh(fleet.speed_mps);
    if !matches!(
        estimate(
            distance,
            rounds,
            hit_multiplier,
            firing_speed_kmh,
            target_airborne,
        ),
        Some(Estimate::InRange { .. })
    ) {
        state.speed_warning = None;
        return None;
    }
    if too_fast(fleet.speed_mps) {
        state.speed_warning = Some(city);
        log::info!(
            "CCU: shelling blocked: fleet speed {:.1} km/h (limit {:.0} km/h)",
            fleet.speed_mps * 3.6,
            MAX_FIRING_SPEED_KMH
        );
        return None;
    }
    state.speed_warning = None;
    let clock: f64 = read(CAMPAIGN_HOUR_CLOCK);
    if !clock.is_finite() {
        return None;
    }
    let Some(profile) = hgbb_stock::profile() else {
        return None;
    };
    let firing_seconds = fleet.battery.firing_seconds(rounds);
    let seed = clock.to_bits()
        ^ (fleet.identity.1 as u64).rotate_left(17)
        ^ u64::from(city[0].to_bits()).rotate_left(32)
        ^ u64::from(city[1].to_bits()).rotate_left(47);
    let opening_reports_left = fleet.battery.barrels;
    let weight = fleet.battery.sound_weight;
    let visual_origin = visual::drawn_fleet_position(fleet.identity.0).unwrap_or(fleet.position);
    let mut barrage = Barrage {
        fleet: fleet.identity,
        aborted: false,
        profile,
        origin: visual_origin,
        start_clock: None,
        firing_seconds,
        flight_seconds: estimate::flight_seconds(distance),
        battery: fleet.battery,
        ship_ids: fleet.ship_ids.clone(),
        rounds,
        spent_rounds: 0,
        shots: Vec::with_capacity(rounds as usize),
        city_event_triggered: false,
        // One rangefinding round opens the barrage; the loud report and the
        // per-barrel volley resume after the pause.
        next_report: Instant::now() + WallDuration::from_millis(RANGING_PAUSE_MS),
        loud_report_pending: true,
        opening_reports_left,
        burst_reports_left: 0,
        seed,
        city,
    };
    // Firing starts on the pull itself: no wind-up delay before the first shell leaves.
    begin_firing(&mut barrage, clock);
    state.barrage = Some(barrage);
    state.speed_warning = None;
    state.interrupted_at = None;
    Some(weight)
}

/// Interrupts one escadra's active barrage without discarding the rounds already launched. Future
/// rounds stop firing and stay in stock; the launched rounds keep flying and hitting on the map,
/// and the normal end-of-barrage shelling sequence still resolves with that launched count.
///
/// # Safety
/// Call on the game thread with the live campaign clock and a live escadra barrage.
unsafe fn interrupt_barrage(state: &mut EscadraState, clock: f64, reason: &str) -> bool {
    let target_city = state
        .barrage
        .as_ref()
        .map(|barrage| barrage.city)
        .or(state.target_city);
    let Some(barrage) = state.barrage.as_mut() else {
        return false;
    };
    if barrage.aborted {
        return true;
    }
    let fleet = barrage.fleet;
    let _ = charge_launched(barrage, clock);
    let total_rounds = barrage.rounds;
    let period = if total_rounds != 0
        && barrage.firing_seconds.is_finite()
        && barrage.firing_seconds > 0.0
    {
        barrage.firing_seconds / f64::from(total_rounds)
    } else {
        0.0
    };
    let launched = barrage
        .spent_rounds
        .min(u32::try_from(barrage.shots.len()).unwrap_or(u32::MAX))
        .min(total_rounds);
    let interrupted_at = Instant::now();
    state.interrupted_at = Some(interrupted_at);
    visual::arm_interrupted_warning(fleet, target_city, interrupted_at);
    if launched == 0 {
        log::info!("CCU: barrage interrupted ({reason}) before any round launched");
        state.barrage = None;
        state.phase = Phase::Closed;
        state.speed_warning = None;
        state.target_selected_at = None;
        state.target_city = None;
        visual::clear(fleet);
        return false;
    }
    let new_firing_seconds = period * f64::from(launched);
    log::info!(
        "CCU: barrage interrupted ({reason}): {launched} of {total_rounds} rounds already launched keep flying; {} unlaunched rounds stay in stock",
        total_rounds.saturating_sub(launched)
    );
    barrage.rounds = launched;
    barrage.firing_seconds = new_firing_seconds;
    barrage.spent_rounds = launched;
    barrage.aborted = true;
    visual::truncate(fleet, launched);
    state.phase = Phase::Closed;
    state.speed_warning = None;
    true
}

/// Starts the barrage after the lanyard handle was pulled down past the trigger point or clicked
/// with `easy_lanyard`.
unsafe fn fire_from_lanyard() -> bool {
    let Ok(mut menu) = MENU.try_lock() else {
        return false;
    };
    if !ENABLED.load(Relaxed) || !map_ready() {
        return false;
    }
    let Some(fleet) = selected_fleet() else {
        return false;
    };
    let available = hgbb_stock::available().saturating_sub(menu.reserved_excluding(fleet.identity));
    let (preview_city, started) = {
        let state = menu.state_mut(fleet.identity);
        let preview_city = match state.phase {
            Phase::Preview { city } => Some(city),
            _ => None,
        };
        let started = start_preview_barrage(state, &fleet, available);
        (preview_city, started)
    };
    let Some(weight) = started else {
        menu.last_refresh = None;
        return false;
    };
    menu.last_refresh = None;
    lanyard::set_armed(false);
    drop(menu);
    // Shake immediately on the pull that starts the barrage, with the flash of a heavy impact:
    // random FAST_SHAKE impulse in the native missile-launch/nuclear-strike range plus a slow
    // directional shockwave pushed from the target city towards the view center.
    let slow_direction = preview_city
        .and_then(|city| visual::target_screen_position(city))
        .map(|screen| [960.0 - screen[0], 540.0 - screen[1]])
        .filter(|delta| delta[0].hypot(delta[1]) > 1.0)
        .map(|delta| {
            let length = delta[0].hypot(delta[1]);
            [delta[0] / length, delta[1] / length]
        })
        .unwrap_or_else(|| {
            let angle = pick(360) as f32 * (std::f32::consts::TAU / 360.0);
            [angle.cos(), angle.sin()]
        });
    let impulse = 550.0 + pick(251) as f32;
    crate::map_overlay::add_cockpit_shake(impulse, slow_direction);
    // SAFETY: game-thread callback outside MENU lock; GUI root is live.
    sound::shelling_ranging_shot(weight);
    sound::shelling_windup();
    sound::shelling_radio_fire();
    log::info!("CCU: lanyard triggered: barrage started");
    true
}

/// Handles owned controls and left-clicked city markers.
///
/// # Safety
/// `gui` is the borrowed live element handed to the game's ClickFunc on the input thread.
pub(crate) unsafe fn on_click(name: &str, gui: usize, button: usize) -> bool {
    if !ENABLED.load(Relaxed) {
        return false;
    }
    let main = name == SHELLING_BUTTON;
    let owned = main;
    let Ok(mut menu) = MENU.try_lock() else {
        return owned;
    };
    let selected_id = current_selected_identity();
    if read::<u8>(CAMPAIGN_MAP) == 0 {
        // Off-map resets are owned by `tick`; never discard an active reservation from a click.
        if let Some(identity) = selected_id {
            if let Some(state) = menu.escadras.get_mut(&identity) {
                if state.barrage.is_none() {
                    state.phase = Phase::Closed;
                    state.clear_target();
                }
            }
        }
        return owned;
    }
    if !map_ready() || (!owned && (name.starts_with("KEY_ESC") || name.starts_with("QUIT_"))) {
        if let Some(identity) = selected_id {
            if let Some(state) = menu.escadras.get_mut(&identity) {
                state.phase = Phase::Closed;
                state.clear_target();
            }
        }
        return owned;
    }
    let now = Instant::now();
    if button as u32 == 2 {
        let Some(identity) = selected_id else {
            return owned;
        };
        let mut refresh = false;
        let swallow = {
            let Some(state) = menu.escadras.get_mut(&identity) else {
                return owned;
            };
            if matches!(state.phase, Phase::PickCity) {
                // Right-click while picking a city cancels the artillery target selection like
                // native missile targeting (`Gui_ResetButtonDefaults`); consume the click so
                // MAP_MAP cannot move the fleet.
                state.phase = Phase::Closed;
                state.clear_target();
                state.planned = 0;
                state.right_cancel_at = Some(now);
                refresh = true;
                Some(true)
            } else if state.right_cancel_at.is_some_and(|at| {
                now.saturating_duration_since(at).as_millis() < RIGHT_CANCEL_SWALLOW_MS.into()
            }) {
                Some(true)
            } else {
                None
            }
        };
        if refresh {
            menu.last_refresh = None;
        }
        if let Some(result) = swallow {
            return result;
        }
        // Once a city is selected, the target stays programmed and the map is free again:
        // let the native right-click move the fleet instead of consuming it.
        return owned;
    }
    if button as u32 != 1 {
        return owned;
    }
    let selected_phase_closed = selected_id
        .and_then(|identity| menu.state(identity))
        .is_none_or(|state| matches!(state.phase, Phase::Closed));
    if !owned && (name != MAP_MARKER || selected_phase_closed) {
        return false;
    }
    if owned {
        if menu
            .last_control_click
            .is_some_and(|last| now.duration_since(last).as_millis() < CLICK_DEBOUNCE_MS.into())
        {
            return true;
        }
        menu.last_control_click = Some(now);
    }
    menu.last_refresh = None;
    let Some(fleet) = selected_fleet() else {
        return owned;
    };
    let firing_here = menu
        .state(fleet.identity)
        .and_then(|state| state.barrage.as_ref())
        .is_some_and(|barrage| !barrage.aborted && barrage.fleet == fleet.identity);
    // Pressing АРТ.УДАР again while its barrage is under way interrupts shelling: no new
    // rounds launch, already-launched rounds finish their flight/hits and the normal end
    // sequence, and the shelling menu closes.
    if firing_here {
        if main {
            let clock: f64 = read(CAMPAIGN_HOUR_CLOCK);
            {
                let state = menu.state_mut(fleet.identity);
                interrupt_barrage(state, clock, "АРТ.УДАР");
                state.phase = Phase::Closed;
                state.speed_warning = None;
                state.planned = 0;
            }
            drop(menu);
            // SAFETY: game-thread click callback outside MENU lock; GUI root is live.
            sound::shelling_radio_abort();
        }
        return true;
    }
    if main {
        {
            let state = menu.state_mut(fleet.identity);
            if state.barrage.is_some() {
                return true;
            }
            if matches!(state.phase, Phase::Closed) {
                // A press opens a new selection, and the amount starts from nothing.
                state.planned = 0;
                state.speed_warning = None;
                state.phase = Phase::PickCity;
            } else {
                // Pressing the button again cancels the selection.
                state.phase = Phase::Closed;
                state.clear_target();
                state.planned = 0;
            }
        }
        return true;
    }
    if selected_phase_closed {
        return false;
    }
    // SAFETY: the game's live MAP_LOCATION button carries its current Location in gui_l1.
    // Check class and span before taking a by-value coordinate snapshot; never retain the pointer.
    let location: usize = read(gui + offset_of!(Gui, gui_l1) + offset_of!(Link, target));
    if plausible(location)
        && readable_span(location, MAP_POSITION + size_of::<[f32; 2]>())
        && read::<u16>(location + NODE_CODE) == LOCATION_CLASS
    {
        let city: [f32; 2] = read(location + MAP_POSITION);
        if city.iter().all(|coordinate| coordinate.is_finite()) {
            let target_airborne = strike::garrison_airborne(city);
            let state = menu.state_mut(fleet.identity);
            state.phase = Phase::Preview { city };
            state.speed_warning = (too_fast(fleet.speed_mps)
                && target_in_range(fleet.position, city))
            .then_some(city);
            state.right_cancel_at = None;
            state.target_selected_at = Some(now);
            state.target_city = Some(city);
            let initial_tenths = estimate_hits_tenths(
                fleet.position,
                &fleet.radar,
                city,
                state.planned,
                speed_kmh(fleet.speed_mps),
                target_airborne,
            );
            state.target_estimate_tenths = initial_tenths;
            state.target_estimate_threshold_tenths = random_estimate_threshold_tenths();
            state.target_estimate_retyped_at = None;
            state.target_estimate_updated_at = Some(now);
            state.target_adjust_at = None;
        }
    }
    true
}
