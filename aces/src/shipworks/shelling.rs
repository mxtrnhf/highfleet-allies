//! Shipworks shelling test backed by CCU's spectator barrage.
//!
//! CCU owns the range, hit-chance and replay model. ACES only stages the
//! currently built roster through FIGHT's normal fleet builder, then asks CCU
//! to run its raid and returns to `Editor.seria`.

use std::{
    ffi::{CStr, CString},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Mutex,
    },
};

use crate::{
    memory::{self, vector_span},
    native::read,
    native_layout::NODE_CODE,
    sound, standalone,
    time::now_ms,
};

use super::{
    controls::{show_slider, EditorControls, SliderKind},
    hide_control, prune_enemy_escadra, show_control, ControlGeometry, BUTTON_GAP, BUTTON_STYLE,
    CLICK_DEBOUNCE_MS, LINK_CLEAR_VECTOR, LINK_NODE_STRIDE, LINK_TARGET, ROW_STYLE,
};

pub(super) const BUTTON: &CStr = c"SW_ACE_SHELL";
pub(super) const LAUNCH: &CStr = c"SW_SHL_LAUNCH";
const ROUNDS: &CStr = c"SW_SHL_ROUNDS";
const DISTANCE: &CStr = c"SW_SHL_DIST";
const TARGET: &CStr = c"SW_SHL_TARGET";
const STATUS: &CStr = c"SW_SHL_STATUS";
const FRAME_WIDTH: usize = 0x1_43a1_58fc;
const FRAME_HEIGHT: usize = 0x1_43a1_3e5c;
const FRIENDLY_LIST: usize = 0x1_43a1_58e0;
const ENEMY_LIST: usize = 0x1_43a1_59c0;
const ESCADRA_CODE: u64 = 0x147;
const LOAD_LEVEL: usize = 0x1_4025_afd0;
const EDITOR_LEVEL: &CStr = c"Editor.seria";
const PANEL_MARGIN: f32 = 36.0;
const ROW_GAP: f32 = 8.0;
const PANEL_WIDTH_IN_TEST_BUTTONS: f32 = 3.2;
const DEFAULT_ROUNDS: u32 = 100;
const DEFAULT_DISTANCE_KM: u32 = 100;
const MAX_ROUNDS: u16 = 200;
const MAX_DISTANCE_KM: u16 = 450;
const TEST_INCOMING_DIRECTION: f32 = -1.0;

const CONTROLS: [&CStr; 5] = [ROUNDS, DISTANCE, TARGET, STATUS, LAUNCH];
static GUIS: [AtomicUsize; CONTROLS.len()] = [const { AtomicUsize::new(0) }; CONTROLS.len()];

#[repr(C)]
struct Preview {
    status: u8,
    reserved: [u8; 3],
    distance_km: f32,
    range_km: f32,
    first_impact_minutes: f32,
    expected_hits: f64,
    any_hit_percent: f64,
}

impl Preview {
    const EMPTY: Self = Self {
        status: 0,
        reserved: [0; 3],
        distance_km: 0.0,
        range_km: 0.0,
        first_impact_minutes: 0.0,
        expected_hits: 0.0,
        any_hit_percent: 0.0,
    };
}

type PreviewFn = unsafe extern "C" fn(f32, u32, *mut Preview) -> u8;
type StartFn = unsafe extern "C" fn(*const usize, usize, u32, f32, u64, f32, f32) -> u8;

#[repr(C)]
struct Api {
    preview: PreviewFn,
    start: StartFn,
}

static API: Mutex<Option<&'static Api>> = Mutex::new(None);
static PROBED: AtomicBool = AtomicBool::new(false);
static LAST_PROBE_MS: AtomicU64 = AtomicU64::new(0);

/// Resolve CCU's versioned API lazily. A failed first probe is retried until the
/// export appears, then the result (including a disabled CCU) is cached.
fn api() -> Option<&'static Api> {
    if let Ok(slot) = API.try_lock() {
        if let Some(api) = *slot {
            return Some(api);
        }
    }
    if PROBED.load(Ordering::Relaxed) {
        return None;
    }
    let now = now_ms();
    if now.wrapping_sub(LAST_PROBE_MS.load(Ordering::Relaxed)) < 500 {
        return None;
    }
    LAST_PROBE_MS.store(now, Ordering::Relaxed);
    let address = unsafe { standalone::find_export(c"hf_ccu_shelling_v1") }?;
    PROBED.store(true, Ordering::Relaxed);
    // SAFETY: only CCU exports this name, and Modloader keeps participant DLLs loaded.
    let get: extern "C" fn() -> *const Api = unsafe { std::mem::transmute(address) };
    let api = unsafe { get().as_ref() }?;
    if let Ok(mut slot) = API.lock() {
        *slot = Some(api);
    }
    Some(api)
}

pub(super) fn available() -> bool {
    api().is_some()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Player,
    Enemy,
}

fn target(allies: usize, enemies: usize) -> Target {
    if enemies > 0 && allies == 0 {
        Target::Enemy
    } else {
        Target::Player
    }
}

impl Target {
    fn side(self) -> f32 {
        match self {
            Self::Player => 1.0,
            Self::Enemy => -1.0,
        }
    }

    fn label(self, allies: usize, enemies: usize) -> String {
        match self {
            Self::Player => format!("TARGET: PLAYER TEAM ({} SHIPS)", 1 + allies),
            Self::Enemy => format!("TARGET: ENEMY TEAM ({enemies} SHIPS)"),
        }
    }
}

#[derive(Clone, Copy)]
struct Request {
    rounds: u32,
    distance_km: f32,
    target: Target,
    seed: u64,
}

static REQUEST: Mutex<Option<Request>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(super) struct DrawContext<'a> {
    pub listed: &'a [usize],
    pub template: usize,
    pub button: [f32; 2],
    pub top: f32,
    pub toolbar_right: f32,
    pub dropdown_open: bool,
    /// Ally and enemy roster counts.
    pub roster: [usize; 2],
}

pub(super) struct Panel {
    open: bool,
    rounds: u32,
    distance_km: u32,
    restore: bool,
    error: Option<&'static CStr>,
    last_click: Option<u64>,
}

impl Panel {
    pub(super) const fn new() -> Self {
        Self {
            open: false,
            rounds: DEFAULT_ROUNDS,
            distance_km: DEFAULT_DISTANCE_KM,
            restore: true,
            error: None,
            last_click: None,
        }
    }

    pub(super) fn open(&mut self) {
        self.open = true;
        self.restore = true;
        self.error = None;
        self.last_click = None;
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.error = None;
    }

    fn estimate(&self) -> Option<Preview> {
        let api = api()?;
        let mut preview = Preview::EMPTY;
        // SAFETY: `preview` is writable caller storage; CCU writes one value.
        unsafe {
            (api.preview)(self.distance_km as f32, self.rounds, &mut preview);
        }
        (preview.status != 0).then_some(preview)
    }

    fn estimate_text(&self) -> CString {
        let Some(preview) = self.estimate() else {
            return c"INVALID FIRING SOLUTION".into();
        };
        let text = match preview.status {
            2 => {
                let chance = if preview.any_hit_percent < 99.5 {
                    format!(" | {:.0}% ANY", preview.any_hit_percent)
                } else {
                    String::new()
                };
                format!(
                    "{:.1} EXPECTED HITS | ETA {:.1} MIN{}",
                    preview.expected_hits, preview.first_impact_minutes, chance
                )
            }
            1 => format!(
                "OUT OF RANGE: {:.0} / {:.0} KM",
                preview.distance_km, preview.range_km
            ),
            _ => "INVALID FIRING SOLUTION".into(),
        };
        CString::new(text).unwrap_or_else(|_| c"INVALID FIRING SOLUTION".into())
    }

    /// Game-thread input. The caller returns `!click`, so an accepted LAUNCH
    /// returns `true` and falls through to FIGHT's comparison.
    pub(super) unsafe fn click(&mut self, name: &str, allies: usize, enemies: usize) -> bool {
        if !self.open || ACTIVE.load(Ordering::Relaxed) {
            return false;
        }
        if name.as_bytes() != LAUNCH.to_bytes() {
            return false;
        }
        let now = now_ms();
        if self
            .last_click
            .is_some_and(|last| now.wrapping_sub(last) <= CLICK_DEBOUNCE_MS)
        {
            return true;
        }
        self.last_click = Some(now);
        let target = target(allies, enemies);
        if target == Target::Enemy && enemies == 0 {
            self.error = Some(c"NO ENEMY SHIPS TO SHELL");
            return true;
        }
        if self.estimate().is_none_or(|preview| preview.status != 2) {
            self.error = Some(c"OUT OF RANGE");
            return true;
        }
        let Ok(mut request) = REQUEST.try_lock() else {
            return true;
        };
        *request = Some(Request {
            rounds: self.rounds,
            distance_km: self.distance_km as f32,
            target,
            seed: now_ms().wrapping_mul(0x9e37_79b9_7f4a_7c15).max(1),
        });
        drop(request);
        self.error = None;
        sound::button("Shipworks shelling launch");
        true
    }

    /// Draw from a complete editor GUI scan, before the native screen render.
    pub(super) unsafe fn draw(&mut self, context: DrawContext<'_>) {
        let DrawContext {
            listed,
            template,
            button: [width, height],
            top,
            toolbar_right,
            dropdown_open,
            roster: [allies, enemies],
        } = context;
        if !self.open || dropdown_open {
            hide(listed);
            return;
        }
        let frame_width = read::<i32>(FRAME_WIDTH) as f32;
        let frame_height = read::<i32>(FRAME_HEIGHT) as f32;
        let panel_width =
            (width * PANEL_WIDTH_IN_TEST_BUTTONS).min(frame_width - 2.0 * PANEL_MARGIN);
        if panel_width <= 0.0 || frame_height <= 0.0 {
            hide(listed);
            return;
        }
        let right = frame_width * 0.5 - PANEL_MARGIN;
        let left = right - panel_width;
        let top = if left < toolbar_right + BUTTON_GAP {
            top + height + ROW_GAP
        } else {
            top
        };
        let step = height + ROW_GAP;
        let row = |index: usize| ControlGeometry {
            position: [left + panel_width * 0.5, top + index as f32 * step],
            dimensions: [panel_width, height],
        };
        let controls = EditorControls { listed, template };
        let rounds = show_slider(
            ROUNDS,
            &GUIS[0],
            controls,
            row(0),
            self.rounds as f32,
            SliderKind::Integer {
                min: 1,
                max: MAX_ROUNDS,
                suffix: c"",
            },
            self.restore,
        );
        let distance = show_slider(
            DISTANCE,
            &GUIS[1],
            controls,
            row(1),
            self.distance_km as f32,
            SliderKind::Integer {
                min: 0,
                max: MAX_DISTANCE_KM,
                suffix: c" KM",
            },
            self.restore,
        );
        self.restore = false;
        let rounds = rounds.round().clamp(1.0, f32::from(MAX_ROUNDS)) as u32;
        let distance = distance.round().clamp(0.0, f32::from(MAX_DISTANCE_KM)) as u32;
        if rounds != self.rounds || distance != self.distance_km {
            self.rounds = rounds;
            self.distance_km = distance;
            self.error = None;
        }
        let target = CString::new(target(allies, enemies).label(allies, enemies))
            .unwrap_or_else(|_| c"TARGET: PLAYER TEAM".into());
        let status = self
            .error
            .map(|text| text.to_owned())
            .unwrap_or_else(|| self.estimate_text());
        show_control(
            TARGET.to_bytes_with_nul(),
            &GUIS[2],
            listed,
            template,
            &target,
            row(2),
            ROW_STYLE,
        );
        show_control(
            STATUS.to_bytes_with_nul(),
            &GUIS[3],
            listed,
            template,
            &status,
            row(3),
            ROW_STYLE,
        );
        show_control(
            LAUNCH.to_bytes_with_nul(),
            &GUIS[4],
            listed,
            template,
            c"LAUNCH",
            row(4),
            BUTTON_STYLE,
        );
    }
}

/// The native sliders own their input; only LAUNCH is a click control here.
pub(super) fn is_control(name: &str) -> bool {
    name.as_bytes() == LAUNCH.to_bytes()
}

pub(super) unsafe fn hide(listed: &[usize]) {
    for (name, gui) in CONTROLS.into_iter().zip(&GUIS) {
        hide_control(name.to_bytes_with_nul(), gui, listed);
    }
}

pub(super) fn requested() -> bool {
    REQUEST.try_lock().is_ok_and(|request| request.is_some())
}

pub(super) fn cancel_request() {
    if let Ok(mut request) = REQUEST.try_lock() {
        *request = None;
    }
}

/// FIGHT runs synchronously after the click. A request left at the next
/// input pass never made it through native ship validation.
pub(super) fn cancel_unhandled_request() {
    if let Ok(mut request) = REQUEST.try_lock() {
        if request.take().is_some() {
            log::warn!("ACES: Shipworks SHELLING FIGHT did not accept the environment");
        }
    }
}

pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Leave the temporary Missile scene and drop the Links staged by FIGHT.
///
/// # Safety
/// Called on the game thread after the native shelling teardown and before
/// `Editor.seria` is loaded.
pub(super) unsafe fn leave() {
    cancel_request();
    if !ACTIVE.swap(false, Ordering::Relaxed) {
        return;
    }
    // SAFETY: these are the native Link vectors staged by FIGHT. Clearing
    // destroys the Links, not their game-owned Escadra targets.
    let clear: unsafe extern "C" fn(usize) = std::mem::transmute(LINK_CLEAR_VECTOR);
    clear(FRIENDLY_LIST);
    clear(ENEMY_LIST);
    prune_enemy_escadra();
    log::info!("ACES: Shipworks SHELLING ended; cleared staging links");
}

type LoadLevel = unsafe extern "C" fn(*const i8, u8, u8);

/// Called at FIGHT's level-load seam, after the native builder has staged the
/// current roster into the friendly or enemy `Escadra`.
///
/// # Safety
/// Called synchronously with FIGHT's live level-load arguments on the game thread.
pub(super) unsafe fn load_fight(resume: u8, flag: u8) {
    let request = REQUEST
        .try_lock()
        .ok()
        .and_then(|mut request| request.take());
    let load: LoadLevel = std::mem::transmute(LOAD_LEVEL);
    let Some(request) = request else {
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    };
    let Some(api) = api() else {
        log::warn!("ACES: Shipworks SHELLING started without CCU");
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    };
    let list = match request.target {
        Target::Player => FRIENDLY_LIST,
        Target::Enemy => ENEMY_LIST,
    };
    let Some(fleet) = fleet(list) else {
        log::warn!("ACES: Shipworks SHELLING found no fleet to shell");
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    };
    ACTIVE.store(true, Ordering::Relaxed);
    let started = (api.start)(
        &fleet as *const usize,
        1,
        request.rounds,
        request.distance_km,
        request.seed,
        TEST_INCOMING_DIRECTION,
        request.target.side(),
    );
    if started == 0 {
        ACTIVE.store(false, Ordering::Relaxed);
        log::warn!("ACES: Shipworks SHELLING was refused by CCU");
        load(EDITOR_LEVEL.as_ptr(), resume, flag);
    }
}

unsafe fn fleet(list: usize) -> Option<usize> {
    let (link, count) = vector_span(list, LINK_NODE_STRIDE, 1)?;
    if count != 1 {
        return None;
    }
    let fleet = read::<usize>(link + LINK_TARGET);
    (memory::rd::<u64>(fleet.wrapping_add(NODE_CODE)) == Some(ESCADRA_CODE)).then_some(fleet)
}
