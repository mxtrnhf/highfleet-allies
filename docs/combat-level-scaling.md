# Combat level scaling (CCU prototype)

This prototype sizes the `Combat.seria` arena from the largest combatant hull. It is
enabled by `ccu.json`:

```json
"tactical_battle_adjustments": true,
"combat_level_scaling": {
  "enable": true,
  "reference_radius": 50.0,
  "min_scale": 0.6,
  "max_scale": 3.0
}
```

Effective arena scaling requires **both** `tactical_battle_adjustments` (global
tactical-battle switch, default `true`, JSON-only) and `combat_level_scaling.enable`.
When `tactical_battle_adjustments` is `false`, arena bounds, landscape size and the
cursor target-selection radius are never modified (the detours stay installed and
keep native values/calls), regardless of `combat_level_scaling.enable`.

## What is scaled

`Data/Levels/Combat.seria` is a shell:

```text
LVL_HIGH.x=1500
LVL_HIGH.y=2000
LVL_LOW.x=-1500
LVL_LOW.y=-2000
```

The native loader binds those four floats to the arena globals at
`0x1403c2bc0..0x1403c2bcc` (`lvlHighXHighY`, `g_levelHighY`, `lvlLowXLowY`,
`g_levelLowY`) and copies them into two mirrored auxiliary sets
(`0x143a1c368..0x143a1c374`, `0x143a1c388..0x143a1c394`). The arena is therefore
**3000 × 4000 world units** on the default Combat.seria. Y points down: `-2000`
is the top (combat ceiling), `+2000` is below the ground; the generated combat
ground sits near `y = +200`. The game never displays a length in metres; CCU
treats **1 world unit ≈ 1 metre** (the scale that makes world gravity 9.82 u/s²
physical).

The prototype rewrites the globals in memory before combat background generation;
no game file is edited. Other consumers of the same globals (AI, deployment,
plane parking, retreat, camera, landscape setup) see the scaled box.

## Scale rule and background fixes

- Metric: `Creature::m_bounding_radius` (`+0x1850`), falling back to half the
  hull bounding box diagonal (`+0x1848/+0x184c`) when the radius is unavailable.
- Ships: the Combat pre-combat side vectors (`0x143a158e0` player,
  `0x143a159c0` enemy), with the reserve and enemy lists as fallbacks. The
  largest single hull sets the scale.
- Formula: `x_scale = clamp(largest_radius / reference_radius, min_scale, max_scale)`.
  `y_scale = max(x_scale, 1.0)`: Y is never shrunk, because `UpdateZoom` clamps
  the camera target to the auxiliary Y range and a smaller range on small ships
  leaves the ground-follow eye level too low (black band below the terrain).
- `g_levelLandscapeSize` (`0x1403c2b6c`, 10000 in Combat) is **never shrunk**.
  Parallax Ground layer tile spacing and size are fixed in screen space, while
  total layer coverage scales with this width; shrinking it on small ships
  exposes far-layer ends as gaps and seams inside the viewport. Small/stock
  ships keep native landscape geometry; `x_scale > 1` grows the landscape with
  a 15% far-layer margin. All three bound copies are still written before
  generation so camera/gameplay/aux consumers agree.
- Cursor ship-target selection (`UpdateShipsAndMapFrame` `0x1402a9940`): the selector's
  capture cone is `300 / (distance + 20)`, with the 300 loaded from the shared
  float pool at `0x140352830`. The loader instruction at `0x1402a9ec5` is detoured to
  read a dedicated scalar set to `300 * max(x_scale, 1.0)`, so cursor target switching
  behaves like vanilla in a grown arena without mutating the shared constant.
- Defaults: `reference_radius = 50.0` (typical vanilla cruiser radius),
  `min_scale = 0.6`, `max_scale = 3.0`. The upper clamp keeps the default
  3000-wide arena at or below 9000 units (landscape 30000).

## Lifecycle and safety

- The hook is an 8-byte detour at `0x1402c3955` (`movzx ecx, dl` plus the
  `call 0x1402eeb90` to `generateCityLandscape`) inside `SCR_COMBAT`. It runs
  after the scene sets its landscape parameters and clears old render lists, and
  before landscape generation and the pre-combat screen.
- The bridge preserves volatile GPRs and XMM regs so the original call arguments
  (`RCX=1`, `RDX=1`, `XMM2`) reach `generateCityLandscape` unchanged.
- Every pointer/vector walk is bounded (`RESERVE_LIMIT`, `SHIP_LIST_LIMIT`,
  `SIDE_LIST_LIMIT`) and page-checked before native getters are called. Only
  scalar floats are written; no game-owned allocation is copied or dropped.
