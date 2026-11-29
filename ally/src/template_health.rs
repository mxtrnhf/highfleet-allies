//! Spawn template health logging.

use crate::{
    memory::{rd, readable_span},
    native::{plausible, read, SHIP_LIST_LIMIT},
    native_layout::{Body, Creature, Node, NODE_CODE, NODE_OWNER},
};
use std::mem::{offset_of, size_of};

/// Resolve the assembled ship from the first non-null child of the spawn template.
///
/// # Safety
/// Call on the game thread while the template passed to `Creature_SpawnFromTemplate`
/// and the nodes that it owns are still alive.
pub(crate) unsafe fn template_ship(template: usize) -> Option<usize> {
    let head = template_children(template)?;
    let mut node = rd::<usize>(head)?;
    for _ in 0..SHIP_LIST_LIMIT * 64 {
        if node == head {
            break;
        }
        let child = rd::<usize>(node.checked_add(0x10)?)?;
        if child != 0 {
            // The native spawner (0x1402672c0) takes the owner of the first
            // non-null child; the template's direct children are only the roots.
            let owner = rd::<usize>(child.checked_add(NODE_OWNER)?)?;
            return (readable_span(owner, size_of::<Creature>())
                && read::<u8>(owner + NODE_CODE) & 0x2f == 0x2f)
                .then_some(owner);
        }
        node = rd::<usize>(node)?;
    }
    None
}

unsafe fn template_children(template: usize) -> Option<usize> {
    rd::<usize>(template.checked_add(offset_of!(Node, children))?).filter(|&head| plausible(head))
}

/// Fall back to the direct template children when the ship has no readable assembled part list.
///
/// # Safety
/// Same game-thread and template lifetime requirements as [`template_ship`].
pub(crate) unsafe fn template_health_summary(template: usize) -> Option<(usize, usize, f32, f32)> {
    let head = template_children(template)?;
    let mut node = rd::<usize>(head)?;
    let mut current = 0.0f32;
    let mut maximum = 0.0f32;
    let mut parts = 0;
    let mut damaged = 0;
    for _ in 0..SHIP_LIST_LIMIT * 64 {
        if node == head {
            break;
        }
        if !plausible(node) || !readable_span(node, 0x18) {
            return None;
        }
        let part: usize = read(node + 0x10);
        if part != 0 && readable_span(part, offset_of!(Body, health_max) + size_of::<f32>()) {
            let health: f32 = read(part + offset_of!(Body, health));
            let max: f32 = read(part + offset_of!(Body, health_max));
            if health.is_finite() && max.is_finite() && max > 0.0 {
                parts += 1;
                damaged += usize::from(health < max);
                current += health.max(0.0);
                maximum += max;
            }
        }
        node = read(node);
    }
    (node == head && maximum > 0.0).then_some((parts, damaged, current, maximum))
}
