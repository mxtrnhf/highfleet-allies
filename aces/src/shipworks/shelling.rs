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

use hf_mod_support::shelling::{
    ShellingApi as Api, ShellingPreview as Preview, SHELLING_ABI_VERSION,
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
    damage::{self, Replay, Scenario, Slot},
    hide_control, prune_enemy_escadra, show_control, ControlGeometry, BUTTON_GAP, BUTTON_STYLE,
    CLICK_DEBOUNCE_MS, LINK_CLEAR_VECTOR, LINK_NODE_STRIDE, LINK_TARGET, ROW_STYLE, SESSION,
    SIDE_ALLY, SIDE_ENEMY,
};

pub(super) const BUTTON: &CStr = c"SW_ACE_SHELL";
pub(super) const LAUNCH: &CStr = c"SW_SHL_LAUNCH";
const DISTANCE: &CStr = c"SW_SHL_DIST";
const TARGET: &CStr = c"SW_SHL_TARGET";
const STATUS: &CStr = c"SW_SHL_STATUS";
const PRESERVE: &CStr = c"SW_SHL_KEEP";
const VIEW: &CStr = c"SW_SHL_VIEW";
const PAGE: &CStr = c"SW_SHL_PAGE";
const PREV: &CStr = c"SW_SHL_PREV";
const NEXT: &CStr = c"SW_SHL_NEXT";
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
const SCHEMATIC_HEIGHT: f32 = 220.0;
const DEFAULT_ROUNDS: u32 = 100;
const DEFAULT_DISTANCE_KM: u32 = 100;
const MAX_ROUNDS: u32 = 10_000;
const MAX_DISTANCE_KM: u16 = 450;
const TEST_INCOMING_DIRECTION: f32 = -1.0;

const ROUND_CONTROLS: [(&CStr, i32); 4] = [
    (c"SW_SHL_M100", -100),
    (c"SW_SHL_M10", -10),
    (c"SW_SHL_P10", 10),
    (c"SW_SHL_P100", 100),
];
const ROUND_LABELS: [&CStr; 4] = [c"-100", c"-10", c"+10", c"+100"];
static ROUND_GUIS: [AtomicUsize; ROUND_CONTROLS.len()] =
    [const { AtomicUsize::new(0) }; ROUND_CONTROLS.len()];

const PANEL_CONTROLS: [&CStr; 9] = [
    DISTANCE, TARGET, STATUS, LAUNCH, PRESERVE, VIEW, PAGE, PREV, NEXT,
];
static PANEL_GUIS: [AtomicUsize; PANEL_CONTROLS.len()] =
    [const { AtomicUsize::new(0) }; PANEL_CONTROLS.len()];

// `Api`/`Preview` are the shared `hf_ccu_shelling_v2` types from `hf_mod_support::shelling`.

static API: Mutex<Option<Api>> = Mutex::new(None);
static PROBED: AtomicBool = AtomicBool::new(false);
static LAST_PROBE_MS: AtomicU64 = AtomicU64::new(0);

/// Resolve CCU's versioned API lazily. A failed first probe is retried until the
/// export appears, then the result (including a disabled CCU) is cached.
fn api() -> Option<Api> {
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
    // SAFETY: called on the game thread during Shipworks input/tick, after Modloader init.
    let address = unsafe { standalone::find_export(c"hf_ccu_shelling_v2") }?;
    PROBED.store(true, Ordering::Relaxed);
    // SAFETY: only CCU exports this name, and Modloader keeps participant DLLs loaded.
    let get: extern "C" fn() -> *const Api = unsafe { std::mem::transmute(address) };
    let pointer = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| get())) {
        Ok(pointer) if !pointer.is_null() => pointer,
        _ => {
            log::warn!("ACES: CCU hf_ccu_shelling_v2 returned null or panicked");
            return None;
        }
    };
    let base = pointer as usize;
    // Validate the 8-byte header via raw scalar reads before forming any reference or reading
    // function pointers, so an incompatible CCU table is never called.
    if !unsafe { memory::readable_span(base, 2 * std::mem::size_of::<u32>()) } {
        log::warn!("ACES: CCU shelling API header at {base:#x} is unreadable");
        return None;
    }
    let abi_version = unsafe { (base as *const u32).read_unaligned() };
    let struct_size = unsafe { ((base + 4) as *const u32).read_unaligned() };
    if abi_version != SHELLING_ABI_VERSION
        || struct_size < std::mem::size_of::<Api>() as u32
        || !unsafe { memory::readable_span(base, std::mem::size_of::<Api>()) }
    {
        log::warn!(
            "ACES: incompatible CCU shelling API at {base:#x} (abi_version={abi_version}, struct_size={struct_size})"
        );
        return None;
    }
    // SAFETY: full table span verified readable and layout-compatible; copy the plain Copy
    // function-pointer table by value rather than borrowing it for 'static.
    let api = unsafe { *pointer };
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

struct Request {
    rounds: u32,
    distance_km: f32,
    target: Target,
    seed: u64,
    preserve: bool,
    replay: Vec<(Slot, Replay)>,
}

static REQUEST: Mutex<Option<Request>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

struct Battle {
    staged: Vec<(usize, Slot)>,
    preserve: bool,
    replay: Vec<(Slot, Replay)>,
}

static BATTLE: Mutex<Option<Battle>> = Mutex::new(None);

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
    preserve: bool,
    error: Option<&'static CStr>,
    page: Option<usize>,
    last_click: Option<(&'static CStr, u64)>,
}

impl Panel {
    pub(super) const fn new() -> Self {
        Self {
            open: false,
            rounds: DEFAULT_ROUNDS,
            distance_km: DEFAULT_DISTANCE_KM,
            restore: true,
            preserve: false,
            error: None,
            page: None,
            last_click: None,
        }
    }

    pub(super) fn open(&mut self) {
        self.open = true;
        self.restore = true;
        self.error = None;
        self.page = None;
        self.last_click = None;
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.error = None;
        self.page = None;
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
                    "{} SHELLS | {:.1} EXPECTED HITS | ETA {:.1} MIN{}",
                    self.rounds, preview.expected_hits, preview.first_impact_minutes, chance
                )
            }
            1 => format!(
                "{} SHELLS | OUT OF RANGE: {:.0} / {:.0} KM",
                self.rounds, preview.distance_km, preview.range_km
            ),
            _ => "INVALID FIRING SOLUTION".into(),
        };
        CString::new(text).unwrap_or_else(|_| c"INVALID FIRING SOLUTION".into())
    }

    /// Game-thread input. The caller returns `!click`, so an accepted LAUNCH
    /// returns `true` and falls through to FIGHT's comparison. Every other
    /// shelling control is consumed here.
    pub(super) unsafe fn click(&mut self, name: &str, allies: usize, enemies: usize) -> bool {
        if !self.open || ACTIVE.load(Ordering::Relaxed) {
            return false;
        }
        let Some(id) = click_control(name) else {
            return false;
        };
        let now = now_ms();
        if self
            .last_click
            .is_some_and(|(last, at)| last == id && now.wrapping_sub(at) <= CLICK_DEBOUNCE_MS)
        {
            return false;
        }
        self.last_click = Some((id, now));
        if let Some(delta) = round_delta(id) {
            self.rounds =
                (self.rounds as i64 + i64::from(delta)).clamp(1, i64::from(MAX_ROUNDS)) as u32;
            self.error = None;
            sound::button("Shipworks shelling rounds");
            return false;
        }
        if id == PRESERVE {
            self.preserve = !self.preserve;
            sound::button("Shipworks preserve damage");
            return false;
        }
        if id == VIEW {
            self.page = if self.page.is_some() { None } else { Some(0) };
            if self.page.is_none() {
                damage::preview(Scenario::Shelling, None);
            }
            sound::button("Shipworks damage viewer");
            return false;
        }
        if id == PREV || id == NEXT {
            if let Some(index) = self.page {
                let (count, _) = damage::pages(Scenario::Shelling, index);
                if count > 1 {
                    self.page = Some(if id == PREV {
                        (index + count - 1) % count
                    } else {
                        (index + 1) % count
                    });
                    sound::button("Shipworks damage page");
                }
            }
            return false;
        }
        if id != LAUNCH {
            return false;
        }
        let target = target(allies, enemies);
        if target == Target::Enemy && enemies == 0 {
            self.error = Some(c"NO ENEMY SHIPS TO SHELL");
            return false;
        }
        if self.estimate().is_none_or(|preview| preview.status != 2) {
            self.error = Some(c"OUT OF RANGE");
            return false;
        }
        if let Ok(mut battle) = BATTLE.try_lock() {
            *battle = None;
        }
        let replay = if self.preserve {
            damage::replay(Scenario::Shelling)
        } else {
            Vec::new()
        };
        let Ok(mut request) = REQUEST.try_lock() else {
            return false;
        };
        *request = Some(Request {
            rounds: self.rounds,
            distance_km: self.distance_km as f32,
            target,
            seed: now_ms().wrapping_mul(0x9e37_79b9_7f4a_7c15).max(1),
            preserve: self.preserve,
            replay,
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
        let cell = |from: f32, to: f32, y: f32| ControlGeometry {
            position: [left + panel_width * 0.5 * (from + to), y],
            dimensions: [panel_width * (to - from) - ROW_GAP, height],
        };
        let show = |index: usize, text: &CStr, area, style| {
            show_control(
                PANEL_CONTROLS[index].to_bytes_with_nul(),
                &PANEL_GUIS[index],
                listed,
                template,
                text,
                area,
                style,
            );
        };
        if let Some(index) = self.page {
            hide_setup(listed);
            show(5, c"DMG VIEW", row(0), BUTTON_STYLE);
            let (count, page) = damage::pages(Scenario::Shelling, index);
            let title = page.as_ref().map_or_else(
                || c"NO SHELLING RESULTS".into(),
                |page| page.title(index, count),
            );
            show(6, &title, row(1), ROW_STYLE);
            let schematic_top = top + 2.0 * step;
            let schematic_y = schematic_top + SCHEMATIC_HEIGHT * 0.5;
            damage::preview(
                Scenario::Shelling,
                page.map(|page| {
                    (
                        ControlGeometry {
                            position: [
                                left + panel_width * 0.5 + frame_width * 0.5,
                                schematic_y + frame_height * 0.5,
                            ],
                            dimensions: [panel_width, SCHEMATIC_HEIGHT],
                        },
                        page,
                    )
                }),
            );
            let nav_y = schematic_top + SCHEMATIC_HEIGHT + ROW_GAP + height * 0.5;
            show(
                7,
                c"PREV",
                ControlGeometry {
                    position: [left + panel_width * 0.25, nav_y],
                    dimensions: [panel_width * 0.5 - ROW_GAP, height],
                },
                BUTTON_STYLE,
            );
            show(
                8,
                c"NEXT",
                ControlGeometry {
                    position: [left + panel_width * 0.75, nav_y],
                    dimensions: [panel_width * 0.5 - ROW_GAP, height],
                },
                BUTTON_STYLE,
            );
            return;
        }
        hide_viewer(listed);
        damage::preview(Scenario::Shelling, None);
        for (index, (((name, _), gui), label)) in ROUND_CONTROLS
            .iter()
            .zip(&ROUND_GUIS)
            .zip(ROUND_LABELS)
            .enumerate()
        {
            show_control(
                name.to_bytes_with_nul(),
                gui,
                listed,
                template,
                label,
                cell(
                    index as f32 * 0.25,
                    (index + 1) as f32 * 0.25,
                    row(0).position[1],
                ),
                BUTTON_STYLE,
            );
        }
        let controls = EditorControls { listed, template };
        let distance = show_slider(
            DISTANCE,
            &PANEL_GUIS[0],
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
        let distance = distance.round().clamp(0.0, f32::from(MAX_DISTANCE_KM)) as u32;
        if distance != self.distance_km {
            self.distance_km = distance;
            self.error = None;
        }
        let target = CString::new(target(allies, enemies).label(allies, enemies))
            .unwrap_or_else(|_| c"TARGET: PLAYER TEAM".into());
        let status = self
            .error
            .map(|text| text.to_owned())
            .unwrap_or_else(|| self.estimate_text());
        show(1, &target, row(2), ROW_STYLE);
        show(2, &status, row(3), ROW_STYLE);
        show(3, c"LAUNCH", row(4), BUTTON_STYLE);
        show(
            4,
            if self.preserve {
                c"[X] PRESERVE DAMAGE"
            } else {
                c"[ ] PRESERVE DAMAGE"
            },
            row(5),
            BUTTON_STYLE,
        );
        show(5, c"DMG VIEW", row(6), BUTTON_STYLE);
    }
}

fn round_delta(id: &CStr) -> Option<i32> {
    ROUND_CONTROLS
        .iter()
        .find(|(name, _)| *name == id)
        .map(|(_, delta)| *delta)
}

fn click_control(name: &str) -> Option<&'static CStr> {
    ROUND_CONTROLS
        .iter()
        .map(|(id, _)| *id)
        .chain([LAUNCH, PRESERVE, VIEW, PREV, NEXT])
        .find(|id| id.to_bytes() == name.as_bytes())
}

pub(super) fn is_control(name: &str) -> bool {
    click_control(name).is_some()
}

unsafe fn hide_setup(listed: &[usize]) {
    for ((name, _), gui) in ROUND_CONTROLS.iter().zip(&ROUND_GUIS) {
        hide_control(name.to_bytes_with_nul(), gui, listed);
    }
    for index in [0, 1, 2, 3, 4] {
        hide_control(
            PANEL_CONTROLS[index].to_bytes_with_nul(),
            &PANEL_GUIS[index],
            listed,
        );
    }
}

unsafe fn hide_viewer(listed: &[usize]) {
    for index in [6, 7, 8] {
        hide_control(
            PANEL_CONTROLS[index].to_bytes_with_nul(),
            &PANEL_GUIS[index],
            listed,
        );
    }
}

pub(super) unsafe fn hide(listed: &[usize]) {
    hide_setup(listed);
    hide_viewer(listed);
    hide_control(VIEW.to_bytes_with_nul(), &PANEL_GUIS[5], listed);
    damage::preview(Scenario::Shelling, None);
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
    if let Ok(mut battle) = BATTLE.try_lock() {
        *battle = None;
    }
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
    let load: LoadLevel = std::mem::transmute(LOAD_LEVEL);
    let Some(request) = REQUEST
        .try_lock()
        .ok()
        .and_then(|mut request| request.take())
    else {
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    };
    let Request {
        rounds,
        distance_km,
        target,
        seed,
        preserve,
        replay,
    } = request;
    let Some(api) = api() else {
        log::warn!("ACES: Shipworks SHELLING started without CCU");
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    };
    let list = match target {
        Target::Player => FRIENDLY_LIST,
        Target::Enemy => ENEMY_LIST,
    };
    let Some(fleet) = fleet(list) else {
        log::warn!("ACES: Shipworks SHELLING found no fleet to shell");
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    };
    let Ok(state) = SESSION.try_lock() else {
        log::warn!("ACES: Shipworks SHELLING roster is busy");
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    };
    let (allies, enemies) = (state.allies.entries.clone(), state.enemies.entries.clone());
    drop(state);
    let mut staged = Vec::new();
    match target {
        Target::Player => {
            if let Ok(Some(ship)) = damage::stage_editor(fleet, &replay) {
                staged.push((ship, Slot::Editor));
            }
            damage::stage_entries(fleet, SIDE_ALLY, &allies, Slot::Ally, &replay, &mut staged);
        }
        Target::Enemy => {
            damage::stage_entries(
                fleet,
                SIDE_ENEMY,
                &enemies,
                Slot::Enemy,
                &replay,
                &mut staged,
            );
        }
    }
    if staged.is_empty() {
        log::warn!("ACES: Shipworks SHELLING has no surviving ships to stage");
        load(EDITOR_LEVEL.as_ptr(), 0, 0);
        return;
    }
    if let Ok(mut battle) = BATTLE.try_lock() {
        *battle = Some(Battle {
            staged,
            preserve,
            replay,
        });
    }
    ACTIVE.store(true, Ordering::Relaxed);
    let started = (api.start)(
        &fleet as *const usize,
        1,
        rounds,
        distance_km,
        seed,
        TEST_INCOMING_DIRECTION,
        target.side(),
    );
    if started == 0 {
        ACTIVE.store(false, Ordering::Relaxed);
        if let Ok(mut battle) = BATTLE.try_lock() {
            *battle = None;
        }
        log::warn!("ACES: Shipworks SHELLING was refused by CCU");
        load(EDITOR_LEVEL.as_ptr(), resume, flag);
    }
}

/// Called immediately after the native Missile defender spawner has populated
/// its roster. Start a damage encounter so the existing DMG VIEW can show the
/// shelled ships after the raid returns.
pub(super) unsafe fn after_spawn() {
    if !ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let Some(battle) = BATTLE.try_lock().ok().and_then(|mut battle| battle.take()) else {
        return;
    };
    if battle.staged.is_empty() {
        return;
    }
    let Some(roster) = Scenario::Shelling.combat_roster() else {
        log::warn!("ACES: Shipworks SHELLING could not read the spawned roster");
        return;
    };
    damage::begin(
        Scenario::Shelling,
        &roster,
        &battle.staged,
        battle.preserve,
        battle.replay,
    );
}

unsafe fn fleet(list: usize) -> Option<usize> {
    let (link, count) = vector_span(list, LINK_NODE_STRIDE, 1)?;
    if count != 1 {
        return None;
    }
    let fleet = read::<usize>(link + LINK_TARGET);
    (memory::rd::<u64>(fleet.wrapping_add(NODE_CODE)) == Some(ESCADRA_CODE)).then_some(fleet)
}
