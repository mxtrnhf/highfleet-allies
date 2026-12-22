//! The artillery lanyard: a jointed rope and handle hanging under the fleet panel.
//!
//! The rope is a real chain of point-mass joints solved with position-based distance constraints,
//! with the handle block as the heavy end mass. It appears when a city is selected, swings as the
//! map camera pans, settles quickly, and fires after the player grabs the handle and pulls it down
//! while the barrage plan is valid (or, with `easy_lanyard`, after a single click on the handle).
//! Its input uses the game's shared `Input_PushEvent` entry
//! (with a polling fallback) so a press on the handle never starts a map click or drag underneath.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Mutex,
    },
    time::Instant,
};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};

use crate::{
    memory::rd,
    patchy::{PatchSession, ReturnType, Trampoline},
};

use super::visual;

/// Anchor under the artillery controls, in the top-left-origin virtual 1920x1080 frame.
const ANCHOR: [f32; 2] = [1386.0, 322.0];
/// Rest distance anchor-to-handle-centre. The visible rope from the anchor to the top of the block
/// is `REST_LENGTH - HANDLE_LENGTH / 2` = 108 px, 40% shorter than the previous 181 px rope.
const REST_LENGTH: f32 = 132.0;
/// Number of rope segments. Each joint is a real point mass solved against its neighbours.
const ROPE_SEGMENTS: usize = 12;
const ROPE_POINTS: usize = ROPE_SEGMENTS + 1;
const SEGMENT_LENGTH: f32 = REST_LENGTH / ROPE_SEGMENTS as f32;
const CONSTRAINT_ITERATIONS: usize = 12;
const HANDLE_INV_MASS: f32 = 0.45;

const MIN_HANDLE_DISTANCE: f32 = 24.0;
/// The handle block is a thick stroke along the last rope segment.
const HANDLE_LENGTH: f32 = 48.0;
const HANDLE_WIDTH: f32 = 24.0;
const HANDLE_BORDER: f32 = 4.0;
const HANDLE_HIT_MARGIN: f32 = 8.0;
/// Minimum downward drag from the grab point and rope extension before a pull fires.
const PULL_TRIGGER_PX: f32 = 64.0;
const PULL_MIN_EXTENSION_PX: f32 = 32.0;
/// A slow dangle or lazy drag must not trip the lanyard: the pull has to carry real downward
/// speed over a short time window when it passes the travel threshold.
const PULL_TRIGGER_SPEED_PX_S: f32 = 600.0;
const PULL_SPEED_WINDOW_SECONDS: f32 = 0.03;
const PULL_MIN_WINDOW_SECONDS: f32 = 0.012;
const PULL_HISTORY_LEN: usize = 8;
/// The handle cannot be pulled further than this below the rest rope length while grabbed.
const PULL_MAX_PX: f32 = 96.0;
/// Screen-space gravity for the chain, in px/s^2.
const GRAVITY: f32 = 1800.0;
/// Velocity damping per second. Higher values settle the rope back to calm faster.
const ROPE_DAMPING: f32 = 3.2;
const STRETCH_RECOVERY_RATE: f32 = 10.0;
const PAN_SWING_GAIN: f32 = 1.8;
const MAX_PAN_FORCE: f32 = 4200.0;
const MAX_ANCHOR_ACCEL: f32 = 1200.0;
/// Retract speeds in px/s: starts slow and whips the handle back up under the panel.
const RETRACT_MIN_SPEED: f32 = 160.0;
const RETRACT_ACCEL_SPEED: f32 = 1600.0;

const ROPE_GRABBED_COLOR: u32 = 0xffffffff;
const ROPE_SEGMENT_COLORS: [u32; 2] = [0xffc7bda2, 0xffa99f84];
const ROPE_SEGMENT_GAP_PX: f32 = 0.9;
const ROPE_SEGMENT_WIDTH: f32 = 3.0;
const HANDLE_OUTLINE: u32 = 0xff171614;
const HANDLE_READY: u32 = 0xffd8ceb0;
const HANDLE_GRABBED: u32 = 0xffffffff;
const HANDLE_NOTCH: u32 = 0xff35332e;

/// `TARGET_SCREEN_X` / `_Y` and the smooth map zoom scalar, for panning inertia.
const TARGET_SCREEN_X: usize = 0x1_4807_5ce8;
const TARGET_SCREEN_Y: usize = 0x1_4807_5cec;
const MAP_ZOOM_LEVEL: usize = 0x1_403c_11c4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hidden,
    Dropping,
    Free,
    Grabbed,
    Retracting,
}

#[derive(Clone, Copy, Default)]
struct RopePoint {
    pos: [f32; 2],
    vel: [f32; 2],
}

struct Lanyard {
    mode: Mode,
    armed: bool,
    points: [RopePoint; ROPE_POINTS],
    /// Allowed rope stretch factor (>= 1). It rises while grabbed and relaxes after release.
    stretch: f32,
    deploy_length: f32,
    deploy_vel: f32,
    anchor: [f32; 2],
    last_anchor: Option<[f32; 2]>,
    anchor_vel: [f32; 2],
    last_pan_target: Option<[f32; 2]>,
    grab_pointer_y: f32,
    grab_offset: [f32; 2],
    pull_history: [[f32; 2]; PULL_HISTORY_LEN],
    pull_history_len: usize,
    pull_clock: f32,
    last_tick: Option<Instant>,
    last_lmb_down: bool,
}

impl Lanyard {
    const fn new() -> Self {
        Self {
            mode: Mode::Hidden,
            armed: false,
            points: [RopePoint {
                pos: [0.0; 2],
                vel: [0.0; 2],
            }; ROPE_POINTS],
            stretch: 1.0,
            deploy_length: REST_LENGTH,
            deploy_vel: 0.0,
            anchor: ANCHOR,
            last_anchor: None,
            anchor_vel: [0.0; 2],
            last_pan_target: None,
            grab_pointer_y: 0.0,
            grab_offset: [0.0; 2],
            pull_history: [[0.0; 2]; PULL_HISTORY_LEN],
            pull_history_len: 0,
            pull_clock: 0.0,
            last_tick: None,
            last_lmb_down: false,
        }
    }

    fn handle_center(&self) -> [f32; 2] {
        self.points[ROPE_SEGMENTS].pos
    }

    fn handle_direction(&self) -> [f32; 2] {
        let a = self.points[ROPE_SEGMENTS - 1].pos;
        let b = self.points[ROPE_SEGMENTS].pos;
        let delta = [b[0] - a[0], b[1] - a[1]];
        let length = delta[0].hypot(delta[1]);
        if length.is_finite() && length > 0.0001 {
            [delta[0] / length, delta[1] / length]
        } else {
            [0.0, 1.0]
        }
    }

    fn handle_hit(&self, point: [f32; 2]) -> bool {
        let centre = self.handle_center();
        let direction = self.handle_direction();
        let relative = [point[0] - centre[0], point[1] - centre[1]];
        let along = relative[0] * direction[0] + relative[1] * direction[1];
        let across = relative[0] * -direction[1] + relative[1] * direction[0];
        along.abs() <= HANDLE_LENGTH * 0.5 + HANDLE_HIT_MARGIN
            && across.abs() <= HANDLE_WIDTH * 0.5 + HANDLE_HIT_MARGIN
    }

    fn clear_velocities(&mut self) {
        for point in &mut self.points {
            point.vel = [0.0; 2];
        }
    }

    fn place_vertical(&mut self, length: f32) {
        let anchor = self.anchor;
        self.points[0].pos = anchor;
        self.points[0].vel = [0.0; 2];
        for (index, point) in self.points.iter_mut().enumerate().skip(1) {
            let fraction = index as f32 / ROPE_SEGMENTS as f32;
            point.pos = [anchor[0], anchor[1] + length * fraction];
            point.vel = [0.0; 2];
        }
    }

    fn reset_hidden(&mut self) {
        self.mode = Mode::Hidden;
        self.armed = false;
        self.stretch = 1.0;
        self.deploy_length = REST_LENGTH;
        self.deploy_vel = 0.0;
        self.last_anchor = None;
        self.anchor_vel = [0.0; 2];
        self.last_pan_target = None;
        self.last_lmb_down = false;
        self.pull_history_len = 0;
        self.pull_clock = 0.0;
        self.anchor = ANCHOR;
        self.place_vertical(REST_LENGTH);
    }
}

static LANYARD: Mutex<Lanyard> = Mutex::new(Lanyard::new());

/// Position-based rope constraints. Joints can fold/slack in max-only mode, or hold an exact
/// (possibly stretched) segment length in bilateral mode.
fn solve_rope(
    points: &mut [RopePoint; ROPE_POINTS],
    segment_length: f32,
    bilateral: bool,
    pinned_end: bool,
) {
    if !segment_length.is_finite() || segment_length <= 0.0 {
        return;
    }
    let inverse_mass = |index: usize| -> f32 {
        if index == 0 {
            0.0
        } else if index == ROPE_SEGMENTS {
            if pinned_end {
                0.0
            } else {
                HANDLE_INV_MASS
            }
        } else {
            1.0
        }
    };
    for _ in 0..CONSTRAINT_ITERATIONS {
        for index in 0..ROPE_SEGMENTS {
            let a = points[index].pos;
            let b = points[index + 1].pos;
            let delta_x = b[0] - a[0];
            let delta_y = b[1] - a[1];
            let distance = delta_x.hypot(delta_y);
            if !distance.is_finite() || distance <= 0.0001 {
                continue;
            }
            if !bilateral && distance <= segment_length {
                continue;
            }
            let inv_a = inverse_mass(index);
            let inv_b = inverse_mass(index + 1);
            let inv_sum = inv_a + inv_b;
            if inv_sum <= 0.0 {
                continue;
            }
            let correction = (distance - segment_length) / distance;
            let move_a = correction * inv_a / inv_sum;
            let move_b = correction * inv_b / inv_sum;
            points[index].pos[0] += delta_x * move_a;
            points[index].pos[1] += delta_y * move_a;
            points[index + 1].pos[0] -= delta_x * move_b;
            points[index + 1].pos[1] -= delta_y * move_b;
        }
    }
}

// --- input interception through Input_PushEvent ---------------------------------------------

const PUSH_EVENT: usize = 0x1_4017_3910;
const PUSH_EVENT_PROLOGUE: [u8; 6] = [0x4c, 0x8b, 0xdc, 0x53, 0x56, 0x57];
const EVENT_BUTTON_DOWN: u32 = 3;
const EVENT_BUTTON_UP: u32 = 4;
const LEFT_BUTTON_KEYS: [u32; 2] = [1, 0];
const CURSOR_LINK: usize = 0x1_403c_0d38;
const LINK_NODE: usize = 0x8;
const POSITION_X: usize = 0x128;
const POSITION_Y: usize = 0x12c;
const SCREEN_HALF_X: usize = 0x1_4801_fd10;
const SCREEN_HALF_Y: usize = 0x1_4801_fd14;

static EASY_LANYARD: AtomicBool = AtomicBool::new(false);
static PRESS_PENDING: AtomicBool = AtomicBool::new(false);
static PRESS_OWNED: AtomicBool = AtomicBool::new(false);
static PRESS_X: AtomicU32 = AtomicU32::new(0);
static PRESS_Y: AtomicU32 = AtomicU32::new(0);

/// Geometry of the handle as last updated, so the window-thread input hook can hit-test it.
static HIT_VALID: AtomicBool = AtomicBool::new(false);
static HIT_X: AtomicU32 = AtomicU32::new(0);
static HIT_Y: AtomicU32 = AtomicU32::new(0);
static HIT_DX: AtomicU32 = AtomicU32::new(0);
static HIT_DY: AtomicU32 = AtomicU32::new(0);

/// Installs the `Input_PushEvent` detour that swallows presses/releases on the handle.
pub(super) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut push = Trampoline::new();
    push.bytes(&[0x48, 0x83, 0xec, 0x08]); // sub rsp, 8
    push.preserved_call(on_push_event as *const (), &[], &[], ReturnType::Rax);
    push.bytes(&[0x48, 0x83, 0xc4, 0x08]); // add rsp, 8
    push.bytes(&[0x48, 0x85, 0xc0]); // test rax, rax
    push.bytes(&[0x74, 0x02]); // jz +2: keep the event
    push.bytes(&[0x31, 0xd2]); // xor edx, edx: event type 0
    push.bytes(&PUSH_EVENT_PROLOGUE);
    push.relative_jump(PUSH_EVENT + PUSH_EVENT_PROLOGUE.len());
    session
        .detour_trampoline(PUSH_EVENT, PUSH_EVENT_PROLOGUE.len(), push)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

unsafe fn pointer_checked() -> Option<[f32; 2]> {
    let body = rd::<usize>(CURSOR_LINK + LINK_NODE)?;
    if body == 0 {
        return None;
    }
    let x = rd::<f32>(body + POSITION_X)?;
    let y = rd::<f32>(body + POSITION_Y)?;
    let half_x = rd::<f32>(SCREEN_HALF_X)?;
    let half_y = rd::<f32>(SCREEN_HALF_Y)?;
    if !(x.is_finite() && y.is_finite() && half_x.is_finite() && half_y.is_finite()) {
        return None;
    }
    Some([x + half_x, y + half_y])
}

fn handle_contains_stored(point: [f32; 2]) -> bool {
    if !HIT_VALID.load(Relaxed) {
        return false;
    }
    let centre = [
        f32::from_bits(HIT_X.load(Relaxed)),
        f32::from_bits(HIT_Y.load(Relaxed)),
    ];
    let direction = [
        f32::from_bits(HIT_DX.load(Relaxed)),
        f32::from_bits(HIT_DY.load(Relaxed)),
    ];
    if !centre
        .iter()
        .chain(direction.iter())
        .all(|value| value.is_finite())
    {
        return false;
    }
    let relative = [point[0] - centre[0], point[1] - centre[1]];
    let along = relative[0] * direction[0] + relative[1] * direction[1];
    let across = relative[0] * -direction[1] + relative[1] * direction[0];
    along.abs() <= HANDLE_LENGTH * 0.5 + HANDLE_HIT_MARGIN
        && across.abs() <= HANDLE_WIDTH * 0.5 + HANDLE_HIT_MARGIN
}

/// `Input_PushEvent` detour. Swallows the left press that starts on the lanyard handle and its
/// matching release, so the strategic map underneath never starts a drag or click.
unsafe extern "C" fn on_push_event(hge: usize, event_type: u32, key: u32, flags: u32) -> u64 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        on_push_event_inner(hge, event_type, key, flags)
    }))
    .unwrap_or(0)
}

unsafe fn on_push_event_inner(_hge: usize, event_type: u32, key: u32, _flags: u32) -> u64 {
    if event_type == EVENT_BUTTON_UP && LEFT_BUTTON_KEYS.contains(&key) {
        if PRESS_OWNED.swap(false, Relaxed) {
            return 1;
        }
        return 0;
    }
    if event_type != EVENT_BUTTON_DOWN
        || !LEFT_BUTTON_KEYS.contains(&key)
        || !crate::shelling::map_ready()
    {
        return 0;
    }
    let Some(point) = pointer_checked() else {
        return 0;
    };
    if !handle_contains_stored(point) {
        return 0;
    }
    PRESS_X.store(point[0].to_bits(), Relaxed);
    PRESS_Y.store(point[1].to_bits(), Relaxed);
    PRESS_PENDING.store(true, Relaxed);
    PRESS_OWNED.store(true, Relaxed);
    1
}

// --- update and fire trigger ----------------------------------------------------------------

/// Integrates the chain with gravity/inertial pseudo-forces, damping and rope constraints.
#[allow(clippy::too_many_arguments)]
fn integrate_chain(
    points: &mut [RopePoint; ROPE_POINTS],
    dt: f32,
    effective_accel: [f32; 2],
    segment_length: f32,
    bilateral: bool,
) {
    let damping = (-ROPE_DAMPING * dt).exp();
    let mut old = [[0.0f32; 2]; ROPE_POINTS];
    for index in 1..ROPE_POINTS {
        old[index] = points[index].pos;
        let velocity = [
            (points[index].vel[0] + effective_accel[0] * dt) * damping,
            (points[index].vel[1] + effective_accel[1] * dt) * damping,
        ];
        points[index].vel = velocity;
        points[index].pos[0] += velocity[0] * dt;
        points[index].pos[1] += velocity[1] * dt;
    }
    solve_rope(points, segment_length, bilateral, false);
    for index in 1..ROPE_POINTS {
        points[index].vel = [
            ((points[index].pos[0] - old[index][0]) / dt).clamp(-6000.0, 6000.0),
            ((points[index].pos[1] - old[index][1]) / dt).clamp(-6000.0, 6000.0),
        ];
    }
}

fn advance_tick(state: &mut Lanyard, now: Instant) -> f32 {
    let dt = state
        .last_tick
        .map(|last| {
            now.saturating_duration_since(last)
                .as_secs_f32()
                .clamp(0.0, 0.05)
        })
        .unwrap_or(0.0);
    state.last_tick = Some(now);
    dt
}

/// Applies the visibility transitions before any physics runs. Returns `true` when the lanyard is
/// already hidden and the frame can end immediately.
fn apply_visibility(state: &mut Lanyard, visible: bool) -> bool {
    if !visible {
        match state.mode {
            Mode::Hidden => {
                state.reset_hidden();
                HIT_VALID.store(false, Relaxed);
                PRESS_PENDING.store(false, Relaxed);
                return true;
            }
            Mode::Retracting => {}
            _ => {
                // Cancelled or the barrage started: reel the rope/handle back up under the panel.
                state.mode = Mode::Retracting;
                state.armed = false;
                state.deploy_vel = 0.0;
                state.clear_velocities();
                PRESS_PENDING.store(false, Relaxed);
            }
        }
    } else if state.mode == Mode::Hidden {
        state.mode = Mode::Dropping;
        state.armed = false;
        state.stretch = 1.0;
        state.deploy_length = HANDLE_LENGTH * 0.5 + 10.0;
        state.deploy_vel = 0.0;
        state.last_anchor = None;
        state.anchor_vel = [0.0; 2];
        state.last_pan_target = None;
        state.last_lmb_down = false;
        state.anchor = ANCHOR;
        state.clear_velocities();
        let deploy = state.deploy_length;
        state.place_vertical(deploy);
        PRESS_PENDING.store(false, Relaxed);
    } else if state.mode == Mode::Retracting {
        state.mode = Mode::Dropping;
        state.stretch = 1.0;
        state.deploy_length = HANDLE_LENGTH * 0.5 + 10.0;
        state.deploy_vel = 0.0;
        state.clear_velocities();
        let deploy = state.deploy_length;
        state.place_vertical(deploy);
        PRESS_PENDING.store(false, Relaxed);
    }
    false
}

/// Tracks the panel anchor and camera panning, returning the gravity + inertial acceleration used
/// by the rope integrator this frame.
unsafe fn update_anchor(state: &mut Lanyard, dt: f32) -> [f32; 2] {
    let anchor = {
        let panel = crate::map_overlay::fleet_panel_native_shake();
        [ANCHOR[0] + panel[0], ANCHOR[1] + panel[1]]
    };
    if anchor.iter().all(|value| value.is_finite()) {
        state.anchor = anchor;
    } else {
        state.anchor = ANCHOR;
    }
    state.points[0].pos = state.anchor;
    state.points[0].vel = [0.0; 2];

    let anchor_vel = state
        .last_anchor
        .filter(|_| dt > 0.0)
        .map(|last| {
            [
                (state.anchor[0] - last[0]) / dt,
                (state.anchor[1] - last[1]) / dt,
            ]
        })
        .unwrap_or([0.0; 2]);
    let anchor_acc = if dt > 0.0 {
        [
            ((anchor_vel[0] - state.anchor_vel[0]) / dt).clamp(-MAX_ANCHOR_ACCEL, MAX_ANCHOR_ACCEL),
            ((anchor_vel[1] - state.anchor_vel[1]) / dt).clamp(-MAX_ANCHOR_ACCEL, MAX_ANCHOR_ACCEL),
        ]
    } else {
        [0.0; 2]
    };
    state.anchor_vel = anchor_vel;
    state.last_anchor = Some(state.anchor);

    // Camera panning moves the map backdrop; the hanging chain lags opposite that screen motion.
    let mut pan_force = [0.0f32; 2];
    let target_pan = match (
        rd::<f32>(TARGET_SCREEN_X),
        rd::<f32>(TARGET_SCREEN_Y),
        rd::<f32>(MAP_ZOOM_LEVEL),
    ) {
        (Some(x), Some(y), Some(zoom)) if x.is_finite() && y.is_finite() && zoom.is_finite() => {
            Some(([x, y], zoom.abs().max(0.01)))
        }
        _ => None,
    };
    if let Some((target, zoom)) = target_pan {
        if let Some(previous) = state.last_pan_target.filter(|_| dt > 0.0) {
            let background_velocity = [
                -(target[0] - previous[0]) * zoom / dt,
                -(target[1] - previous[1]) * zoom / dt,
            ];
            pan_force = [
                (background_velocity[0] * PAN_SWING_GAIN).clamp(-MAX_PAN_FORCE, MAX_PAN_FORCE),
                (background_velocity[1] * PAN_SWING_GAIN * 0.4)
                    .clamp(-MAX_PAN_FORCE, MAX_PAN_FORCE),
            ];
        }
        state.last_pan_target = Some(target);
    } else {
        state.last_pan_target = None;
    }

    [
        pan_force[0] - anchor_acc[0],
        GRAVITY + pan_force[1] - anchor_acc[1],
    ]
}

struct PointerInput {
    pointer: Option<[f32; 2]>,
    held: bool,
    clicked: bool,
}

/// Polls the pointer and handles the press that grabs the handle, logging rejected presses.
unsafe fn handle_pointer(
    pointer: Option<[f32; 2]>,
    state: &mut Lanyard,
    visible: bool,
) -> PointerInput {
    let lmb_down = (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0;
    let event_press = PRESS_PENDING.swap(false, Relaxed);
    let poll_press =
        lmb_down && !state.last_lmb_down && pointer.is_some_and(|point| state.handle_hit(point));
    state.last_lmb_down = lmb_down;
    let pressed = visible && (event_press || poll_press);
    let held = PRESS_OWNED.load(Relaxed) || lmb_down;
    let mut clicked = false;

    if pressed {
        if event_press {
            PRESS_OWNED.store(true, Relaxed);
        }
        let press_point = if event_press {
            let stored = [
                f32::from_bits(PRESS_X.load(Relaxed)),
                f32::from_bits(PRESS_Y.load(Relaxed)),
            ];
            stored
                .iter()
                .all(|value| value.is_finite())
                .then_some(stored)
                .or(pointer)
        } else {
            pointer
        };
        let mode_name = match state.mode {
            Mode::Hidden => "hidden",
            Mode::Dropping => "dropping",
            Mode::Free => "free",
            Mode::Grabbed => "grabbed",
            Mode::Retracting => "retracting",
        };
        match press_point {
            Some(point) if state.mode == Mode::Free => {
                let bob = state.handle_center();
                state.mode = Mode::Grabbed;
                state.clear_velocities();
                state.grab_pointer_y = point[1];
                state.grab_offset = [bob[0] - point[0], bob[1] - point[1]];
                state.pull_history_len = 0;
                state.pull_clock = 0.0;
                clicked = true;
                log::info!(
                    "CCU: lanyard grabbed at ({:.0},{:.0}), handle ({:.0},{:.0})",
                    point[0],
                    point[1],
                    bob[0],
                    bob[1]
                );
            }
            Some(point) => {
                log::info!(
                    "CCU: lanyard press ignored at ({:.0},{:.0}): armed={} mode={mode_name}",
                    point[0],
                    point[1],
                    state.armed
                );
            }
            None => {
                log::info!(
                    "CCU: lanyard press without pointer: armed={} mode={mode_name}",
                    state.armed
                );
            }
        }
    }
    PointerInput {
        pointer,
        held,
        clicked,
    }
}

fn update_dropping(state: &mut Lanyard, dt: f32) {
    if dt > 0.0 {
        state.deploy_vel += GRAVITY * dt;
        state.deploy_length += state.deploy_vel * dt;
        if state.deploy_length >= REST_LENGTH {
            state.deploy_length = REST_LENGTH;
            state.deploy_vel = 0.0;
            state.stretch = 1.0;
            state.mode = Mode::Free;
        }
    }
    let deploy = state.deploy_length;
    state.place_vertical(deploy);
}

fn record_pull_sample(state: &mut Lanyard, dt: f32, pointer_y: f32) {
    if dt <= 0.0 {
        return;
    }
    state.pull_clock += dt;
    let sample = [state.pull_clock, pointer_y];
    let len = state.pull_history_len;
    if len < PULL_HISTORY_LEN {
        state.pull_history[len] = sample;
        state.pull_history_len = len + 1;
    } else {
        state.pull_history.copy_within(1..PULL_HISTORY_LEN, 0);
        state.pull_history[PULL_HISTORY_LEN - 1] = sample;
    }
}

fn pull_down_speed(state: &Lanyard) -> f32 {
    if state.pull_history_len < 2 {
        return 0.0;
    }
    let newest = state.pull_history[state.pull_history_len - 1];
    let mut reference = 0;
    for index in (0..state.pull_history_len - 1).rev() {
        reference = index;
        if newest[0] - state.pull_history[index][0] >= PULL_SPEED_WINDOW_SECONDS {
            break;
        }
    }
    let span = newest[0] - state.pull_history[reference][0];
    if span >= PULL_MIN_WINDOW_SECONDS {
        (newest[1] - state.pull_history[reference][1]) / span
    } else {
        0.0
    }
}

/// Updates the pinned-handle rope while grabbed and reports whether the pull triggered firing.
fn update_grabbed(
    state: &mut Lanyard,
    visible: bool,
    dt: f32,
    effective_accel: [f32; 2],
    pointer: Option<[f32; 2]>,
    held: bool,
) -> bool {
    if !held || pointer.is_none() || !visible {
        state.mode = if visible {
            Mode::Free
        } else {
            Mode::Retracting
        };
        return false;
    }
    let Some(point) = pointer else {
        return false;
    };

    // Interior joints keep falling/sagging while the handle is pinned to the pointer.
    if dt > 0.0 {
        let damping = (-ROPE_DAMPING * dt).exp();
        for index in 1..ROPE_SEGMENTS {
            let velocity = [
                (state.points[index].vel[0] + effective_accel[0] * dt) * damping,
                (state.points[index].vel[1] + effective_accel[1] * dt) * damping,
            ];
            state.points[index].vel = velocity;
            state.points[index].pos[0] += velocity[0] * dt;
            state.points[index].pos[1] += velocity[1] * dt;
        }
    }
    let raw = [
        point[0] + state.grab_offset[0],
        point[1] + state.grab_offset[1],
    ];
    let delta = [raw[0] - state.anchor[0], raw[1] - state.anchor[1]];
    let distance = delta[0].hypot(delta[1]);
    let max_total = REST_LENGTH + PULL_MAX_PX;
    let clamped = distance.clamp(MIN_HANDLE_DISTANCE, max_total);
    let direction = if distance > 0.0001 {
        [delta[0] / distance, delta[1] / distance]
    } else {
        state.handle_direction()
    };
    let centre = [
        state.anchor[0] + direction[0] * clamped,
        state.anchor[1] + direction[1] * clamped,
    ];
    let previous = state.handle_center();
    let velocity = if dt > 0.0 {
        [
            ((centre[0] - previous[0]) / dt).clamp(-4000.0, 4000.0),
            ((centre[1] - previous[1]) / dt).clamp(-4000.0, 4000.0),
        ]
    } else {
        state.points[ROPE_SEGMENTS].vel
    };
    state.points[ROPE_SEGMENTS].pos = centre;
    state.points[ROPE_SEGMENTS].vel = velocity;
    let stretched = clamped > REST_LENGTH;
    state.stretch = (clamped / REST_LENGTH).max(1.0);
    if stretched {
        solve_rope(
            &mut state.points,
            clamped / ROPE_SEGMENTS as f32,
            true,
            true,
        );
    } else {
        solve_rope(&mut state.points, SEGMENT_LENGTH, false, true);
    }
    state.points[0].pos = state.anchor;
    let down = point[1] - state.grab_pointer_y;
    let extension = clamped - REST_LENGTH;
    record_pull_sample(state, dt, point[1]);
    let real_pull = pull_down_speed(state) >= PULL_TRIGGER_SPEED_PX_S;
    let fired =
        state.armed && down >= PULL_TRIGGER_PX && extension >= PULL_MIN_EXTENSION_PX && real_pull;
    if fired {
        state.mode = Mode::Retracting;
        state.armed = false;
        state.pull_history_len = 0;
    }
    fired
}

fn update_free(state: &mut Lanyard, dt: f32, effective_accel: [f32; 2]) {
    if dt <= 0.0 {
        return;
    }
    let recovering = state.stretch > 1.001;
    if recovering {
        state.stretch = 1.0 + (state.stretch - 1.0) * (-STRETCH_RECOVERY_RATE * dt).exp();
        if state.stretch <= 1.001 {
            state.stretch = 1.0;
        }
    }
    let segment_length = if recovering {
        SEGMENT_LENGTH * state.stretch
    } else {
        SEGMENT_LENGTH
    };
    integrate_chain(
        &mut state.points,
        dt,
        effective_accel,
        segment_length,
        recovering,
    );
    state.points[0].pos = state.anchor;
    if !state
        .points
        .iter()
        .all(|point| point.pos.iter().all(|value| value.is_finite()))
    {
        state.stretch = 1.0;
        state.anchor = ANCHOR;
        state.place_vertical(REST_LENGTH);
    }
}

fn update_retracting(state: &mut Lanyard, dt: f32) {
    if dt <= 0.0 {
        return;
    }
    let anchor = state.anchor;
    let centre = state.handle_center();
    let relative = [centre[0] - anchor[0], centre[1] - anchor[1]];
    let radius = relative[0].hypot(relative[1]);
    let limit = max_grabbed_distance();
    let progress = (1.0 - radius / limit).clamp(0.0, 1.0);
    let speed = RETRACT_MIN_SPEED + RETRACT_ACCEL_SPEED * progress * progress;
    if radius <= HANDLE_LENGTH * 0.5 + 2.0 || radius <= 0.0001 {
        state.reset_hidden();
        return;
    }
    let new_radius = (radius - speed * dt).max(0.0);
    let ratio = new_radius / radius;
    for index in 1..ROPE_POINTS {
        state.points[index].pos = [
            anchor[0] + (state.points[index].pos[0] - anchor[0]) * ratio,
            anchor[1] + (state.points[index].pos[1] - anchor[1]) * ratio,
        ];
        state.points[index].vel = [0.0; 2];
    }
    if new_radius <= HANDLE_LENGTH * 0.5 + 2.0 {
        state.reset_hidden();
    }
}

fn publish_hit_geometry(state: &Lanyard) {
    if state.mode == Mode::Hidden {
        HIT_VALID.store(false, Relaxed);
        return;
    }
    let centre = state.handle_center();
    let direction = state.handle_direction();
    if centre
        .iter()
        .chain(direction.iter())
        .all(|value| value.is_finite())
    {
        HIT_X.store(centre[0].to_bits(), Relaxed);
        HIT_Y.store(centre[1].to_bits(), Relaxed);
        HIT_DX.store(direction[0].to_bits(), Relaxed);
        HIT_DY.store(direction[1].to_bits(), Relaxed);
        HIT_VALID.store(true, Relaxed);
    } else {
        HIT_VALID.store(false, Relaxed);
    }
}

/// Updates the lanyard every game tick. Returns `true` on the frame the handle is pulled down far
/// enough (or clicked with `easy_lanyard`) to fire while the firing conditions are met; the
/// caller then starts the barrage.
pub(super) unsafe fn update(visible: bool) -> bool {
    let now = Instant::now();
    let Ok(mut state) = LANYARD.try_lock() else {
        return false;
    };
    let dt = advance_tick(&mut state, now);
    if apply_visibility(&mut state, visible) {
        return false;
    }
    let effective_accel = update_anchor(&mut state, dt);
    let pointer = visual::cursor_tip();
    let input = handle_pointer(pointer, &mut state, visible);
    let easy_click = input.clicked && EASY_LANYARD.load(Relaxed) && state.armed;
    if easy_click {
        state.mode = Mode::Retracting;
        state.armed = false;
        state.pull_history_len = 0;
    }
    let fired = if easy_click {
        true
    } else {
        match state.mode {
            Mode::Dropping => {
                update_dropping(&mut state, dt);
                false
            }
            Mode::Grabbed => update_grabbed(
                &mut state,
                visible,
                dt,
                effective_accel,
                input.pointer,
                input.held,
            ),
            Mode::Free => {
                update_free(&mut state, dt, effective_accel);
                false
            }
            Mode::Retracting => {
                update_retracting(&mut state, dt);
                false
            }
            Mode::Hidden => false,
        }
    };
    publish_hit_geometry(&state);
    fired
}

const fn max_grabbed_distance() -> f32 {
    REST_LENGTH + PULL_MAX_PX
}

/// Hides the lanyard immediately, e.g. when leaving the campaign map.
pub(super) fn reset() {
    if let Ok(mut state) = LANYARD.try_lock() {
        state.reset_hidden();
        state.last_tick = None;
    }
    HIT_VALID.store(false, Relaxed);
    PRESS_PENDING.store(false, Relaxed);
}

pub(super) fn set_armed(armed: bool) {
    if let Ok(mut state) = LANYARD.try_lock() {
        if state.armed != armed {
            state.armed = armed;
            log::info!("CCU: lanyard armed={armed}");
        }
    }
}

/// When enabled, a single click on the handle fires instead of requiring a downward pull.
pub(super) fn set_easy(enabled: bool) {
    EASY_LANYARD.store(enabled, Relaxed);
}

// --- drawing --------------------------------------------------------------------------------

/// Draws the jointed rope and the handle block at the post-`ps_main` screen seam.
pub(super) unsafe fn draw() {
    let (points, grabbed) = {
        let Ok(state) = LANYARD.try_lock() else {
            return;
        };
        if state.mode == Mode::Hidden {
            return;
        }
        (state.points, state.mode == Mode::Grabbed)
    };
    if !points
        .iter()
        .all(|point| point.pos.iter().all(|value| value.is_finite()))
    {
        return;
    }
    let rope_color = if grabbed {
        ROPE_GRABBED_COLOR
    } else {
        ROPE_SEGMENT_COLORS[0]
    };
    for index in 0..ROPE_SEGMENTS {
        let a = points[index].pos;
        let b = points[index + 1].pos;
        let delta = [b[0] - a[0], b[1] - a[1]];
        let length = delta[0].hypot(delta[1]);
        if !length.is_finite() || length <= 2.0 * ROPE_SEGMENT_GAP_PX {
            continue;
        }
        let shrink = ROPE_SEGMENT_GAP_PX / length;
        let from = [a[0] + delta[0] * shrink, a[1] + delta[1] * shrink];
        let to = [b[0] - delta[0] * shrink, b[1] - delta[1] * shrink];
        let color = if grabbed {
            rope_color
        } else {
            ROPE_SEGMENT_COLORS[index % ROPE_SEGMENT_COLORS.len()]
        };
        visual::screen_line(from, to, ROPE_SEGMENT_WIDTH, color);
    }
    let centre = points[ROPE_SEGMENTS].pos;
    let previous = points[ROPE_SEGMENTS - 1].pos;
    let delta = [centre[0] - previous[0], centre[1] - previous[1]];
    let length = delta[0].hypot(delta[1]);
    let direction = if length.is_finite() && length > 0.0001 {
        [delta[0] / length, delta[1] / length]
    } else {
        [0.0, 1.0]
    };
    let perpendicular = [-direction[1], direction[0]];
    // Small anchor eyelet just under the panel edge.
    let anchor = points[0].pos;
    let eye_left = [
        anchor[0] - perpendicular[0] * 9.0,
        anchor[1] - perpendicular[1] * 9.0,
    ];
    let eye_right = [
        anchor[0] + perpendicular[0] * 9.0,
        anchor[1] + perpendicular[1] * 9.0,
    ];
    visual::screen_line(eye_left, eye_right, 5.0, HANDLE_OUTLINE);
    let half = HANDLE_LENGTH * 0.5;
    let top = [
        centre[0] - direction[0] * half,
        centre[1] - direction[1] * half,
    ];
    let bottom = [
        centre[0] + direction[0] * half,
        centre[1] + direction[1] * half,
    ];
    let border = HANDLE_BORDER * 0.5;
    let outer_top = [
        top[0] - direction[0] * border,
        top[1] - direction[1] * border,
    ];
    let outer_bottom = [
        bottom[0] + direction[0] * border,
        bottom[1] + direction[1] * border,
    ];
    visual::screen_line(
        outer_top,
        outer_bottom,
        HANDLE_WIDTH + HANDLE_BORDER,
        HANDLE_OUTLINE,
    );
    let fill = if grabbed {
        HANDLE_GRABBED
    } else {
        HANDLE_READY
    };
    visual::screen_line(top, bottom, HANDLE_WIDTH, fill);
    // A couple of grip notches, still primitive strokes until a real texture replaces them.
    let notch_top = [
        centre[0] - direction[0] * 13.0,
        centre[1] - direction[1] * 13.0,
    ];
    let notch_bottom = [
        centre[0] + direction[0] * 13.0,
        centre[1] + direction[1] * 13.0,
    ];
    visual::screen_line(notch_top, notch_bottom, 4.0, HANDLE_NOTCH);
}
