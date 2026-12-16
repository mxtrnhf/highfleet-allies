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
    ffi::CStr,
    mem::{offset_of, size_of},
    ops::Range,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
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
/// Whether the map-fleet contact lamp should glow: at least one city is within shelling range
/// (100 km) and inside the selected fleet's ground-mode FCR picture.
static LAMP_ON: AtomicBool = AtomicBool::new(false);
static LAMP_REFRESH: Mutex<Option<Instant>> = Mutex::new(None);
static BUTTON_GUI: AtomicUsize = AtomicUsize::new(0);
static CANCEL_GUI: AtomicUsize = AtomicUsize::new(0);
static ROUND_GUI: [AtomicUsize; ROUND_CONTROLS.len()] =
    [const { AtomicUsize::new(0) }; ROUND_CONTROLS.len()];
static MENU: Mutex<Menu> = Mutex::new(Menu {
    phase: Phase::Closed,
    planned: 0,
    barrage: None,
    notice: None,
    speed_warning: None,
    last_clock: None,
    last_refresh: None,
    last_control_click: None,
    right_cancel_at: None,
    target_selected_at: None,
    target_city: None,
    target_estimate_tenths: 0,
    target_estimate_threshold_tenths: TARGET_ESTIMATE_MIN_TENTHS,
    target_estimate_retyped_at: None,
    target_estimate_updated_at: None,
    target_adjust_at: None,
    interrupted_at: None,
});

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

enum Phase {
    Closed,
    PickCity { fleet: (usize, i64) },
    Preview { fleet: (usize, i64), city: [f32; 2] },
}

struct Menu {
    phase: Phase,
    /// The amount of shells the player has dialled in, from the moment the artillery button is
    /// pressed until firing starts. It is the single value the menu's own round buttons, the map
    /// overlay's knobs and the overlay's counter all read; what FIRE sends is this, capped at what
    /// the selected fleet can fire from stock.
    planned: u32,
    barrage: Option<Barrage>,
    notice: Option<(Instant, String)>,
    /// Target city whose FIRE attempt was refused while the fleet was too fast. Shown on the
    /// strategic map until the fleet slows below the limit, changes target, or leaves preview.
    speed_warning: Option<[f32; 2]>,
    last_clock: Option<f64>,
    last_refresh: Option<Instant>,
    last_control_click: Option<Instant>,
    /// Instant a right-click canceled active artillery targeting; short paired click events
    /// immediately after it are swallowed too so the native map move cannot fire.
    right_cancel_at: Option<Instant>,
    /// Wall-clock instant the previewed city was selected; drives the strategic-map target
    /// card's border grow and typewriter reveal. Preserved through an active/interrupted barrage.
    target_selected_at: Option<Instant>,
    /// City whose target card is shown; preserved during an active or interrupted barrage.
    target_city: Option<[f32; 2]>,
    /// Last rendered `EST.HIT` value in tenths of a hit.
    target_estimate_tenths: u32,
    /// Random deadband (1.1..=2.4 hits, in tenths) required before `EST.HIT` updates again.
    target_estimate_threshold_tenths: u32,
    /// Instant the current numeric value started retyping from scratch after an accepted
    /// update; the old value is erased in one frame and the new digits appear one by one.
    target_estimate_retyped_at: Option<Instant>,
    /// Wall-clock instant of the last accepted `EST.HIT` render (or target selection). The next
    /// re-render cannot start until [`TARGET_ESTIMATE_RERENDER_COOLDOWN`] has elapsed.
    target_estimate_updated_at: Option<Instant>,
    /// Wall-clock instant of the most recent shell-count adjustment; `EST.HIT` holds until
    /// [`TARGET_ESTIMATE_SETTLE`] has passed without another touch.
    target_adjust_at: Option<Instant>,
    /// When the player interrupted a barrage; drives the red flashing `ОБСТРЕЛ ПРЕРВАН` label
    /// above the shelling status box.
    interrupted_at: Option<Instant>,
}

fn random_estimate_threshold_tenths() -> u32 {
    TARGET_ESTIMATE_MIN_TENTHS + pick(TARGET_ESTIMATE_THRESHOLD_CHOICES) as u32
}

impl Menu {
    /// Whether the artillery selection is open: a phase other than `Closed`, and no barrage under
    /// way. Only then does anything change `planned`.
    fn selecting(&self) -> bool {
        self.barrage.is_none() && !matches!(self.phase, Phase::Closed)
    }

    /// Changes the dialled-in amount by `delta` shells, keeping it between zero and `limit`.
    fn adjust(&mut self, delta: i64, limit: u32) {
        let current = i64::from(self.planned.min(limit));
        self.planned = (current + delta).clamp(0, i64::from(limit)) as u32;
        self.notice = None;
        self.last_refresh = None;
        // Hold the current number until the player leaves the shell-count control alone
        // for the settle interval.
        self.target_adjust_at = Some(Instant::now());
    }

    fn check_fleet(&mut self, current: Option<&Fleet>) {
        let planned = match self.phase {
            Phase::Closed => return,
            Phase::PickCity { fleet } | Phase::Preview { fleet, .. } => fleet,
        };
        if current.is_none_or(|fleet| fleet.identity != planned) {
            self.phase = Phase::Closed;
            self.speed_warning = None;
            if self.barrage.is_none() {
                self.target_selected_at = None;
                self.target_city = None;
            }
        }
    }

    fn notice(&mut self, now: Instant, text: impl Into<String>) {
        self.notice = Some((now, text.into()));
        self.last_refresh = None;
    }

    fn notice_text(&self, now: Instant) -> Option<String> {
        self.notice
            .as_ref()
            .filter(|(at, _)| now.duration_since(*at).as_millis() < NOTICE_MS.into())
            .map(|(_, text)| text.clone())
    }
}

pub(crate) fn configure(enabled: bool) {
    ENABLED.store(enabled, Relaxed);
    if !enabled {
        LAMP_ON.store(false, Relaxed);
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

/// Installs the post-simulation map visualization and tactical raid.
///
/// # Safety
/// Call during serialized initialization after verifying the Steam 1.163 image base.
/// The fixed seam must remain mapped; patchy rejects a conflicting patch.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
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
    // Move the map-mode cockpit panels with the native shake simulation before the map scene
    // draws them later in this frame.
    crate::map_overlay::apply_panel_shake_at_render();
    // The overlay belongs to the map screen itself, not to the firing plan, so it is drawn
    // before the menu snapshot and independently of whether a fleet is selected. It keeps its own
    // `map_ready` gate, which keeps it off the intro and every other dialogue scene that renders
    // over the map.
    let (
        selecting,
        targeting_fleet,
        target_city,
        firing_fleet,
        speed_warning,
        target_card,
        interrupted,
        barrage_running,
    ) = {
        let Ok(menu) = MENU.try_lock() else {
            return;
        };
        let (targeting, city) = match menu.phase {
            Phase::Closed => (None, None),
            Phase::PickCity { fleet } => (Some(fleet), None),
            Phase::Preview { fleet, city } => (Some(fleet), Some(city)),
        };
        let speed_warning = match menu.phase {
            Phase::Preview { city, .. } => menu.speed_warning.filter(|&warned| warned == city),
            _ => None,
        };
        let target_card =
            menu.target_city
                .zip(menu.target_selected_at)
                .map(|(city, selected_at)| {
                    (
                        city,
                        selected_at,
                        menu.planned,
                        menu.target_estimate_tenths,
                        menu.target_estimate_threshold_tenths,
                        menu.target_estimate_retyped_at,
                        menu.target_estimate_updated_at,
                        menu.target_adjust_at,
                    )
                });
        let interrupted = menu.barrage.as_ref().is_some_and(|barrage| barrage.aborted)
            || menu.interrupted_at.is_some_and(|at| {
                Instant::now().saturating_duration_since(at).as_millis() < NOTICE_MS.into()
            });
        (
            menu.selecting(),
            targeting,
            city,
            menu.barrage.as_ref().map(|barrage| barrage.fleet),
            speed_warning,
            target_card,
            interrupted,
            menu.barrage.is_some(),
        )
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
                    if let Ok(mut menu) = MENU.try_lock() {
                        if menu.target_city == Some(city)
                            && menu.target_selected_at == Some(selected_at)
                            && menu.barrage.is_none()
                        {
                            menu.target_estimate_tenths = candidate;
                            menu.target_estimate_threshold_tenths =
                                random_estimate_threshold_tenths();
                            menu.target_estimate_retyped_at = Some(now);
                            menu.target_estimate_updated_at = Some(now);
                            displayed_tenths = candidate;
                            retyped_at = Some(now);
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
    // The barrage visualization continues even when a different fleet is selected.
    if let Some(fleet) = firing_fleet {
        visual::draw_with_clock(read(CAMPAIGN_HOUR_CLOCK), firing_fleet_marker(fleet));
    }
}

/// Runs after `ps_main` and the `MAPMODE_FLEET` re-draw, before that flush. Draws the lanyard in
/// raw post-`ps_main` screen coordinates; the map-anchored shelling arrow is drawn pre-fisheye in
/// `on_map_frame`.
unsafe extern "C" fn on_map_overlay_post() {
    if !ENABLED.load(Relaxed) || read::<u8>(CAMPAIGN_MAP) == 0 {
        visual::clear_interrupted_warning();
        return;
    }
    lanyard::draw();
}

unsafe fn draw_overlay_arrow() {
    let arrow = {
        let Ok(menu) = MENU.try_lock() else {
            return;
        };
        match menu.phase {
            Phase::PickCity { fleet } => Some((fleet, None)),
            Phase::Preview { fleet, city } => Some((fleet, Some(city))),
            _ => None,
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
unsafe fn live_fleet((fleet, id): (usize, i64)) -> Option<usize> {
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
            visual::record_round(index, true);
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
        identity: (fleet, read(fleet + offset_of!(Node, id))),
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
pub(crate) unsafe fn tick() {
    if !ENABLED.load(Relaxed) {
        LAMP_ON.store(false, Relaxed);
        lanyard::reset();
        return;
    }
    // Leaving the campaign map discards the untracked preview and barrage state.
    if read::<u8>(CAMPAIGN_MAP) == 0 {
        LAMP_ON.store(false, Relaxed);
        visual::clear();
        lanyard::reset();
        if let Ok(mut menu) = MENU.try_lock() {
            menu.phase = Phase::Closed;
            menu.barrage = None;
            menu.speed_warning = None;
            menu.target_selected_at = None;
            menu.target_city = None;
            menu.interrupted_at = None;
        }
        return;
    }
    encounter::reset_abandoned_on_map();
    crate::objective_text::clear_of_hud();
    let active = map_ready();
    refresh_lamp(active);
    // The lanyard's rope physics and pull gesture run every frame, before the 200 ms preview
    // refresh throttle below.
    if let Ok(previewing) = MENU
        .try_lock()
        .map(|menu| active && menu.barrage.is_none() && matches!(menu.phase, Phase::Preview { .. }))
    {
        if lanyard::update(previewing) && fire_from_lanyard() {
            return;
        }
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
        // A loaded campaign clock must not inherit the previous firing plan.
        menu.barrage = None;
        menu.phase = Phase::Closed;
        menu.speed_warning = None;
        menu.target_selected_at = None;
        menu.target_city = None;
        menu.last_refresh = None;
        menu.interrupted_at = None;
        lanyard::reset();
        visual::clear();
    }
    // A barrage aborts as soon as the firing fleet exceeds the 100 km/h firing limit. After
    // the abort the normal tick continues (normal map movement/encounters, UI refresh).
    let speed_abort = if active {
        menu.barrage
            .as_ref()
            .filter(|barrage| !barrage.aborted)
            .and_then(|barrage| {
                let fleet = live_fleet(barrage.fleet)?;
                let speed_mps: f32 = read(fleet + MAP_SPEED);
                (speed_mps.is_finite() && too_fast(speed_mps)).then_some(speed_mps)
            })
    } else {
        None
    };
    if let Some(speed_mps) = speed_abort {
        let clock_now: f64 = read(CAMPAIGN_HOUR_CLOCK);
        let reason = format!(
            "firing fleet speed {:.1} km/h exceeds the {:.0} km/h limit",
            speed_mps * 3.6,
            MAX_FIRING_SPEED_KMH
        );
        interrupt_barrage(&mut menu, clock_now, &reason);
        menu.notice(wall_now, "BARRAGE ABORTED");
    }
    if let Some(barrage) = menu.barrage.as_mut() {
        if barrage.start_clock.is_none()
            && active
            && clock.is_finite()
            && wall_now >= barrage.next_report
        {
            begin_firing(barrage, clock);
        }
        if !charge_launched(barrage, clock) {
            menu.barrage = None;
            menu.phase = Phase::Closed;
            menu.target_selected_at = None;
            menu.target_city = None;
            menu.notice(wall_now, "BASE BLEED STOCK UNAVAILABLE");
            visual::clear();
            return;
        }
        if active && barrage.start_clock.is_some() {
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
                    menu.barrage = None;
                    menu.phase = Phase::Closed;
                    menu.target_selected_at = None;
                    menu.target_city = None;
                    visual::clear();
                    drop(menu);
                    if rounds != 0 && encounter::start(&fleets, volume) {
                        return;
                    }
                    let message = if rounds == 0 {
                        "BARRAGE ABORTED"
                    } else {
                        "BOMBARDMENT COULD NOT START"
                    };
                    log::info!("CCU: close-range shelling handoff failed: {message} at {city:?}");
                    if let Ok(mut menu) = MENU.try_lock() {
                        menu.notice(wall_now, message);
                    }
                    return;
                }
            }
        }
        match remaining(barrage, clock) {
            Some(left) if active && left <= 0.0 => {
                let city = barrage.city;
                let volume = encounter::Bombardment {
                    shots: std::mem::take(&mut barrage.shots),
                    seed: barrage.seed,
                    incoming_direction: if barrage.origin[0] <= city[0] {
                        -1.0
                    } else {
                        1.0
                    },
                    target_side: -1.0,
                    campaign: true,
                };
                menu.barrage = None;
                menu.phase = Phase::Closed;
                menu.target_selected_at = None;
                menu.target_city = None;
                drop(menu);
                // The raid resolves the real shell count from the defenders' own hull sizes, so a
                // preview with no expected hit still opens the scene.
                let message = {
                    let fleets = strike::garrison_fleets(city);
                    if fleets.is_empty() {
                        "BARRAGE: NO GARRISON"
                    } else if encounter::start(&fleets, volume) {
                        return; // The level loader may have invalidated the campaign GUI.
                    } else {
                        "BOMBARDMENT COULD NOT START"
                    }
                };
                log::info!("CCU: {message} at {city:?}");
                if let Ok(mut menu) = MENU.try_lock() {
                    menu.notice(wall_now, message);
                }
                return;
            }
            None if barrage.start_clock.is_some() => {
                menu.barrage = None;
                menu.phase = Phase::Closed;
                menu.target_selected_at = None;
                menu.target_city = None;
                visual::clear();
                menu.notice(wall_now, "BARRAGE LOST");
            }
            _ => {}
        }
    }
    let report = menu.barrage.as_mut().and_then(|barrage| {
        if barrage.aborted
            || !active
            || barrage.start_clock.is_none()
            || wall_now < barrage.next_report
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
    });
    if let Some(report) = report {
        drop(menu);
        // SAFETY: live map GUI; no MENU lock is held across the native sound call.
        match report {
            BarrageReport::Loud(weight) => sound::shelling_loud_shot(weight),
            BarrageReport::Opening(weight) => sound::shelling_opening_shot(weight),
            BarrageReport::Burst(weight) => sound::shelling_burst_shot(weight),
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
    let fleet = if active { selected_fleet() } else { None };
    menu.check_fleet(fleet.as_ref());
    let still_too_fast = fleet
        .as_ref()
        .is_some_and(|fleet| too_fast(fleet.speed_mps));
    let preview_city = match menu.phase {
        Phase::Preview { city, .. } => Some(city),
        _ => None,
    };
    let preview_airborne = match preview_city {
        Some(city) => strike::garrison_airborne(city),
        None => false,
    };
    let preview_in_range = fleet
        .as_ref()
        .zip(preview_city)
        .is_some_and(|(fleet, city)| target_in_range(fleet.position, city));
    if still_too_fast && preview_in_range {
        menu.speed_warning = preview_city;
    } else {
        menu.speed_warning = None;
    }
    let barrage_busy = menu.barrage.is_some();
    let selected_barrage = menu.barrage.as_ref().filter(|barrage| {
        !barrage.aborted
            && fleet
                .as_ref()
                .is_some_and(|fleet| fleet.identity == barrage.fleet)
    });
    let has_barrage = selected_barrage.is_some();
    let preparing = selected_barrage.is_some_and(|barrage| barrage.start_clock.is_none());
    let firing_left = selected_barrage.and_then(|barrage| remaining(barrage, clock));
    let launch_left = selected_barrage
        .zip(firing_left)
        .map(|(barrage, left)| left - barrage.flight_seconds);
    let notice = menu.notice_text(wall_now);
    let phase = match menu.phase {
        Phase::Closed => Display::Closed,
        Phase::PickCity { .. } => Display::PickCity,
        Phase::Preview { city, .. } => Display::Preview {
            city,
            rounds: menu.planned,
        },
    };
    drop(menu);

    let previewing = fleet.is_some() && matches!(phase, Display::Preview { .. }) && !has_barrage;
    let stock = if previewing {
        hgbb_stock::available()
    } else {
        0
    };
    let lanyard_armed = if let (true, Some(fleet), Display::Preview { city, rounds }) =
        (previewing && !barrage_busy, fleet.as_ref(), phase)
    {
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
    } else {
        false
    };
    lanyard::set_armed(lanyard_armed);
    let has_notice = notice.is_some();
    let text = fleet.as_ref().map(|fleet| {
        if preparing {
            "PREPARING TO FIRE".into()
        } else if let Some(left) = firing_left {
            if let Some(launch) = launch_left.filter(|&launch| launch > 0.0) {
                format!("FIRING  {} LEFT", countdown_text(launch))
            } else if left > 0.0 {
                format!("LANDING  {} LEFT", countdown_text(left))
            } else {
                "SHELLS LANDING".into()
            }
        } else if let Some(notice) = notice {
            notice
        } else {
            match phase {
                Display::Closed => "SHELLING".into(),
                Display::PickCity => "SELECT A CITY ON THE MAP".into(),
                Display::Preview { city, rounds } => {
                    if stock == 0 {
                        return "NO BASE BLEED | BUY CRATES IN SUPPLIES".into();
                    }
                    let rounds = rounds.min(fleet.battery.round_limit(stock));
                    if rounds == 0 {
                        return "0 ROUNDS | SELECT AN AMOUNT".into();
                    }
                    let distance = (fleet.position[0] - city[0]).hypot(fleet.position[1] - city[1]);
                    let hit_multiplier = fleet
                        .radar
                        .hit_multiplier(fleet.position, city, preview_airborne);
                    match estimate(distance, rounds, hit_multiplier, speed_kmh(fleet.speed_mps)) {
                        Some(Estimate::OutOfRange {
                            distance_km,
                            range_km,
                        }) => format!(
                            "{rounds} ROUNDS | OUT OF RANGE: {distance_km:.0} / {range_km:.0} KM"
                        ),
                        Some(Estimate::InRange {
                            rounds,
                            first_impact_minutes,
                            expected_hits,
                            any_hit_percent,
                        }) => {
                            // The expected count is the scaling quantity; a near-certain
                            // "any hit" percentage can round to 100 at high volumes. The count
                            // is for the reference hull; the raid resolves the real one per ship.
                            let chance = if any_hit_percent < 99.5 {
                                format!(" | {any_hit_percent:.0}%")
                            } else {
                                String::new()
                            };
                            let fire_control = if hit_multiplier > 1.0 { " | FCR" } else { "" };
                            format!(
                                "{} BASE BLEED | ETA {:.1}M | {:.1} HITS ON {width:.0}X{height:.0}M HULL{}{}",
                                rounds,
                                first_impact_minutes,
                                expected_hits,
                                chance,
                                fire_control,
                                width = estimate::REFERENCE_FOOTPRINT.width_m,
                                height = estimate::REFERENCE_FOOTPRINT.height_m,
                            )
                        }
                        None => "INVALID FIRING SOLUTION".into(),
                    }
                }
            }
        }
    });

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
    let planning = fleet.is_some() && (!matches!(phase, Display::Closed) || has_barrage);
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

/// The number of shells the map overlay's counter shows.
///
/// It is the campaign's available shells, except while the artillery selection is open: then it is
/// the amount that will be fired — zero from the press of the artillery button until the player
/// dials one in, capped at what the selected fleet can fire from stock. Once firing starts it is the
/// available shells again, which the barrage spends as it launches.
///
/// # Safety
/// Game thread with the campaign map live.
pub(crate) unsafe fn counter_shells() -> u32 {
    let stock = hgbb_stock::available();
    if !ENABLED.load(Relaxed) {
        return stock;
    }
    let Ok(menu) = MENU.try_lock() else {
        return stock;
    };
    if !menu.selecting() {
        return stock;
    }
    let planned = menu.planned;
    drop(menu);
    // No lock is held across the native reads of the selected fleet.
    selected_fleet().map_or(planned, |fleet| {
        planned.min(fleet.battery.round_limit(stock))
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
    if !menu.selecting() {
        return;
    }
    let Some(fleet) = selected_fleet() else {
        return;
    };
    menu.check_fleet(Some(&fleet));
    if !menu.selecting() {
        return;
    }
    let limit = fleet.battery.round_limit(hgbb_stock::available());
    menu.adjust(i64::from(steps) * i64::from(step), limit);
}

/// Validates and starts the previewed barrage. Returns the battery sound weight on success.
///
/// # Safety
/// Call on the game thread with `fleet` the live selected escadra for this menu.
unsafe fn start_preview_barrage(menu: &mut Menu, fleet: &Fleet, now: Instant) -> Option<u32> {
    let (planned, city) = match menu.phase {
        Phase::Preview { fleet, city } => (fleet, city),
        _ => return None,
    };
    if menu.barrage.is_some() {
        menu.notice(now, "ANOTHER BARRAGE IS UNDER WAY");
        return None;
    }
    if fleet.identity != planned {
        menu.phase = Phase::Closed;
        menu.speed_warning = None;
        menu.target_selected_at = None;
        menu.target_city = None;
        return None;
    }
    let stock = hgbb_stock::available();
    let rounds = menu.planned.min(fleet.battery.round_limit(stock));
    if rounds == 0 {
        menu.notice(
            now,
            if stock == 0 {
                "NO BASE BLEED IN STOCK"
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
        menu.speed_warning = None;
        menu.notice(now, "OUT OF RANGE");
        return None;
    }
    if too_fast(fleet.speed_mps) {
        menu.speed_warning = Some(city);
        menu.notice(now, "TOO FAST TO SHELL");
        log::info!(
            "CCU: shelling blocked: fleet speed {:.1} km/h (limit {:.0} km/h)",
            fleet.speed_mps * 3.6,
            MAX_FIRING_SPEED_KMH
        );
        return None;
    }
    menu.speed_warning = None;
    let clock: f64 = read(CAMPAIGN_HOUR_CLOCK);
    if !clock.is_finite() {
        menu.notice(now, "NO CAMPAIGN CLOCK");
        return None;
    }
    let Some(profile) = hgbb_stock::profile() else {
        menu.notice(now, "BASE BLEED STOCK UNAVAILABLE");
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
    menu.barrage = Some(barrage);
    menu.speed_warning = None;
    menu.interrupted_at = None;
    Some(weight)
}

/// Interrupts an active barrage without discarding the rounds already launched. Future rounds
/// stop firing and stay in stock; the launched rounds keep flying and hitting on the map, and the
/// normal end-of-barrage shelling sequence still resolves with that launched count.
///
/// # Safety
/// Call on the game thread with the live campaign clock and a live menu barrage.
unsafe fn interrupt_barrage(menu: &mut Menu, clock: f64, reason: &str) -> bool {
    let Some(barrage) = menu.barrage.as_mut() else {
        return false;
    };
    if barrage.aborted {
        return true;
    }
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
    menu.interrupted_at = Some(Instant::now());
    if launched == 0 {
        log::info!("CCU: barrage interrupted ({reason}) before any round launched");
        menu.barrage = None;
        menu.phase = Phase::Closed;
        menu.speed_warning = None;
        menu.target_selected_at = None;
        menu.target_city = None;
        visual::clear();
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
    visual::truncate(launched);
    menu.phase = Phase::Closed;
    menu.speed_warning = None;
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
    menu.check_fleet(Some(&fleet));
    let preview_city = match menu.phase {
        Phase::Preview { city, .. } => Some(city),
        _ => None,
    };
    let now = Instant::now();
    let Some(weight) = start_preview_barrage(&mut menu, &fleet, now) else {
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
    if read::<u8>(CAMPAIGN_MAP) == 0 {
        menu.phase = Phase::Closed;
        menu.barrage = None;
        menu.target_selected_at = None;
        menu.target_city = None;
    }
    if !map_ready() || (!owned && (name.starts_with("KEY_ESC") || name.starts_with("QUIT_"))) {
        menu.phase = Phase::Closed;
        menu.target_selected_at = None;
        menu.target_city = None;
        return owned;
    }
    let now = Instant::now();
    if button as u32 == 2 {
        if matches!(menu.phase, Phase::PickCity { .. }) {
            // Right-click while picking a city cancels the artillery target selection like
            // native missile targeting (`Gui_ResetButtonDefaults`); consume the click so
            // MAP_MAP cannot move the fleet.
            menu.phase = Phase::Closed;
            menu.speed_warning = None;
            menu.target_selected_at = None;
            menu.target_city = None;
            menu.planned = 0;
            menu.notice = None;
            menu.last_refresh = None;
            menu.right_cancel_at = Some(now);
            return true;
        }
        if menu.right_cancel_at.is_some_and(|at| {
            now.saturating_duration_since(at).as_millis() < RIGHT_CANCEL_SWALLOW_MS.into()
        }) {
            return true;
        }
        // Once a city is selected, the target stays programmed and the map is free again:
        // let the native right-click move the fleet instead of consuming it.
        return owned;
    }
    if button as u32 != 1 {
        return owned;
    }
    if !owned && (name != MAP_MARKER || matches!(menu.phase, Phase::Closed)) {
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
    let fleet = selected_fleet();
    menu.check_fleet(fleet.as_ref());
    let Some(fleet) = fleet else {
        return owned;
    };
    let firing_here = menu
        .barrage
        .as_ref()
        .is_some_and(|barrage| !barrage.aborted && barrage.fleet == fleet.identity);
    if cancel {
        if firing_here {
            let clock = read(CAMPAIGN_HOUR_CLOCK);
            interrupt_barrage(&mut menu, clock, "CANCEL/ABORT");
            menu.notice(now, "BARRAGE ABORTED");
        } else {
            menu.target_selected_at = None;
            menu.target_city = None;
        }
        menu.phase = Phase::Closed;
        menu.speed_warning = None;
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
    if firing_here && main {
        let clock: f64 = read(CAMPAIGN_HOUR_CLOCK);
        interrupt_barrage(&mut menu, clock, "АРТ.УДАР");
        menu.phase = Phase::Closed;
        menu.speed_warning = None;
        menu.planned = 0;
        menu.notice = None;
        menu.last_refresh = None;
        drop(menu);
        // SAFETY: game-thread click callback outside MENU lock; GUI root is live.
        sound::shelling_radio_abort();
        return true;
    }
    if firing_here {
        return true;
    }
    if let Some((_, _, delta)) = adjustment {
        if menu.selecting() {
            let limit = fleet.battery.round_limit(hgbb_stock::available());
            menu.adjust(i64::from(*delta), limit);
        }
        return true;
    }
    if main {
        if matches!(menu.phase, Phase::Closed) {
            // A press opens a new selection, and the amount starts from nothing.
            menu.planned = 0;
            menu.speed_warning = None;
            menu.phase = Phase::PickCity {
                fleet: fleet.identity,
            };
        } else {
            // Pressing the button again cancels the selection.
            menu.phase = Phase::Closed;
            menu.speed_warning = None;
            menu.target_selected_at = None;
            menu.target_city = None;
            menu.planned = 0;
            menu.notice = None;
            menu.last_refresh = None;
        }
        return true;
    }
    if matches!(menu.phase, Phase::Closed) {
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
            menu.phase = Phase::Preview {
                fleet: fleet.identity,
                city,
            };
            menu.speed_warning = (too_fast(fleet.speed_mps)
                && target_in_range(fleet.position, city))
            .then_some(city);
            menu.right_cancel_at = None;
            menu.target_selected_at = Some(now);
            menu.target_city = Some(city);
            let target_airborne = strike::garrison_airborne(city);
            let initial_tenths = estimate_hits_tenths(
                fleet.position,
                &fleet.radar,
                city,
                menu.planned,
                speed_kmh(fleet.speed_mps),
                target_airborne,
            );
            menu.target_estimate_tenths = initial_tenths;
            menu.target_estimate_threshold_tenths = random_estimate_threshold_tenths();
            menu.target_estimate_retyped_at = None;
            menu.target_estimate_updated_at = Some(now);
            menu.target_adjust_at = None;
        }
    }
    true
}
