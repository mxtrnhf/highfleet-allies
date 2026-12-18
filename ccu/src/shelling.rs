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
    collections::BTreeMap,
    ffi::CStr,
    mem::{offset_of, size_of},
    ops::Range,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
        Mutex,
    },
    time::{Duration as WallDuration, Instant},
};

use crate::patchy::{PatchSession, ReturnType, Trampoline};
use highfleet::{general::SentinelListNode, v1_163::profile::Profile};

use crate::{
    gui, hgbb_stock,
    memory::{rd, readable_span},
    native::{
        plausible, read, GetProfileFn, GET_PROFILE, IN_COMBAT, OFF_ACTIVE, SCENE_FLAGS,
        SHIP_LIST_LIMIT,
    },
    native_layout::{Body, CVec, Creature, Gui, Link, Node, PartStats, SentinelList, NODE_CODE},
    sound,
    time::pick,
};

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
const COPY_STRING: usize = 0x1_4000_56e0;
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
const WATCH_ARC_RADIUS_OUTER: f32 = 80.0;
const WATCH_ARC_RADIUS_INNER: f32 = 77.0;
const WATCH_ARC_ANGULAR_STEP: f32 = 0.05;
/// Warm amber-gold HUD overlay color (`#E89518`) for the first minute-track pass.
const WATCH_ARC_COLOR: u32 = 0xffe8_9518;
const WATCH_TICK_COLOR: u32 = 0xffe8_9518;
/// Clearly brighter yellow for minutes that overlap after the first 60-minute turn.
const WATCH_OVERLAP_COLOR: u32 = 0xffff_ff4d;
/// The clock overlay is intentionally semi-transparent over the watch art.
const WATCH_OVERLAY_ALPHA: f32 = 0.5;
const WATCH_TICK_RADIUS_OUTER: f32 = 79.0;
const WATCH_TICK_RADIUS_INNER: f32 = 68.0;
const WATCH_TICK_HALF_ANGLE: f32 = 0.015;
const WATCH_TICK_ANGULAR_STEP: f32 = 0.05;
/// The artillery arc uses the minute hand, so one full dial turn is 60 minutes.
const WATCH_ARC_FULL_TURN_MINUTES: f64 = 60.0;

const ESCADRA_CLASS: u16 = 0x147;
const LOCATION_CLASS: u16 = 0xc7;
const CREATURE_CLASS: u8 = 0x2f;
const CALIBER_180_MM: i32 = 25;
// Escadra and Location both inherit these Mark fields (not in highfleet-rs).
const MAP_POSITION: usize = 0x150;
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

const BUTTON: &CStr = c"ALLY_SHELLING";
const CANCEL: &CStr = c"ALLY_SHELL_EXIT";
const ROUND_CONTROLS: [(&CStr, &str, i32); 4] = [
    (c"ALLY_SH_M100", "-100", -100),
    (c"ALLY_SH_M10", "-10", -10),
    (c"ALLY_SH_P10", "+10", 10),
    (c"ALLY_SH_P100", "+100", 100),
];
// Registry and click lookups in shared/gui.rs read the inline identifier.
const _: () = {
    let mut index = 0;
    while index < ROUND_CONTROLS.len() {
        assert!(ROUND_CONTROLS[index].0.to_bytes().len() <= 15);
        index += 1;
    }
};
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
const SOUND_GAP_MS: usize = 6_800;
const SOUND_JITTER_MS: usize = 1_000;
const OPENING_SHOT_GAP_MS: u64 = 85;
/// Pause between the single loud opening report and the per-barrel volley.
const LOUD_SHOT_DELAY_MS: u64 = 1_500;
/// Pause between the rangefinding round that opens the barrage and the rest of its reports.
const RANGING_PAUSE_MS: u64 = 1_500;
// Center-origin 1920×1080 cockpit coordinates. The label stays right-aligned
// above the map's coordinate readout; FIRE and CANCEL sit to its left.
const BUTTON_RIGHT: f32 = 407.0;
const BUTTON_Y: f32 = 307.0;
const BUTTON_HEIGHT: f32 = 42.0;
const CLOSED_WIDTH: f32 = 158.0;
const STATUS_WIDTH: f32 = 232.0;
const PREVIEW_WIDTH: f32 = 560.0;
const CANCEL_WIDTH: f32 = 108.0;
const BUTTON_GAP: f32 = 10.0;
const ROUND_BUTTON_WIDTH: f32 = 64.0;
const ROUND_BUTTON_Y: f32 = BUTTON_Y - BUTTON_HEIGHT - BUTTON_GAP;
// VideoTask_RenderMapScene walks stages 60..70. Stage 67 is over the cockpit
// panels (65/66); the default 60 shares an early layer with the city markers.
const COCKPIT_CONTROL_STAGE: i32 = 67;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Selected escadra's active-barrage end clock (absolute campaign hours, as f64 bits) for the
/// watch overlay. Updated by `tick`; read by the native watch render hook.
static WATCH_ARC_ACTIVE: AtomicBool = AtomicBool::new(false);
static WATCH_ARC_END_CLOCK_BITS: AtomicU64 = AtomicU64::new(0);
/// Whether the map-fleet contact lamp should glow: at least one city is within shelling range
/// (100 km) and inside the selected fleet's ground-mode FCR picture.
static LAMP_ON: AtomicBool = AtomicBool::new(false);
static LAMP_REFRESH: Mutex<Option<Instant>> = Mutex::new(None);
static BUTTON_GUI: AtomicUsize = AtomicUsize::new(0);
static CANCEL_GUI: AtomicUsize = AtomicUsize::new(0);
static ROUND_GUI: [AtomicUsize; ROUND_CONTROLS.len()] =
    [const { AtomicUsize::new(0) }; ROUND_CONTROLS.len()];
/// Session-stable escadra identity: the borrowed fleet pointer plus its native `Node::id`.
/// Pointers can be reused after a fleet is destroyed; the id distinguishes the new owner.
type FleetId = (usize, i64);

/// Shelling UI and firing state for one escadra. Active barrages keep their own reservation in the
/// shared ledger; non-selected escadras keep their preview/plan state until they are selected again.
struct EscadraState {
    phase: Phase,
    /// The amount of shells the player has dialled in for this escadra while its artillery
    /// selection is open.
    planned: u32,
    barrage: Option<Barrage>,
    notice: Option<(Instant, String)>,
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
            notice: None,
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
        self.notice = None;
        // Hold the current number until the player leaves the shell-count control alone for the
        // settle interval.
        self.target_adjust_at = Some(Instant::now());
    }

    fn notice(&mut self, now: Instant, text: impl Into<String>) {
        self.notice = Some((now, text.into()));
    }

    fn notice_text(&self, now: Instant) -> Option<String> {
        self.notice
            .as_ref()
            .filter(|(at, _)| now.duration_since(*at).as_millis() < NOTICE_MS.into())
            .map(|(_, text)| text.clone())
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

#[derive(Clone, Copy, Default)]
struct Battery {
    reload_rate: f64,
    loaded_only_rate: f64,
    loaded_only_rounds: u32,
    mounts: u32,
    barrels: u32,
    sound_weight: u32,
}

impl Battery {
    fn round_limit(&self, stock: u32) -> u32 {
        if self.reload_rate > 0.0 {
            stock
        } else {
            self.loaded_only_rounds.min(stock)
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
    /// Set when shelling is interrupted (speed limit, second АРТ.УДАР, ABORT): no new rounds
    /// launch or report, but the rounds already launched finish their map flight/impacts and the
    /// normal end-of-barrage shelling sequence still runs with that launched count.
    aborted: bool,
    profile: usize,
    origin: [f32; 2],
    start_clock: Option<f64>,
    firing_seconds: f64,
    flight_seconds: f64,
    battery: Battery,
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

/// Result of the Shipworks firing preview. Kept as a plain C table so ACES can
/// read the same model without duplicating balance constants.
#[repr(C)]
pub struct ShellingPreview {
    pub status: u8,
    pub reserved: [u8; 3],
    pub distance_km: f32,
    pub range_km: f32,
    pub first_impact_minutes: f32,
    pub expected_hits: f64,
    pub any_hit_percent: f64,
}

pub type PreviewFn = unsafe extern "C" fn(f32, u32, *mut ShellingPreview) -> u8;
pub type StartFn = unsafe extern "C" fn(*const usize, usize, u32, f32, u64, f32, f32) -> u8;

/// Versioned cross-mod entry points. `hf_ccu_shelling_v1` returns null while
/// CCU is disabled, so ACES only offers the scenario when the feature is live.
#[repr(C)]
pub struct ShellingApi {
    pub preview: PreviewFn,
    pub start: StartFn,
}

/// # Safety
/// `out` must point to writable caller storage for one `ShellingPreview`.
unsafe extern "C" fn test_preview(distance_km: f32, rounds: u32, out: *mut ShellingPreview) -> u8 {
    if out.is_null() || !distance_km.is_finite() || distance_km < 0.0 || rounds == 0 {
        return 0;
    }
    let Some(solution) = estimate::estimate(distance_km, rounds, 1.0, 0.0) else {
        return 0;
    };
    let range_km = estimate::range_km();
    let preview = match solution {
        Estimate::OutOfRange {
            distance_km,
            range_km,
        } => ShellingPreview {
            status: 1,
            reserved: [0; 3],
            distance_km,
            range_km,
            first_impact_minutes: 0.0,
            expected_hits: 0.0,
            any_hit_percent: 0.0,
        },
        Estimate::InRange {
            first_impact_minutes,
            expected_hits,
            any_hit_percent,
            ..
        } => ShellingPreview {
            status: 2,
            reserved: [0; 3],
            distance_km,
            range_km,
            first_impact_minutes,
            expected_hits,
            any_hit_percent,
        },
    };
    let status = preview.status;
    out.write_unaligned(preview);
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
    if fleets.is_null()
        || count == 0
        || count > TEST_MAX_FLEETS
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
            incoming_direction,
            target_side,
            campaign: false,
        },
    )
    .into()
}

static SHELLING_API: ShellingApi = ShellingApi {
    preview: test_preview,
    start: test_start,
};

#[no_mangle]
pub extern "C" fn hf_ccu_shelling_v1() -> *const ShellingApi {
    if ENABLED.load(Relaxed) {
        &SHELLING_API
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

/// Called from the `MAPMODE_CLOCK_HR` render branch with the watch element in `RCX`. Draws the
/// outer-ring minute track ticks and a thin arc from the current minute hand to the selected
/// escadra's shelling end time, inside the 160x160 watch gauge (radii <= 80, no overscan).
unsafe extern "C" fn on_clock_hr_render(element: usize) {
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
    let current_minute = (time_of_day * 60.0).rem_euclid(60.0);
    let start_angle = watch_minute_angle(current_minute);
    let remaining_minutes = remaining_hours * WATCH_ARC_FULL_TURN_MINUTES;
    let base_minutes = remaining_minutes.min(WATCH_ARC_FULL_TURN_MINUTES);
    let overlap_minutes =
        (remaining_minutes - WATCH_ARC_FULL_TURN_MINUTES).clamp(0.0, WATCH_ARC_FULL_TURN_MINUTES);
    let base_sweep =
        ((base_minutes / WATCH_ARC_FULL_TURN_MINUTES) * f64::from(std::f32::consts::TAU)) as f32;
    if !start_angle.is_finite() || !base_sweep.is_finite() || base_sweep <= 0.0 {
        return;
    }
    let draw: unsafe extern "win64" fn(usize, f32, f32, f32, f32, u32, f32, f32, f32, u8) =
        std::mem::transmute(DRAW_ARC_RING);
    let center = element + WATCH_ARC_ELEMENT_CENTER;
    set_map_hud_float(0.0);
    // First pass: light the minute-track ticks between the current minute hand and the shelling
    // end (one tick per minute, up to the full 60-minute dial).
    let base_minutes_f32 = base_minutes as f32;
    let base_full_turn = remaining_minutes >= WATCH_ARC_FULL_TURN_MINUTES;
    for minute in 0..60 {
        let tick_minute = minute as f32;
        let delta = (tick_minute - current_minute).rem_euclid(60.0);
        let lit = base_full_turn || (delta > 0.0 && delta <= base_minutes_f32);
        if !lit {
            continue;
        }
        let angle = watch_minute_angle(tick_minute);
        draw(
            center,
            WATCH_TICK_RADIUS_OUTER,
            WATCH_TICK_RADIUS_INNER,
            angle - WATCH_TICK_HALF_ANGLE,
            angle + WATCH_TICK_HALF_ANGLE,
            WATCH_TICK_COLOR,
            WATCH_TICK_ANGULAR_STEP,
            WATCH_OVERLAY_ALPHA,
            WATCH_OVERLAY_ALPHA,
            1,
        );
    }
    draw(
        center,
        WATCH_ARC_RADIUS_OUTER,
        WATCH_ARC_RADIUS_INNER,
        start_angle,
        start_angle + base_sweep,
        WATCH_ARC_COLOR,
        WATCH_ARC_ANGULAR_STEP,
        WATCH_OVERLAY_ALPHA,
        WATCH_OVERLAY_ALPHA,
        1,
    );
    // Minutes beyond the first hour overlap the same dial positions; draw that pass in a
    // slightly lighter shade so the overlap is visible instead of silently clamping.
    if overlap_minutes > 0.0 {
        let overlap_f32 = overlap_minutes as f32;
        let overlap_full_turn = overlap_minutes >= WATCH_ARC_FULL_TURN_MINUTES;
        for minute in 0..60 {
            let tick_minute = minute as f32;
            let delta = (tick_minute - current_minute).rem_euclid(60.0);
            let lit = overlap_full_turn || (delta > 0.0 && delta <= overlap_f32);
            if !lit {
                continue;
            }
            let angle = watch_minute_angle(tick_minute);
            draw(
                center,
                WATCH_TICK_RADIUS_OUTER,
                WATCH_TICK_RADIUS_INNER,
                angle - WATCH_TICK_HALF_ANGLE,
                angle + WATCH_TICK_HALF_ANGLE,
                WATCH_OVERLAP_COLOR,
                WATCH_TICK_ANGULAR_STEP,
                WATCH_OVERLAY_ALPHA,
                WATCH_OVERLAY_ALPHA,
                1,
            );
        }
        let overlap_sweep = ((overlap_minutes / WATCH_ARC_FULL_TURN_MINUTES)
            * f64::from(std::f32::consts::TAU)) as f32;
        draw(
            center,
            WATCH_ARC_RADIUS_OUTER,
            WATCH_ARC_RADIUS_INNER,
            start_angle,
            start_angle + overlap_sweep,
            WATCH_OVERLAP_COLOR,
            WATCH_ARC_ANGULAR_STEP,
            WATCH_OVERLAY_ALPHA,
            WATCH_OVERLAY_ALPHA,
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
    lanyard::install(session)?;
    encounter::install(session)
}

/// Runs after the map simulation and the map's own draws, before the map's fisheye and CRT
/// post-processes, on the game thread.
unsafe extern "C" fn on_map_frame() {
    if !ENABLED.load(Relaxed) || read::<u8>(CAMPAIGN_MAP) == 0 {
        return;
    }
    visual::begin_map_frame();
    // Move the map-mode cockpit panels with the native shake simulation before the map scene
    // draws them later in this frame.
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
        if let Some(state) = selected_id.and_then(|fleet| menu.state(fleet)) {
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
    let targeting_origin = selected_fleet.and_then(|fleet| visual::drawn_fleet_position(fleet));
    // The targeting arrow is drawn at the post-ps_main seam (`on_map_overlay_post`) so its
    // cursor endpoint shares the cursor's unwarped screen space, matching native MISSILE_MARK.
    // The shelling radius around the fleet the selection belongs to, drawn the way the game draws
    // its own strategic missile launch radius: red while the target is out of reach, white once it
    // is inside the range.
    if selecting {
        if let Some(fleet) = selected_fleet {
            let range = estimate::range_km();
            if let Some(centre) = visual::marker_screen_position(fleet) {
                let in_range = match target_city {
                    // A picked city: the ring says whether its firing solution is in range.
                    Some(city) => {
                        targeting_origin.is_some_and(|origin| target_in_range(origin, city))
                    }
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
    if !ENABLED.load(Relaxed) || read::<u8>(CAMPAIGN_MAP) == 0 {
        return;
    }
    lanyard::draw();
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
/// zoom) so the targeting arrow, range ring and shell launch origins all agree on the drawn white
/// fleet marker.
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

fn countdown_text(seconds: f64) -> String {
    if seconds < 60.0 {
        format!("{seconds:.0} S")
    } else {
        format!("{:.1} MIN", seconds / 60.0)
    }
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
    match estimate(distance, rounds, hit_multiplier, speed_kmh) {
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
    for ship in fleet_ships(fleet)? {
        if !is_ship(ship) {
            continue;
        }
        let ships_guns = battery_stats(ship)?;
        battery.reload_rate += ships_guns.reload_rate;
        battery.loaded_only_rate += ships_guns.loaded_only_rate;
        battery.loaded_only_rounds = battery
            .loaded_only_rounds
            .saturating_add(ships_guns.loaded_only_rounds);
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
                let barrels = match crate::memory::native_string(gun + offset_of!(Body, oid))
                    .as_deref()
                    .map(CStr::to_bytes)
                {
                    Some(b"MDL_CANNON_180_2") => 2,
                    Some(b"MDL_CANNON_305_2") => 6,
                    _ => 1,
                };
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

/// Called by the existing game-thread GUI input callback, before rendering.
unsafe fn reset_when_off_map() {
    LAMP_ON.store(false, Relaxed);
    clear_watch_arc();
    lanyard::reset();
    // A CCU shelling raid temporarily leaves the campaign map for Missile.seria. Other escadras'
    // active barrages are paused across that tactical scene and keep their reservations; only
    // untracked previews are discarded. Any other departure from the map clears all shelling state.
    if encounter::scene_active() {
        visual::suspend_interrupted_warning_for_scene();
        if let Ok(mut menu) = MENU.try_lock() {
            menu.last_refresh = None;
            menu.last_control_click = None;
            for state in menu.escadras.values_mut() {
                if state.barrage.is_none() {
                    *state = EscadraState::new();
                }
            }
        }
        return;
    }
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
unsafe fn reset_after_clock_jump(menu: &mut Menu) {
    menu.escadras.clear();
    menu.last_refresh = None;
    menu.last_control_click = None;
    clear_watch_arc();
    visual::clear_interrupted_warning();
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

/// A barrage aborts as soon as its firing fleet exceeds the 100 km/h firing limit. The normal
/// tick continues afterwards with normal map movement/encounters and UI refresh.
unsafe fn abort_barrage_if_too_fast(menu: &mut Menu, active: bool, clock: f64, wall_now: Instant) {
    if !active {
        return;
    }
    let mut changed = false;
    for state in menu.escadras.values_mut() {
        let speed_abort = state
            .barrage
            .as_ref()
            .filter(|barrage| {
                !barrage.aborted && remaining(barrage, clock).is_some_and(|left| left > 0.0)
            })
            .and_then(|barrage| {
                let fleet = live_fleet(barrage.fleet)?;
                let speed_mps: f32 = read(fleet + MAP_SPEED);
                (speed_mps.is_finite() && too_fast(speed_mps)).then_some(speed_mps)
            });
        let Some(speed_mps) = speed_abort else {
            continue;
        };
        let reason = format!(
            "firing fleet speed {:.1} km/h exceeds the {:.0} km/h limit",
            speed_mps * 3.6,
            MAX_FIRING_SPEED_KMH
        );
        interrupt_barrage(state, clock, &reason);
        state.notice(wall_now, "BARRAGE ABORTED");
        changed = true;
    }
    if changed {
        menu.last_refresh = None;
    }
}

/// One barrage (or a same-city combined group) that needs the native single-raid scene.
struct RaidRequest {
    notice_fleets: Vec<FleetId>,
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
unsafe fn finalize_completed_raids(
    menu: &mut Menu,
    clock: f64,
    wall_now: Instant,
) -> Option<RaidRequest> {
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
            for fleet in ids {
                if let Some(state) = menu.escadras.get_mut(&fleet) {
                    state.notice(wall_now, message);
                }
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
            incoming_direction,
            target_side: -1.0,
            campaign: true,
        };
        return Some(RaidRequest {
            notice_fleets: ids,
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
            state.notice(wall_now, "BASE BLEED STOCK UNAVAILABLE");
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
                        notice_fleets: vec![fleet_id],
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
            state.notice(wall_now, "BARRAGE LOST");
            changed = true;
            continue;
        }
        state.barrage = Some(barrage);
    }
    if request.is_none() && active && !raid_busy {
        request = finalize_completed_raids(menu, clock, wall_now);
    }
    if changed {
        menu.last_refresh = None;
    }
    request
}

/// Starts the single native raid scene for a completed/close-range barrage or a combined group.
/// The level loader may invalidate the campaign GUI, so the caller returns immediately after this.
unsafe fn launch_raid_request(request: RaidRequest, wall_now: Instant) {
    let RaidRequest {
        notice_fleets,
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
        if let Ok(mut menu) = MENU.try_lock() {
            for fleet in notice_fleets {
                menu.state_mut(fleet).notice(wall_now, message);
            }
            menu.last_refresh = None;
        }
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
    notice: Option<String>,
    barrage_busy: bool,
    has_barrage: bool,
    preparing: bool,
    firing_left: Option<f64>,
    launch_left: Option<f64>,
    preview_airborne: bool,
}

fn empty_preview() -> PreviewView {
    PreviewView {
        fleet: None,
        phase: Display::Closed,
        notice: None,
        barrage_busy: false,
        has_barrage: false,
        preparing: false,
        firing_left: None,
        launch_left: None,
        preview_airborne: false,
    }
}

unsafe fn snapshot_preview(
    menu: &mut Menu,
    active: bool,
    wall_now: Instant,
    clock: f64,
) -> PreviewView {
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
    let preparing = selected_barrage.is_some_and(|barrage| barrage.start_clock.is_none());
    let firing_left = selected_barrage.and_then(|barrage| remaining(barrage, clock));
    let launch_left = selected_barrage
        .zip(firing_left)
        .map(|(barrage, left)| left - barrage.flight_seconds);
    let notice = state.notice_text(wall_now);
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
        notice,
        barrage_busy,
        has_barrage,
        preparing,
        firing_left,
        launch_left,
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
            estimate(distance, rounds, hit_multiplier, speed_kmh(fleet.speed_mps)),
            Some(Estimate::InRange { .. })
        )
        && clock.is_finite()
        && hgbb_stock::profile().is_some()
}

unsafe fn status_text(view: &PreviewView, stock: u32, total_stock: u32) -> Option<String> {
    let fleet = view.fleet.as_ref()?;
    if view.preparing {
        return Some("PREPARING TO FIRE".into());
    }
    if let Some(left) = view.firing_left {
        if let Some(launch) = view.launch_left.filter(|&launch| launch > 0.0) {
            return Some(format!("FIRING  {} LEFT", countdown_text(launch)));
        }
        if left > 0.0 {
            return Some(format!("LANDING  {} LEFT", countdown_text(left)));
        }
        return Some("SHELLS LANDING".into());
    }
    if let Some(notice) = &view.notice {
        return Some(notice.clone());
    }
    match view.phase {
        Display::Closed => Some("SHELLING".into()),
        Display::PickCity => Some("SELECT A CITY ON THE MAP".into()),
        Display::Preview { city, rounds } => {
            if stock == 0 {
                return Some(if total_stock == 0 {
                    "NO BASE BLEED | BUY CRATES IN SUPPLIES".into()
                } else {
                    "BASE BLEED RESERVED BY ANOTHER BARRAGE".into()
                });
            }
            let rounds = rounds.min(fleet.battery.round_limit(stock));
            if rounds == 0 {
                return Some("0 ROUNDS | SELECT AN AMOUNT".into());
            }
            let distance = (fleet.position[0] - city[0]).hypot(fleet.position[1] - city[1]);
            let hit_multiplier =
                fleet
                    .radar
                    .hit_multiplier(fleet.position, city, view.preview_airborne);
            match estimate(distance, rounds, hit_multiplier, speed_kmh(fleet.speed_mps)) {
                Some(Estimate::OutOfRange {
                    distance_km,
                    range_km,
                }) => Some(format!(
                    "{rounds} ROUNDS | OUT OF RANGE: {distance_km:.0} / {range_km:.0} KM"
                )),
                Some(Estimate::InRange {
                    rounds,
                    first_impact_minutes,
                    expected_hits,
                    any_hit_percent,
                }) => {
                    // The expected count is the scaling quantity; a near-certain "any hit"
                    // percentage can round to 100 at high volumes. The count is for the reference
                    // hull; the raid resolves the real one per ship.
                    let chance = if any_hit_percent < 99.5 {
                        format!(" | {any_hit_percent:.0}%")
                    } else {
                        String::new()
                    };
                    let fire_control = if hit_multiplier > 1.0 { " | FCR" } else { "" };
                    Some(format!(
                        "{} BASE BLEED | ETA {:.1}M | {:.1} HITS ON {width:.0}X{height:.0}M HULL{}{}",
                        rounds,
                        first_impact_minutes,
                        expected_hits,
                        chance,
                        fire_control,
                        width = estimate::REFERENCE_FOOTPRINT.width_m,
                        height = estimate::REFERENCE_FOOTPRINT.height_m,
                    ))
                }
                None => Some("INVALID FIRING SOLUTION".into()),
            }
        }
    }
}

unsafe fn paint_shelling_controls(
    text: Option<String>,
    phase: Display,
    fleet_present: bool,
    previewing: bool,
    has_barrage: bool,
    has_notice: bool,
) {
    if text.is_none()
        && BUTTON_GUI.load(Relaxed) == 0
        && CANCEL_GUI.load(Relaxed) == 0
        && ROUND_GUI.iter().all(|control| control.load(Relaxed) == 0)
    {
        return;
    }
    // SAFETY: the shared scanner and helpers validate the GUI registry on this game-thread
    // callback. Each button addition is followed by a fresh scan before the next one.
    let scan = gui::scan_gui_list();
    if let Some(text) = text {
        let width = if has_barrage {
            STATUS_WIDTH
        } else if has_notice {
            PREVIEW_WIDTH
        } else {
            match phase {
                Display::Closed => CLOSED_WIDTH,
                Display::PickCity => STATUS_WIDTH,
                Display::Preview { .. } => PREVIEW_WIDTH,
            }
        };
        paint_button(
            BUTTON,
            &BUTTON_GUI,
            &scan,
            &text,
            [BUTTON_RIGHT, BUTTON_Y],
            width,
        );
    } else {
        hide_button(BUTTON, &BUTTON_GUI, &scan);
    }
    let planning = fleet_present && (!matches!(phase, Display::Closed) || has_barrage);
    if planning || CANCEL_GUI.load(Relaxed) != 0 {
        let scan = gui::scan_gui_list();
        if planning {
            paint_button(
                CANCEL,
                &CANCEL_GUI,
                &scan,
                if has_barrage { "ABORT" } else { "CANCEL" },
                [BUTTON_RIGHT - PREVIEW_WIDTH - BUTTON_GAP, BUTTON_Y],
                CANCEL_WIDTH,
            );
        } else {
            hide_button(CANCEL, &CANCEL_GUI, &scan);
        }
    }
    for (index, ((name, label, _), kept)) in ROUND_CONTROLS.iter().zip(&ROUND_GUI).enumerate() {
        if previewing {
            let scan = gui::scan_gui_list();
            let right = BUTTON_RIGHT
                - (ROUND_CONTROLS.len() - 1 - index) as f32 * (ROUND_BUTTON_WIDTH + BUTTON_GAP);
            paint_button(
                name,
                kept,
                &scan,
                label,
                [right, ROUND_BUTTON_Y],
                ROUND_BUTTON_WIDTH,
            );
        } else if kept.load(Relaxed) != 0 {
            hide_button(name, kept, &scan);
        }
    }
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
    let clock_reset = menu
        .last_clock
        .is_some_and(|previous| clock.is_finite() && previous.is_finite() && clock < previous);
    menu.last_clock = clock.is_finite().then_some(clock);
    if clock_reset {
        reset_after_clock_jump(&mut menu);
    }
    if active {
        prune_stale_previews(&mut menu);
    }
    abort_barrage_if_too_fast(&mut menu, active, clock, wall_now);
    if let Some(request) = advance_barrages(&mut menu, active, clock, wall_now) {
        drop(menu);
        launch_raid_request(request, wall_now);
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
            return;
        }
        menu.last_refresh = Some(wall_now);
    } else {
        menu.last_refresh = None;
    }
    let view = snapshot_preview(&mut menu, active, wall_now, clock);
    if active {
        refresh_watch_arc(&menu, view.fleet.as_ref(), clock);
    } else {
        clear_watch_arc();
    }
    let interrupted_landing = menu.escadras.values().any(|state| {
        state
            .barrage
            .as_ref()
            .is_some_and(|barrage| barrage.aborted)
    });
    visual::prune_interrupted_warning(wall_now, interrupted_landing);
    let fleet_identity = view.fleet.as_ref().map(|fleet| fleet.identity);
    let reserved_others = fleet_identity.map(|fleet| menu.reserved_excluding(fleet));
    let total_reserved = menu.total_reserved();
    drop(menu);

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
    let has_notice = view.notice.is_some();
    let text = status_text(&view, stock, total_stock);
    paint_shelling_controls(
        text,
        view.phase,
        view.fleet.is_some(),
        previewing,
        view.has_barrage,
        has_notice,
    );
}

#[derive(Clone, Copy)]
enum Display {
    Closed,
    PickCity,
    Preview { city: [f32; 2], rounds: u32 },
}

/// # Safety
/// The scan belongs to this game-thread callback and no native GUI rebuild may intervene.
unsafe fn paint_button(
    name: &CStr,
    kept: &AtomicUsize,
    scan: &gui::GuiScan,
    text: &str,
    [right, y]: [f32; 2],
    width: f32,
) {
    let x = right - width / 2.0;
    let position = [x, y];
    let dimensions = [width, BUTTON_HEIGHT];
    let Some((gui, created)) = gui::get_or_make_with(
        name.to_bytes_with_nul(),
        kept,
        &scan.elements,
        scan.complete,
        || {
            let pointer = gui::allocate_gui();
            if pointer.is_null() {
                return pointer;
            }
            // SAFETY: native constructor produced a fresh GUI. Init copies the static strings;
            // attach transfers the control to the game's root before it can receive input.
            let vtable: usize = read(pointer as usize);
            let init: gui::GuiInitFn = std::mem::transmute(read::<usize>(vtable + 0x2c0));
            init(
                pointer,
                name.as_ptr().cast(),
                x,
                y,
                width,
                BUTTON_HEIGHT,
                c"".as_ptr().cast(),
                c"gui_std".as_ptr().cast(),
                c"gui_std_focus".as_ptr().cast(),
                c"gui_std_click".as_ptr().cast(),
                c"fixed_16".as_ptr().cast(),
                1.0,
            );
            pointer.add(offset_of!(Body, gui)).write(1);
            pointer.add(offset_of!(Body, scalable)).write(0);
            pointer.add(offset_of!(Body, focusable)).write(1);
            pointer.add(offset_of!(Gui, clickable)).write(1);
            pointer
                .add(offset_of!(Body, stage))
                .cast::<i32>()
                .write_unaligned(COCKPIT_CONTROL_STAGE);
            gui::attach_gui(pointer);
            gui::load_gui(pointer as usize);
            pointer
        },
    ) else {
        return;
    };
    if created {
        log::debug!("shelling GUI ready: {name:?} ({x}, {y}) stage {COCKPIT_CONTROL_STAGE}");
    } else {
        let cur_x = read::<f32>(gui + offset_of!(Body, position_x));
        let cur_y = read::<f32>(gui + offset_of!(Body, position_y));
        let cur_w = read::<f32>(gui + 0x218);
        let cur_h = read::<f32>(gui + 0x21c);
        if (cur_x - position[0]).abs() > 0.5
            || (cur_y - position[1]).abs() > 0.5
            || (cur_w - dimensions[0]).abs() > 0.5
            || (cur_h - dimensions[1]).abs() > 0.5
        {
            gui::move_gui_rect(gui, position, dimensions);
        }
    }
    // SAFETY: the live root-owned GUI contains a native text std::string. Assignment
    // synchronously copies exactly these ASCII bytes; Rust never owns its storage.
    let assign: unsafe extern "C" fn(usize, *const u8, usize) -> usize =
        std::mem::transmute(COPY_STRING);
    assign(gui + offset_of!(Gui, text), text.as_ptr(), text.len());
}

unsafe fn hide_button(name: &CStr, kept: &AtomicUsize, scan: &gui::GuiScan) {
    let gui = kept.load(Relaxed);
    if gui::listed_shown(&scan.elements, gui, name.to_bytes_with_nul()) {
        gui::set_gui_active(gui, false);
    } else if scan.complete && !scan.elements.contains(&gui) {
        kept.store(0, Relaxed);
    }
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
    // `BUTTON` is ASCII, so this cannot fail; the literal only keeps a panic out of the game.
    on_click(BUTTON.to_str().unwrap_or("ALLY_SHELLING"), 0, 1)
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
    now: Instant,
) -> Option<u32> {
    let city = match state.phase {
        Phase::Preview { city } => city,
        _ => return None,
    };
    if state.barrage.is_some() {
        state.notice(now, "ANOTHER BARRAGE IS UNDER WAY");
        return None;
    }
    let rounds = state.planned.min(fleet.battery.round_limit(available));
    if rounds == 0 {
        state.notice(
            now,
            if available == 0 {
                if hgbb_stock::available() == 0 {
                    "NO BASE BLEED IN STOCK"
                } else {
                    "BASE BLEED RESERVED BY ANOTHER BARRAGE"
                }
            } else {
                "SELECT A ROUND COUNT"
            },
        );
        return None;
    }
    let distance = (fleet.position[0] - city[0]).hypot(fleet.position[1] - city[1]);
    let target_airborne = strike::garrison_airborne(city);
    let hit_multiplier = fleet
        .radar
        .hit_multiplier(fleet.position, city, target_airborne);
    let firing_speed_kmh = speed_kmh(fleet.speed_mps);
    if !matches!(
        estimate(distance, rounds, hit_multiplier, firing_speed_kmh),
        Some(Estimate::InRange { .. })
    ) {
        state.speed_warning = None;
        state.notice(now, "OUT OF RANGE");
        return None;
    }
    if too_fast(fleet.speed_mps) {
        state.speed_warning = Some(city);
        state.notice(now, "TOO FAST TO SHELL");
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
        state.notice(now, "NO CAMPAIGN CLOCK");
        return None;
    }
    let Some(profile) = hgbb_stock::profile() else {
        state.notice(now, "BASE BLEED STOCK UNAVAILABLE");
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
    let target_city = state.target_city;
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
    visual::arm_interrupted_warning(target_city, interrupted_at);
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

/// Starts the barrage after the lanyard handle was pulled down past the trigger point.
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
    let now = Instant::now();
    let (preview_city, started) = {
        let state = menu.state_mut(fleet.identity);
        let preview_city = match state.phase {
            Phase::Preview { city } => Some(city),
            _ => None,
        };
        let started = start_preview_barrage(state, &fleet, available, now);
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
    log::info!("CCU: lanyard pulled: barrage started");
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
    let main = name.as_bytes() == BUTTON.to_bytes();
    let cancel = name.as_bytes() == CANCEL.to_bytes();
    let adjustment = ROUND_CONTROLS
        .iter()
        .find(|(control, _, _)| name.as_bytes() == control.to_bytes());
    let owned = main || cancel || adjustment.is_some();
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
                state.notice = None;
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
    let available = hgbb_stock::available().saturating_sub(menu.reserved_excluding(fleet.identity));
    let firing_here = menu
        .state(fleet.identity)
        .and_then(|state| state.barrage.as_ref())
        .is_some_and(|barrage| !barrage.aborted && barrage.fleet == fleet.identity);
    if cancel {
        let clock = read(CAMPAIGN_HOUR_CLOCK);
        {
            let state = menu.state_mut(fleet.identity);
            if firing_here {
                interrupt_barrage(state, clock, "CANCEL/ABORT");
                state.notice(now, "BARRAGE ABORTED");
            } else {
                state.target_selected_at = None;
                state.target_city = None;
            }
            state.phase = Phase::Closed;
            state.speed_warning = None;
        }
        drop(menu);
        if firing_here {
            // SAFETY: game-thread click callback outside MENU lock; GUI root is live.
            sound::shelling_radio_abort();
        }
        return true;
    }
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
                state.notice = None;
            }
            drop(menu);
            // SAFETY: game-thread click callback outside MENU lock; GUI root is live.
            sound::shelling_radio_abort();
        }
        return true;
    }
    if let Some((_, _, delta)) = adjustment {
        {
            let state = menu.state_mut(fleet.identity);
            if state.selecting() {
                let limit = fleet.battery.round_limit(available);
                state.adjust(i64::from(*delta), limit);
            }
        }
        return true;
    }
    if main {
        {
            let state = menu.state_mut(fleet.identity);
            if state.barrage.is_some() {
                state.notice(now, "ANOTHER BARRAGE IS UNDER WAY");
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
                state.notice = None;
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
