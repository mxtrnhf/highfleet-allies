//! Combat.seria arena scaling from the largest combatant hull.
//!
//! `Combat.seria` sets `LVL_HIGH.x/y = 1500/2000` and `LVL_LOW.x/y = -1500/-2000`; the loader
//! binds those four floats to `0x1403c2bc0..0x1403c2bcc` and copies them into two mirrored
//! auxiliary sets (`0x143a1c368..0x143a1c374` and `0x143a1c388..0x143a1c394`) used by the camera,
//! AI, aircraft bounds and the landscape generator. The four bounds are bound directly to the
//! live level state, so scaling them in memory reuses the stock scene with no file edits.
//!
//! Background rendering depends on two extra globals that the raw `LVL_HIGH/LOW` scaling missed:
//!
//! * `generateCityLandscape` (`0x1402eeb90`) generates its parallax layer points across
//!   `g_levelLandscapeSize` (`0x1403c2b6c`, 10000 in Combat), then filters the points and spawns
//!   the ground/cloud decorations only inside the auxiliary X range `0x143a1c370..0x143a1c368`
//!   (`hf_notes/docs/ghidra/2026-12-13/seria`, exit block around `0x1402f3990`). If we enlarge the
//!   arena without enlarging both the landscape size and that auxiliary range *before* generation,
//!   the background sprites stop at the old edge (bug A).
//! * `UpdateZoom` (`0x14026af80`) clamps the camera target to the auxiliary Y range
//!   `0x143a1c394..0x143a1c38c`. Shrinking Y bounds proportionally on small ships removes the
//!   vertical camera reach needed when zoomed out, producing the black band below the terrain
//!   (bug B). We therefore never scale Y below the level's original height; only larger ships
//!   grow the vertical arena.
//!
//! The correction runs from a detour on the `SCR_COMBAT` call site that invokes
//! `generateCityLandscape` (`0x1402c3958`; the hook covers `0x1402c3955` `movzx ecx, dl` and the
//! call), before landscape generation and before the pre-combat screen. Ship hulls come from the
//! pre-combat side vectors populated by the Combat level loader, with the reserve/enemy lists as
//! a fallback.
//!
//! Supporting RE: `hf_notes/docs/findings/strategy/battle-terrain.md` (`LVL_HIGH/LOW` bindings,
//! 10000-unit combat landscape and layer generation), `hf_notes/docs/findings/ships/battle-ally.md`
//! (arena globals, battle manager and reserve list), `hf_notes/docs/findings/aircraft/standalone-
//! plane-body-creation.md` (auxiliary bound set), and `hf_notes/docs/structures.md` (`Creature
//! +0x1848 m_bounds_size`, `+0x1850 m_bounding_radius`).

use std::{
    mem::{offset_of, size_of},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
};

use highfleet::general::{SentinelList, SentinelListNode};

use crate::{
    memory::{rd, readable_span, vector_span},
    native::{plausible, read},
    native_layout::{Creature, Link, Node},
    patchy::{PatchSession, ReturnType, Trampoline},
};

const LEVEL_BOUNDS: usize = 0x1_403c_2bc0;
const AUX_BOUNDS_A: usize = 0x1_43a1_c368;
const AUX_BOUNDS_B: usize = 0x1_43a1_c388;
const LANDSCAPE_SIZE: usize = 0x1_403c_2b6c;

/// `SCR_COMBAT` call to `generateCityLandscape`: `0x1402c3955` (`movzx ecx, dl`, 3 bytes) and
/// `0x1402c3958` (`call 0x1402eeb90`, 5 bytes). Replaced as one 8-byte detour.
const SCR_COMBAT_LANDSCAPE_SEAM: usize = 0x1_402c_3955;
const SCR_COMBAT_LANDSCAPE_SIZE: usize = 8;
const SCR_COMBAT_LANDSCAPE_RESUME: usize = 0x1_402c_395d;
const GENERATE_CITY_LANDSCAPE: usize = 0x1_402e_eb90;

/// `UpdateShipsAndMapFrame` target selector loads its 300-unit cursor capture radius here
/// (`movss xmm0, [0x140352830]`, 8 bytes). That constant is shared by many unrelated funcs, so
/// only this instruction is detoured to load our scaled radius instead of patching the pool.
const TARGET_SELECTION_RADIUS_LOAD: usize = 0x1_402a_9ec5;
const TARGET_SELECTION_RADIUS_BYTES: [u8; 8] = [0xf3, 0x0f, 0x10, 0x05, 0x63, 0x89, 0x0a, 0x00];
const TARGET_SELECTION_RADIUS_RESUME: usize = 0x1_402a_9ecd;
const TARGET_SELECTION_RADIUS: f32 = 300.0;
static TARGET_SELECTION_RADIUS_BITS: AtomicU32 = AtomicU32::new(0x4396_0000);

const SIDE_A: usize = 0x1_43a1_58e0;
const SIDE_B: usize = 0x1_43a1_59c0;
const ENEMY_LIST: usize = SIDE_B;
const RESERVE: usize = 0x1_47fc_73b0;
const RESERVE_SIZE: usize = 8;
const RESERVE_NEXT: usize = 0;
const RESERVE_VALUE: usize = 0x18;
const RESERVE_LIMIT: usize = 32;
const NODE_READ_SPAN: usize = 0x20;

const GET_PROPERTY_LINKED_OBJECT: usize = 0x1_4021_b070;
const ESCADRA_CLASS: u16 = 0x147;
const LIVE_PROPERTY_SPAN: usize = offset_of!(Node, children) + size_of::<SentinelList<usize>>();
const ESCADRA_CHILDREN_SPAN: usize = offset_of!(Node, children) + size_of::<SentinelList<usize>>();
const SHIP_LIST_LIMIT: usize = 64;
const SIDE_LIST_LIMIT: usize = 64;

const NODE_CODE: usize = crate::native_layout::NODE_CODE;
const OFF_CREATURE_RADIUS: usize = offset_of!(Creature, bounding_radius);
const OFF_BOUNDS_WIDTH: usize = 0x1848;
const OFF_BOUNDS_HEIGHT: usize = 0x184c;
const CREATURE_READ_SPAN: usize = OFF_CREATURE_RADIUS + size_of::<f32>();
const _: () = assert!(CREATURE_READ_SPAN <= size_of::<Creature>());
const _: () = assert!(OFF_BOUNDS_HEIGHT + size_of::<f32>() <= CREATURE_READ_SPAN);
const CREATURE_CLASS: u8 = 0x2f;
const MAX_HULL_RADIUS: f32 = 2_000.0;
const ARENA_MIN_WIDTH: f32 = 600.0;
const ARENA_COORD_LIMIT: f32 = 200_000.0;
const LANDSCAPE_SIZE_LIMIT: f32 = 140_000.0;
const BIG_ARENA_LAYER_MARGIN: f32 = 1.15;

type ShipProperties = SentinelList<usize>;
type ShipProperty = SentinelListNode<usize>;

#[derive(Clone, Copy, Debug)]
struct Settings {
    enabled: bool,
    reference_radius: f32,
    min_scale: f32,
    max_scale: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            reference_radius: 50.0,
            min_scale: 0.6,
            max_scale: 3.0,
        }
    }
}

impl Settings {
    fn sanitized(self) -> Self {
        let reference_radius = if self.reference_radius.is_finite()
            && self.reference_radius > 1.0
            && self.reference_radius <= MAX_HULL_RADIUS
        {
            self.reference_radius
        } else {
            Self::default().reference_radius
        };
        let fallback = Self::default();
        let mut min_scale = if self.min_scale.is_finite() && self.min_scale > 0.0 {
            self.min_scale
        } else {
            fallback.min_scale
        };
        let mut max_scale = if self.max_scale.is_finite() && self.max_scale > 0.0 {
            self.max_scale
        } else {
            fallback.max_scale
        };
        if min_scale > max_scale {
            std::mem::swap(&mut min_scale, &mut max_scale);
        }
        Self {
            enabled: self.enabled,
            reference_radius,
            min_scale: min_scale.min(max_scale),
            max_scale,
        }
    }
}

static SETTINGS: Mutex<Settings> = Mutex::new(Settings {
    enabled: false,
    reference_radius: 50.0,
    min_scale: 0.6,
    max_scale: 3.0,
});

/// Install the level-scaling settings. Disabled unless effective `enabled`
/// (`tactical_battle_adjustments && combat_level_scaling.enable`) is true.
pub(crate) fn configure(enabled: bool, reference_radius: f32, min_scale: f32, max_scale: f32) {
    if let Ok(mut settings) = SETTINGS.lock() {
        *settings = Settings {
            enabled,
            reference_radius,
            min_scale,
            max_scale,
        }
        .sanitized();
    }
}

/// Hook the `SCR_COMBAT` landscape-generation call before it runs.
///
/// # Safety
/// Install only during serialized initialization of the verified Steam 1.163 image.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut trampoline = Trampoline::new();
    // The bridge saves/restores volatile GPRs and XMM0..XMM5, so RDX and XMM2 arrive at the
    // landscape call unchanged; only RCX (set by the skipped `movzx ecx, dl`) needs replaying.
    trampoline.preserved_call(
        before_combat_landscape as *const (),
        &[],
        &[],
        ReturnType::None,
    );
    trampoline.bytes(&[0x0f, 0xb6, 0xca]); // movzx ecx, dl
    trampoline.absolute_call(GENERATE_CITY_LANDSCAPE as *const ());
    trampoline.absolute_jump(SCR_COMBAT_LANDSCAPE_RESUME);
    session
        .detour_trampoline(
            SCR_COMBAT_LANDSCAPE_SEAM,
            SCR_COMBAT_LANDSCAPE_SIZE,
            trampoline,
        )
        .map_err(|error| error.to_string())?;

    // Scale the target selector's fixed 300-unit cursor capture radius with the arena so moving
    // the cursor keeps switching the targeted ship like vanilla after the arena grows.
    if !readable_span(
        TARGET_SELECTION_RADIUS_LOAD,
        TARGET_SELECTION_RADIUS_BYTES.len(),
    ) {
        return Err("CCU: target-selection radius instruction is unreadable".into());
    }
    let found = unsafe {
        std::slice::from_raw_parts(
            TARGET_SELECTION_RADIUS_LOAD as *const u8,
            TARGET_SELECTION_RADIUS_BYTES.len(),
        )
    };
    if found != TARGET_SELECTION_RADIUS_BYTES {
        return Err(format!(
            "CCU: target-selection radius instruction bytes changed: {found:02x?}"
        ));
    }
    let radius_address = (&TARGET_SELECTION_RADIUS_BITS as *const AtomicU32 as usize).to_le_bytes();
    let mut radius_trampoline = Trampoline::new();
    radius_trampoline.bytes(&[0x50]); // push rax
    radius_trampoline.bytes(&[0x48, 0xb8]); // mov rax, imm64
    radius_trampoline.bytes(&radius_address);
    radius_trampoline.bytes(&[0xf3, 0x0f, 0x10, 0x00]); // movss xmm0, [rax]
    radius_trampoline.bytes(&[0x58]); // pop rax
    radius_trampoline.absolute_jump(TARGET_SELECTION_RADIUS_RESUME);
    session
        .detour_trampoline(
            TARGET_SELECTION_RADIUS_LOAD,
            TARGET_SELECTION_RADIUS_BYTES.len(),
            radius_trampoline,
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

unsafe extern "C" fn before_combat_landscape() {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let settings = match SETTINGS.try_lock() {
            Ok(settings) => *settings,
            Err(_) => return,
        };
        if !settings.enabled {
            return;
        }
        apply_combat_landscape_scale(settings);
    }));
}

/// Scales the Combat bounds, auxiliary bounds and landscape width before generation.
///
/// # Safety
/// Runs on the game thread from the SCR_COMBAT landscape call site. Reads live fleet objects
/// through bounded, page-checked walks and writes only the level/arena scalar globals.
unsafe fn apply_combat_landscape_scale(settings: Settings) {
    TARGET_SELECTION_RADIUS_BITS.store(TARGET_SELECTION_RADIUS.to_bits(), Ordering::Relaxed);
    let Some(base) = read_bounds(LEVEL_BOUNDS) else {
        return;
    };
    let mut player_radius = largest_side_hull(SIDE_A);
    if player_radius.is_none() {
        player_radius = largest_reserve_hull();
    }
    let mut enemy_radius = largest_side_hull(SIDE_B);
    if enemy_radius.is_none() {
        enemy_radius = largest_enemy_hull();
    }
    let Some(hull_radius) = player_radius
        .into_iter()
        .chain(enemy_radius)
        .filter(|radius| radius.is_finite() && *radius > 0.0)
        .fold(None, |best: Option<f32>, radius| {
            Some(best.map_or(radius, |current| current.max(radius)))
        })
    else {
        return;
    };
    let x_scale =
        (hull_radius / settings.reference_radius).clamp(settings.min_scale, settings.max_scale);
    if !x_scale.is_finite() {
        return;
    }
    let target_radius = TARGET_SELECTION_RADIUS * x_scale.max(1.0);
    if target_radius.is_finite() && target_radius > 0.0 {
        TARGET_SELECTION_RADIUS_BITS.store(target_radius.to_bits(), Ordering::Relaxed);
    }
    // Never shrink the vertical bounds: UpdateZoom clamps the camera target to this range, and a
    // smaller range on small ships leaves the ground-follow eye level too low (black band below
    // the terrain at wide zoom).
    let y_scale = x_scale.max(1.0);
    let scaled = [
        base[0] * x_scale,
        base[1] * y_scale,
        base[2] * x_scale,
        base[3] * y_scale,
    ];
    if !scaled.iter().all(|value| value.is_finite()) {
        return;
    }
    write_bounds(LEVEL_BOUNDS, scaled);
    write_bounds(AUX_BOUNDS_A, scaled);
    write_bounds(AUX_BOUNDS_B, scaled);

    // Never shrink g_levelLandscapeSize below its native value: layer tile spacing/size is fixed
    // in screen space while total layer coverage scales with this width, so shrinking exposes the
    // far-layer ends as gaps/stitches inside the viewport. Keep native terrain for small ships;
    // grow it for big ones (with a small margin against far-layer ends at low zoom).
    let mut landscape_size = None;
    let mut base_landscape_size = None;
    if let Some(base_size) = rd::<f32>(LANDSCAPE_SIZE)
        .filter(|value| value.is_finite() && *value > 0.0 && *value <= LANDSCAPE_SIZE_LIMIT)
    {
        base_landscape_size = Some(base_size);
        let size_scale = if x_scale > 1.0 {
            x_scale * BIG_ARENA_LAYER_MARGIN
        } else {
            1.0
        };
        let scaled_size = (base_size * size_scale).min(LANDSCAPE_SIZE_LIMIT);
        if scaled_size.is_finite() && scaled_size > 0.0 {
            (LANDSCAPE_SIZE as *mut f32).write_unaligned(scaled_size);
            landscape_size = Some(scaled_size);
        }
    }

    log::info!(
        "CCU: Combat scaling: hull radius {hull_radius:.1}u (player {player_radius:?}, enemy {enemy_radius:?}), reference {:.1}u -> x{x_scale:.2}, y{y_scale:.2}; bounds {:?} -> {:?}; landscape {base_landscape_size:?} -> {landscape_size:?}; target radius {target_radius:.1}",
        settings.reference_radius,
        base,
        scaled,
    );
}

unsafe fn read_bounds(address: usize) -> Option<[f32; 4]> {
    let bounds = rd::<[f32; 4]>(address)?;
    if !bounds.iter().all(|value| value.is_finite())
        || bounds.iter().any(|value| value.abs() > ARENA_COORD_LIMIT)
        || bounds[0] <= bounds[2]
        || bounds[1] <= bounds[3]
        || bounds[0] - bounds[2] < ARENA_MIN_WIDTH
    {
        return None;
    }
    Some(bounds)
}

unsafe fn write_bounds(address: usize, bounds: [f32; 4]) {
    for (index, value) in bounds.into_iter().enumerate() {
        ((address + index * size_of::<f32>()) as *mut f32).write_unaligned(value);
    }
}

/// Bounding radius or fallback half-diagonal of one ship record, borrowed for this callback.
unsafe fn hull_radius(ship: usize) -> Option<f32> {
    if !plausible(ship)
        || !readable_span(ship, CREATURE_READ_SPAN)
        || read::<u8>(ship + NODE_CODE) & CREATURE_CLASS != CREATURE_CLASS
    {
        return None;
    }
    let radius = read::<f32>(ship + OFF_CREATURE_RADIUS);
    if radius.is_finite() && radius > 0.0 && radius <= MAX_HULL_RADIUS {
        return Some(radius);
    }
    let width = read::<f32>(ship + OFF_BOUNDS_WIDTH);
    let height = read::<f32>(ship + OFF_BOUNDS_HEIGHT);
    if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
        let radius = 0.5 * (width * width + height * height).sqrt();
        if radius.is_finite() && radius > 0.0 && radius <= MAX_HULL_RADIUS {
            return Some(radius);
        }
    }
    None
}

fn keep_largest(best: &mut Option<f32>, radius: f32) {
    if radius.is_finite() && radius > 0.0 {
        *best = Some(best.map_or(radius, |current| current.max(radius)));
    }
}

unsafe fn linked_owner(property: usize) -> usize {
    if !plausible(property) || !readable_span(property, LIVE_PROPERTY_SPAN) {
        return 0;
    }
    let linked: unsafe extern "C" fn(usize) -> usize =
        std::mem::transmute(GET_PROPERTY_LINKED_OBJECT);
    linked(property)
}

unsafe fn escadra_largest_hull(fleet: usize, best: &mut Option<f32>) {
    if !plausible(fleet)
        || !readable_span(fleet, ESCADRA_CHILDREN_SPAN)
        || read::<u16>(fleet + NODE_CODE) != ESCADRA_CLASS
    {
        return;
    }
    let children = fleet + offset_of!(Node, children);
    let count = read::<usize>(children + offset_of!(ShipProperties, length));
    if count == 0 || count > SHIP_LIST_LIMIT {
        return;
    }
    let head = read::<usize>(children + offset_of!(ShipProperties, head));
    if !plausible(head) || !readable_span(head, size_of::<ShipProperty>()) {
        return;
    }
    let mut entry = read::<usize>(head + offset_of!(ShipProperty, next));
    for _ in 0..count {
        if entry == head || !plausible(entry) || !readable_span(entry, size_of::<ShipProperty>()) {
            break;
        }
        let property = read::<usize>(entry + offset_of!(ShipProperty, value));
        let ship = linked_owner(property);
        if let Some(radius) = hull_radius(ship) {
            keep_largest(best, radius);
        }
        entry = read::<usize>(entry + offset_of!(ShipProperty, next));
    }
}

/// Largest hull radius among the escadras in one pre-combat side link vector.
unsafe fn largest_side_hull(header: usize) -> Option<f32> {
    let (begin, entries) = vector_span(header, size_of::<Link>(), SIDE_LIST_LIMIT)?;
    let mut best = None;
    for index in 0..entries {
        let entry = begin + index * size_of::<Link>();
        let fleet = read::<usize>(entry + offset_of!(Link, target));
        escadra_largest_hull(fleet, &mut best);
    }
    best
}

/// Largest hull radius in the pre-combat player reserve list (`RESERVE`).
unsafe fn largest_reserve_hull() -> Option<f32> {
    let sentinel = rd::<usize>(RESERVE)?;
    let count = rd::<usize>(RESERVE + RESERVE_SIZE)?;
    if !plausible(sentinel)
        || count == 0
        || count > RESERVE_LIMIT
        || !readable_span(sentinel, RESERVE_VALUE)
    {
        return None;
    }
    let mut node = rd::<usize>(sentinel + RESERVE_NEXT)?;
    let mut best = None;
    for _ in 0..count {
        if node == 0 || node == sentinel || !plausible(node) || !readable_span(node, NODE_READ_SPAN)
        {
            break;
        }
        let property = read::<usize>(node + RESERVE_VALUE);
        let ship = linked_owner(property);
        if let Some(radius) = hull_radius(ship) {
            keep_largest(&mut best, radius);
        }
        node = read::<usize>(node + RESERVE_NEXT);
    }
    best
}

/// Largest hull radius among the escadras in the pre-combat enemy list (`ENEMY_LIST`).
unsafe fn largest_enemy_hull() -> Option<f32> {
    let (begin, entries) = vector_span(ENEMY_LIST, size_of::<Link>(), SIDE_LIST_LIMIT)?;
    let mut best = None;
    for index in 0..entries {
        let entry = begin + index * size_of::<Link>();
        let fleet = read::<usize>(entry + offset_of!(Link, target));
        escadra_largest_hull(fleet, &mut best);
    }
    best
}
