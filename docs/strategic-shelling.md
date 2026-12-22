# Strategic shelling

CCU requires the bundled **Ammo Extended**. BASE BLEED is defined as a normal custom
ammo in `Modloader/config/ammo_extended.json` (`ITEM_HGBB`, calibre 250), so the
record exists from startup and CCU never creates or moves ammo-table records.
Leave `"enable": true` in `Modloader/config/ccu.json` before starting the game.
A new campaign starts with 500 BASE BLEED shells owned by the profile; change the
top-level `"starting_shells"` value in `ccu.json` to adjust or disable
(`"starting_shells": 0`) that one-time grant. It is not exposed on the MOD
SETTINGS page.

In any city supplies room, hover the painted BASE BLEED crate (Ammo Extended places
the shelf panel there) and click it, choose the number of shells with the
slider, then click **BUY**. Each shell costs **10 gold**. The first visit to a
previously unstocked city stocks a uniformly random integer number of shells in
the inclusive `shells_in_shop` range (default `100..=300` shells; both endpoints
are possible), drawn once when the city is initially stocked. Change the
top-level `"shells_in_shop": [min, max]` value in `ccu.json` to set that range
(default `[100, 300]`; JSON-only, not on the MOD SETTINGS page). Valid values are
two integers with `0 <= min <= max <= 2147483647` (`i32::MAX`, the native item
count limit). A missing `shells_in_shop` uses `[100, 300]`; an invalid value (not
a two-element integer array, negative, non-integer, `min > max`, or above
`2147483647`) logs a warning and falls back to `[100, 300]`. The city keeps the
remainder across visits and saves, a per-city name-keyed profile trigger marker
prevents restocking after sell-out (cities already holding shells on an existing
save keep their stock and get the marker), and the owned shells live in the
profile item list. BASE BLEED carries calibre 250, so
it never appears in tactical ammunition selectors or gun reserves.

With ACES also installed, standalone Shipworks exposes **A.C.E. → SHELLING**.
That test panel uses the same range and hit model, lets you
pick the shell count with the campaign step buttons and the firing distance,
and stages the current roster in the spectator barrage. Its **DMG VIEW** shows
the captured module panels after the raid. See [Shipworks test encounters](shipworks-test-allies.md).

On the campaign map, select a player fleet with at least one working 180 mm
gun, click the native fleet-panel artillery button, then left-click a visible
city marker. Set the round count with the two native fleet-panel knobs, which
step the amount shown by the six-digit shell counter. Selecting a city drops a
lanyard handle on a rope from under the fleet/artillery panel. The rope is a
real jointed chain of point-mass segments solved with position-based distance
constraints, with the handle block as the heavy end mass; it is 40% shorter
than the first version and swings when the map camera pans, settling quickly
back to its calm hanging state. To fire, grab the handle with the left mouse button and pull it down past
the trigger distance with a real pull motion: at the travel threshold the pointer
must still carry downward speed of at least 600 px/s measured over a ~30 ms
window. Simply dangling the handle or slowly dragging it down
never trips the lanyard (a plain click does nothing). Set `"easy_lanyard": true` in
`ccu.json` (or toggle **EASY LANYARD** on the CCU MOD SETTINGS page) to fire with
a single click on the handle instead; the default is `false`, and the click only
fires when the normal firing conditions below are met. The handle is grabbable at
all times while a target is selected; when the target is out of range, the
fleet's map speed is at or above **100 km/h**, or no valid round plan exists,
pulling does nothing at all—no firing, notice or retract—and releasing returns the handle normally. The rope's joints are drawn as short alternating segments and the chain reels
back up under the panel when the selection is cancelled or the barrage starts. While the
previewed fleet is at or above the limit while the selected target is within
100 km, the target card's hit-estimate line turns into a blinking red
`TOO FAST` (English) or `СЛИШКОМ БЫСТРО` (Russian) in the card's `vcr_14` font, even before firing. When
the selected target is outside 100 km the card shows a steady yellow `OUT OF RANGE` / `ВНЕ РАДИУСА`
(`0xFFE9D329`) instead and the speed warning is not armed. Target and round selection still
work while moving. The lanyard press and release are swallowed at `Input_PushEvent`
(`0x140173910`) so they never start a map click or drag underneath. Pulling the
lanyard fires the barrage immediately; pulling the lanyard immediately injects a
heavy-impact shake modelled on native missile/nuke strikes: a random-direction
`FAST_SHAKE_X/Y` impulse of 550-800 units (native strategic missile launch uses
500-800) plus a `SLOW_SHAKE` directional source (`0x148075d00/d04`, from the
target city toward the view centre), native slow decay `source *= 0.95`,
`SLOW_SHAKE = (SLOW_SHAKE + source) * 0.99` clamped to 100, and a 0.45 s
decaying random rumble burst at 18% scale. Panels receive the native smoothed
`FAST_SHAKE` panel offset plus the directional slow shove (scaled by the
per-panel native factor). The `shake` config key / `LANYARD SHAKE` MOD SETTING
scales the lanyard fast-shake strength: `off` (0x), `low` (1x, default), `high` (3x),
or `on` (10x). Legacy values are still accepted from JSON: `noshake`/`no shake` map
to `off`, `standard` to `low`, `strong` to `high` (3x), and the legacy 10x label to `on`;
unknown values log a warning and fall back to `low` (1x). The slow directional shove
keeps its normal decay. Clicking the artillery button again leaves the
preview; during a barrage it interrupts shelling and leaves unlaunched rounds in stock.

The working mounts determine the firing time using their rates, magazine
sizes, and reload times. This is a strategic pacing estimate and skips
tactical crew/perk modifiers. Each mount also limits how many shells can be
loaded for one barrage: **125** per 1-180, **250** per 2-180/Sarmat and **750**
per Squall. Override those defaults with the optional `ccu.json` keys
`load_limit_1_180`, `load_limit_2_180` and `load_limit_squall` (not shown in
MOD SETTINGS). The limits sum across all working guns on a ship and across the
whole fleet, and the plan is still capped by owned stock. The range is a flat **100 km**; altitude no
longer extends it. ETA is the first round's flight time at a fixed
strategic speed of 1 km/s (five seconds minimum). It depends only on the
distance when the fire order is issued, not on the firing window or battery
size. Subsequent fleet movement changes tracer origins and the live accuracy
of rounds launched later, not the map plan's arrival schedule.

## Hit model

Shells land in a 2D dispersion pattern whose radius grows with firing distance
and the firing fleet's speed; one shell's chance of landing on a ship is the
probability that the pattern falls inside the target hull's footprint. This is
a **balance proposal**, not measured ballistics:

```latex
\sigma = \frac{k_{\text{air}}}{M} \sqrt{\sigma_{\text{base}}^2 + (k_D \cdot D)^2 + (k_V \cdot V)^2}
```

```latex
p = 1 - \exp\left(-\frac{W \cdot H}{2 \pi \sigma^2}\right)
```

`W` and `H` are the target hull's full bounding-box width and height in metres,
`D` the firing distance in kilometres clamped to `0.5..=100`, `V` the firing
fleet's map speed in km/h clamped to `0..=100`, and `M` the fire-control
divisor described below. `SIGMA_BASE_M = 35`, `SIGMA_PER_KM = 2.5` and
`SIGMA_PER_KMH = 2.2`. `k_air` is `2.5` when the target garrison is airborne (binary
landed vs airborne using the native deployment predicate) and `1.0` when landed; it
multiplies the dispersion so airborne evasion scales with flight time/distance. One
world unit is treated as one metre: the game never
shows a length in metres, and 1 unit ≈ 1 m is the scale that makes world gravity
(9.82 u/s²) and the ships' airspeeds physical. The exponential is the
equal-area disk approximation for a `W × H` rectangle, which matches the exact
2D Gaussian integral in the small-p regime and keeps area scaling (a hull twice
as long and twice as wide takes roughly four times the hits while the chance is
low). For the 120 m × 80 m reference hull with FCR off, 100 rounds give about
8.7 expected hits at 50 km stationary, 2.4 at 100 km stationary and 66.9 at
5 km stationary; at 50 km the count falls to 5.1 at 50 km/h and 2.3 at 100 km/h.
Every round records its own launch-time snapshot: live firing distance, fleet
map speed and FCR multiplier. Moving or accelerating during the barrage only
worsens the accuracy of rounds that leave the barrel afterwards. Each round also
records whether the target garrison was airborne; that state is refreshed while
the round is in flight and frozen at its impact clock. The debuff cuts the landed
reference rates above to about 1.4 expected hits per 100 rounds at 50 km, 0.4 at
100 km and 16.2 at 5 km. The preview, `EST.HIT` estimate and resolved raid all use
the same `k_air` factor.

The fleet's radar sets `M`. It is `1` normally and `1.25` when the firing fleet
has a working fire-control radar (`teleTracking` above zero), the radar is on,
the target is in the matching mode (ground mode for a landed target, air mode
with ground mode off for an airborne garrison), the target is inside the FCR
tracking range, and it is inside the selected sector when sector mode is active.
A pure radio radar gives detection but no tracking, so it does not earn the
factor. `M` divides `sigma`, so a tighter radar picture raises the hit chance by
up to `M² = 1.5625` in the low-hit regime; at 50 km stationary the reference hull
rises from 8.7 to 13.2 expected hits per 100 rounds. The multiplier is locked
per round at launch, so a mid-barrage scramble drops the ground-mode bonus from
later rounds and requires air mode to restore it. The preview marks the factor
with `| FCR` using the live target state; the tactical raid resolves the same
per-round multipliers, so the visible shell count matches the preview. This is a
balance value, not a measured radar improvement.

The contact LED on the right map panel (`Mapmode2.png` sheet 3857,3860) lights
through the game's native GUI alarm overlay whenever any campaign city is within
the 100 km shelling range of the selected fleet and passes that fleet's
ground-mode FCR scan, even when no city is selected for an artillery strike. It
uses the same additive orange `radar_dot` lamp effect as the strategic missile
selection switches. It stays dark for air-mode radar, pure radio sets, a city
outside the selected sector, or cities beyond 100 km.

The map preview is a **generic estimate**: it assumes the 120 × 80 m reference
footprint and says so in the label (`HITS ON 120X80M HULL`). The real count is
resolved once the raid has loaded its defenders, from each ship's own width and
height, so the raid log and the preview can differ; 2D area scaling widens that
gap for defenders whose dimensions differ from the reference footprint. Each round is resolved on its own: it lands on a ship with that
ship's chance, or it misses. When the ships together would cover more than the
whole dispersion pattern the chances are scaled down, so a barrage can never
land more shells than it fired. A raid spawns at most 240 real shells; the
surplus is dropped and logged.

### 37 mm C-RAM air defense

Air defense is a second-stage survival check evaluated only for rounds that already rolled a
ballistic hit; the 2D Gaussian dispersion, fleet-level normalization and `EST.HIT` preview are
unchanged. Working upward-capable 37 mm mounts on the target ship (and 40% of the other ships in
the roll slice) form the effective umbrella count `N_eff = N_i + 0.4 * sum(N_j, j != i)`. Against
an incoming battery of `B` barrels the interception chance is capped at 40%:

```latex
P_{\text{int}}(N_{\text{eff}}, B) = 0.40 \left(1 - e^{-N_{\text{eff}} / (3.0 + 0.5 B)}\right)
```

Each ballistic hit then takes an independent deterministic second-stage roll. Staged raids use
the staged defenders' 37 mm counts; the post-raid whole-garrison calculated damage roll uses the
whole garrison's counts so untargeted ships share the same umbrella math. Mounts are counted from
the live part list, requiring a working body and 37 mm caliber (`PartStats.caliber == 5`, or stock
OID `MDL_CANNON_30_6`). Staged defenders also require a clear vertical corridor above the mount
(rejecting belly turrets under the hull) and are loaded with 37 mm ammo only after passing that
filter; unstaged campaign garrison ships (which keep map heading and lack verified scene bounds)
are counted by working 37 mm mounts without world-space blocker rejection. Intercepted rounds are
purely visual in the tactical raid: a descending cosmetic tracer
ends at an airburst point `ship.y - half_height - 120..260 m` above the hull, 1-2 upward mounts fire
short rapid CIWS tracer bursts toward it, and a small mid-air flak airburst plays with audio and no
hull damage. Visual interceptions are capped at 48 proportionally; no live 37 mm projectiles are
spawned.

**Pulling the lanyard prepares a single firing plan.** After the servo and crew cues, the
campaign clock starts the firing window. The map display samples that plan: its
tracers travel from the fleet's position at launch and do not follow it after
launch, and the orange bursts mark the preview's expected hits for the reference
hull. Rounds are deducted when they launch. The last shells are still in flight
when the firing window ends. The map shows **LANDING** until they arrive.

At the end of an uninterrupted barrage with a hostile garrison, the tactical
scene opens on the defenders. The raid resolves how many shells land on each
ship from that ship's hull size and the firing distance, then spawns those
shells as **real 180 mm HE shells** (`shelling/shell.rs`). Each one is aimed at
a live module of its ship, offset by a fraction of that module's radius, so a
salvo walks across the hull instead of every shell going for the centre. The
shells enter on the same line as the cosmetic tracers, from just above the
framed viewport (`sky_entry_y`, captured on the battle render seam), and cross
the frame at the engine's projectile speed limit: Box2D clamps every body to
2.0 m per 0.02 s step (`b2Island_Solve`, `0x140323be0`), i.e. 2000 world units/s,
so asking for more just gets capped. Both the real shells and the cosmetic
tracers therefore derive their descent from that ceiling, and the frame is
zoomed so the sky above the ships is short enough for the crossing to stay
quick. Real shells are spaced apart: at least 0.05 s and up to 0.22 s between two
of them, tightening as the barrage resolves more shells, and each entry point is
scattered sideways by up to 120 world units so two shells never share a path.
From there the game's own rules do the work: a shell arms after about 20 world
units of flight, detonates on contact, and its blast runs the stock
`Body_AreaDamageFromBlast` pass. Modules burn, break off and sink in real time.
Nothing is written to part HP afterwards, and no module is protected.
No player ship is deployed, and no campaign missile is spawned or consumed.

The fixed shot gives most of the frame to the sky: 1,400 world units of headroom
above the framed landscape, with sampled ground at 95% of the viewport height.
The camera is framed on the defender hulls only; cosmetic miss/CEP points do not
inflate the vertical span, so the ships stay readable while most of the frame
above them is sky. There is no artificial foreground band.
Cosmetic ground misses keep the stock impact effect for flash, smoke and flying
debris. Per-impact opacity/brightness scaling is currently paused
(`SHELLING_FX_OPACITY_ENABLED = false`), so bursts keep stock FX colours; the
walker and its `FX+0x1dc..+0x1f8` RGBA scale remain available for re-enabling.
Ground bursts still roll 0.5x, 1x or 2x visual size at equal odds. Foreground
bursts promote their flash bodies to stage `0x30` so the generated ground sprite
cannot hide them. The flash body's light stays stock, keeping the scene
lighting vanilla; ordinary combat explosions are untouched.
Cosmetic dirt strikes are organised as short salvo clusters that walk across
the position in an elongated CEP pattern: each cluster lands three rounds at one range bracket,
and consecutive brackets alternate short and long. A 0.75 hull-width silhouette
gap keeps every miss visibly clear of the ship, the near band is 0.75 hull
widths deep and walking corrections reach about 2.6 hull widths. No burst is
placed under any hull, so only real shells overlap a hull. One in ten salvos is a
wide walking correction farther out. All tracers
use the original approach angle. Real shells aimed at edge targets spawn
off-level along that same slanted line; the PreTask out-of-bounds cleanup
(`SomethingPreTask`, call site `0x14028712f`) is detoured to skip only the
active raid's tracked plain-shell bodies, so their off-level entry survives to
impact while every other out-of-bounds body keeps the stock kill. The raid log
counts ground bursts near the ships. The barrage opens with a few wide ranging rounds before the real shells
begin. Before the first ranging cluster, one warning round uses the
same descent as every other cosmetic shell. It waits above the viewport while a
randomly chosen `incoming_whistle_1..4.ogg` cue builds and lands 0.5 s before
that cue ends. With a 5% chance, the alert triggers a full SFX
scene: a 2 s pre-strike lead-in starts `crowd_calm_01.wav` from a random
excerpt at volume 70 with the quiet wind cue (volume 30) already running; the
crowd keeps playing under the
warning whistle and scream until the first hit, then the warning whistle starts
after the 2 s lead-in, then 1.1 s before the leading round lands the enemy crew
starts `Media/Snd/voice_alert_04.ogg` (only this line) as a quiet lower-pitched
transmission. The leading round's impact cuts off the last 0.45 s of the line
abruptly by zeroing its volume multiplier (`RUN! WE ARE BEING SHELL—`), with
no squelch or close click, and stops the crowd at the same moment. While the line plays, artillery/explosion volume is
lightly ducked to 70% and restored at the cut-off. There are no random voice
alerts during the rest of the barrage, and the alert (and its 2 s lead-in) is
suppressed when the defenders are airborne.
That opening blast is visibly larger and uses a heavier three-layer bass impact.
The ordinary barrage then resumes. Every 10th scheduled shell also carries a
randomly chosen incoming-whistle variant. Ground bursts use four
faked depth bands: far rounds search up to about 2.4 hull widths for a higher
clear terrain point, so the burst is a real ground hit on the distant ridge
instead of a free-air explosion, then run smaller and dimmer with the thin
`explosion_small_far` palette at low pitch and no rumble. Mid rounds use
`explosion_med_far`; near rounds sit lower and use the full `explosion_big_far`
weight with the low echo. Foreground rounds sit 10% of the viewport below their
base point in the dark strip in front of the terrain, at 2.2x size with the
close clipped explosion and an always-on low echo. Tracer width, alpha and
length scale with the same bands. `Missile.seria` has only
the fullscreen `background_mid_01` backdrop; the visible ridges are generated
terrain, so the far band lands on that silhouette rather than behind a separate
background sprite. The raid samples up to 180 ground strikes (scaled down for light batteries). Misses are
cosmetic and never damage anything. Tactical density and pacing scale logarithmically from
the firing fleet's working 180 mm barrel count: salvo sizes, the cosmetic ground-miss budget,
tempo, live in-flight cap, airborne backdrop tracer cap/bursts and real-shell spacing all grow
from a single 1-180 to a 12+ barrel battery, while resolved real-shell hits stay independent of
barrel count. Salvo sizes use weighted groups capped at 12 barrels, so a lone 1-180 fires single
rounds and a 6-barrel Squall keeps the familiar dense rhythm. Cosmetic ground misses use a
steeper hyperbolic barrel-density curve, so a 1-180's 125-round barrage shows about 14 fake
ground rounds instead of the 6+ barrel density, whose cap remains up to 180. Native
defender setup deploys up to four ships.

The tactical mix is deliberately much louder, with frequent stock samples
whose transients are already clipped, mixed with metal impacts and cracks.
The barrage palette is bass-heavy: ground misses use `explosion_big_far`,
pitched down so the impacts carry weight at the spectator camera distance. Real
shells bring their own stock detonation effect and sound.

After the last shell has landed and the scene has settled, the raid hands the
scene back to the game immediately, with no mod BLACK overlay or fade cover.
The native kill-confirmation cue
is suppressed at all six queue sites (`Body_DieExplode` and the five
`ShipStatusCheck` "lost ship" branches) and stays suppressed for five seconds
after the native return, because status checks can run during the handoff.
Native missile-scene teardown returns survivors to the campaign with the damage
they actually took. The raid disables unloading on the linked garrison from the
start of the barrage, so the damaged ships are not replaced by a fresh design.
No damage is queued for normal enemy combat spawns. `shelling barrage plan`
records the resolved and planned shell counts and the hull sizes,
`shelling campaign damage retained` records the unload opt-out, and
`shelling raid native return completed` records the teardown, the spawned,
failed and dropped shells and the number of suppressed kill cues. The log
includes defender IDs, driver state, HP and part counts before and after the
barrage. `ALLY SPAWN` includes absolute
part counts and HP; a template can lose parts and still show 100% HP.

## Barrage behaviour

### Native map cockpit shake (studied 1.163)

- `FAST_SHAKE_X/Y` (`0x148075cf0/cf4`) and `SLOW_SHAKE_X/Y` (`0x148075cf8/cfc`) are the game's
  screen/cockpit shake accumulators; source `0x148075d00/d04` feeds slow shake. Each `UpdateZoom`
  (`0x14026af80`) step applies `FAST_SHAKE = FAST_SHAKE - FAST_SHAKE * 1.2` (i.e. `-0.2`), decays
  the slow source by `0.95`, updates `SLOW_SHAKE = (SLOW_SHAKE + source) * 0.99` and clamps its
  length to 100.
- `Gui_ApplyMapModePanelShake` (`0x1402641f0`) builds `target = ZOOM_LEVEL * TARGET_SCREEN +
  10 * FAST_SHAKE`, takes `delta = target - cached`, advances `cached += 0.1 * delta`, and moves
  the nine cockpit panels by `delta / sqrt(|delta|) * factor` (`0.5` for `MAPMODE_FLEET` and
  `MAPMODE_INSTRUMENTS`). This is the smoothing/sqrt panel shake seen on takeoff and hits.
- Native writers of `FAST_SHAKE`: `UpdateStrategicFleet` (`0x140111ff0`) injects a random-direction
  rumble up to `clamp((1000 - altitude) / 1000) * 30` every map update while a fleet is near the
  ground (takeoff/landing); `playGUISFX_` (`0x140252660`, craft takeoff) adds a random-angle
  `200` impulse; `Fleet_LaunchQueuedMissile` (`0x1400eced0`) adds random-angle `rand(0..100)` or
  `rand(500..800)` (50/50); `Body_Explode` (`0x140029b60`) adds a distance/radius-scaled random
  `FAST_SHAKE` plus a radial slow-shake source (`0x148075d00/d04`). `Nuke_Detonate` (kind 4)
  returns from `Body_Explode` before that block and has no direct `FAST_SHAKE` write.
- CCU simulates the same GUI-only panel shake immediately when the lanyard is pulled (the game's
  `FAST_SHAKE`/`SLOW_SHAKE` globals are left untouched so the map itself does not shake) and
  runs a private simulation of the native panel-shake math at the map render seam
  (`shelling::on_map_frame`): `target = ZOOM*TARGET_SCREEN + 10*FAST_SHAKE`, `cached += 0.1*delta`,
  offset = `delta/sqrt(|delta|) * factor`, applied directly to the nine panel positions before
  they are drawn. The lanyard anchor records the applied `MAPMODE_FLEET` offset.


- Shelling state is per-escadra: each escadra owns its own preview, target,
  round plan (queued selection), and active barrage, so several escadras can
  fire independently. The physical BASE BLEED count is shared, and a
  session-only reservation ledger records **queued selected shells first-come
  first-served**: selecting/dialling shells for an escadra reserves them
  immediately, before firing starts; starting firing carries the same
  reservation into the active barrage (its unlaunched rounds), and cancelling or
  aborting releases the unlaunched/queued remainder. For escadra `e`, the map
  counter shows `physical stock - reservations of other escadras` (its own
  reservation is excluded, so its own launches make the number trickle down,
  while another escadra queueing or reserving rounds makes it drop immediately;
  aborting early releases the remainder and raises the other counters by that
  amount). The plan is capped at the unreserved stock; spending on launch
  debits the physical profile stock and shrinks the same reservation, so
  another escadra's schedule never changes. The ledger is cleared on campaign
  load/clock jump, normal off-map exit, and abandoned-raid recovery. When
  several barrages reach their end condition or close-range handoff together,
  the single native raid scene is serialized; the remaining barrages stay
  queued on the map and continue after the raid returns. Other escadras'
  active barrages are paused across a CCU raid rather than discarded.
- **Watch artillery-time ticks:** while the selected escadra has an active
  barrage whose landing end is still in the future (or a queued preview with
  a selected target city and nonzero rounds, whose projected landing end is
  used), the strategic-map watch (`MAPMODE_CLOCK_HR`) lights the minute track
  ticks (the 60 minute indices, radii 68–79 px inside the 160×160 watch
  gauge, so it does not overscan) in warm amber-gold (`#E89518`), one tick
  per whole minute from the current minute to the shelling end. Only the
  ticks are drawn — no arc stroke. The display is discrete: the current clock
  minute and remaining time are rounded to whole minutes, and each tick is
  either fully on (alpha `1.0`) or not drawn at all, with no partial
  illumination. When the estimate exceeds 60 minutes, the overlapping second
  pass (minute 61 onward) recolors those ticks in a clearly brighter yellow
  (`#FFFF4D`), clamped to one extra turn. For a queued preview the ticks only
  appear when the fleet can actually shell the selected city (in range, not
  too fast, nonzero rounds, valid firing solution). The ticks run clockwise
  from the rounded **minute hand** (`TIME_OF_DAY` fractional hour), count in
  whole **minutes** (one full dial turn equals 60 minutes), update every
  rendered frame and clamp at one full turn. Like the native alert branch, the
  map-HUD shader `floatParam1` is muted to `0.0` around the overlay draw and
  restored to `1.0`. It is per escadra: it follows the selected fleet and
  disappears when that escadra has no active barrage/queued plan or its
  shells have finished landing. The watch render hook enters at the native
  `MAPMODE_CLOCK_HR` branch (`0x14014f476`) and calls the same
  `Gfx_DrawArcRing` primitive as the alert sector.
- Same-city shelling joins into one damage event when the barrages' landing
  windows overlap: a barrage that has finished landing waits while any
  overlapping same-city barrage is still firing/landing, and once the whole
  overlap group finishes, all of its shots resolve in one combined raid
  visualization (the earliest barrage supplies the raid seed and incoming
  side). If A's last shell lands before B's first shell reaches the city, the
  landing windows do not overlap, so A's visualization starts immediately and
  B follows as a separate event after its own landing. Close-range handoff
  remains an immediate per-barrage handoff.
- **Interrupted warning linger:** when a barrage is interrupted, the blinking
  red `ОБСТРЕЛ ПРЕРВАН` text is armed independently of the target card. If the
  interruption proceeds into the tactical visualization/raid, the warning is
  anchored at a fixed screen offset relative to the interrupted city (so it
  moves with the map/camera at the same position relative to the city),
  survives the level transition, and restarts its blink for **2.5 s** on the
  campaign map after returning at that same city-relative anchor. Normal
  off-map exit or a clock jump clears it.
  - Initial-split notes for follow-up work: reservations are session-only and
    not saved; active barrages for dead/merged escadras still finish their
    existing end handling while queued previews are pruned; changing a target
    city is still coordinate-snapshot based; multiple raids resolve
    sequentially; and there is still one native map counter element, so it
    always reflects the currently selected escadra.
- If the firing fleet flies within **2 km** of the target city while the barrage
  is active and the city has a hostile garrison, the map barrage aborts
  immediately and the shelling spectator view opens instead, before ordinary
  city combat can take over. The 2 km margin sits outside the native 1.0 km
  fleet-encounter trigger (`CheckMapMotionEncounter` in `UpdateStrategicFleet`)
  so the handoff wins the race against the native map tick. Rounds already
  launched resolve in that raid; unlaunched rounds stay in BASE BLEED stock.
  The raid reuses the barrage's firing distance and fire-control multiplier from
  the firing order. Leaving the spectator view through the title screen/save load
  skips the native return callback, so the strategic-map tick clears any raid state
  still marked active before a later close-range handoff.
- A non-owner player escadra whose move destination approaches a city under another
  escadra's active barrage is held at **20 km** with its map speed forced to 0; the first
  hold in an approach triggers Pyotr's `city_under_bombardment` notice through `hf_events`
  (`Мы не можем отправить флот в город под обстрелом.`). Right-clicking a destination away
  from the city — or on a tangential fly-by segment outside the hold zone whose closest approach
  never gets more than 0.5 km closer to the city than the fleet currently is — releases the hold so
  the fleet spins up and leaves; ordering into the 20 km zone (or selecting the shelled city) keeps
  or re-arms it. When every barrage on that city ends, the held fleet's natural
  map speed is restored so its existing move order resumes. An escadra that is itself
  shelling that city keeps its own 2 km close-range handoff.
- When a barrage has launched **1000** rounds, CCU arms the `shelling_retaliation`
  trigger in `hf_events` for the target city. On the next landing there, a
  weighted-random file-driven pack event plays first, before any native city event:
  no refueling (`Location+0x274` fuel stock zeroed, `НЕТ ЗАПРАВКИ`), no shipworks
  (`NO_REPAIR`, `БЕЗ РЕМОНТА`), or no supplies (`NO_SUPPLIES`, `НЕТ СНАБЖЕНИЯ`).
  After the denial scene, `continue_native_event` resumes the native city event
  that was selected for that landing, if one spawned.
- An active barrage aborts immediately if the firing fleet's map speed reaches
  100 km/h again, the fleet moves beyond 100 km from the target city, or a ship
  split off from the firing fleet carries a working 180 mm gun. Splitting off
  ships without 180 mm guns leaves the barrage running. **АРТ.УДАР** pressed
  while the barrage is under way and **ABORT** do the same. Opening a native
  tactical scene also interrupts every active barrage: a strategic missile
  attack (`Missile.seria` / `SCR_MISSILE`), an air raid (`Bombers.seria` /
  `SCR_BOMBERS`), or fleet combat (`Combat.seria` / `SCR_COMBAT`); CCU's own
  shelling raid (also `Missile.seria`) is excluded. Only barrages owned by player
  escadras staged in the scene's native side vectors are interrupted; unrelated
  escadras keep shelling across the scene. The `ОБСТРЕЛ ПРЕРВАН` warning is
  tracked per fleet and survives the native pre-combat/battle sequence, resuming
  at each interrupted fleet's city-relative anchor on the strategic map after
  returning.
  Every trigger arms the same `ОБСТРЕЛ ПРЕРВАН` warning and keeps already
  launched rounds landing. Interrupting stops future launches and leaves unlaunched
  rounds in stock, but the rounds already launched keep their map trajectories,
  impacts and normal end-of-barrage shelling sequence: the visual plan is
  truncated to the launched count and the spawned raid resolves with only those
  launched rounds.
- A barrage does not alter the firing fleet's speed, route, move orders or
  altitude. The user can maneuver throughout firing and while the last
  rounds are airborne. Firing is refused at a map speed of 100 km/h or more
  (`Mark::velocity` at `+0x158` is metres per second; km/h is x 3.6); the
  target and shell count remain selectable, and the blinking red warning stays
  in the target card's `EST.HIT` line while the fleet remains too fast and the
  target is within 100 km.
- Barrage time uses the campaign clock (`hourCount_`, `0x143a119c8`), so time
  compression advances the countdown. Leaving the map early or aborting discards
  the barrage; no delayed normal-combat hit remains.
- Pulling the lanyard starts the barrage on the pull itself: one rangefinding
  `shell_out_big_far_01..04` round plays first, then the turret servo and the
  localized crew acknowledgement together. After a 1.5-second pause one heavy
  `shell_out_big_far` report opens the barrage. After another 1.5-second pause,
  one random `shell_out_big_far_01..04` report plays per working barrel (one for
  the 1-180, two for the Sarmat, and six for the Squall) in quick succession.
  Bursts of two to five big-far cannon reports with stock clipped transients
  follow every 6.8–7.8 seconds while the firing fleet is selected. CCU uses its
  own stock sound cues independently of the Allies `ally_sounds` setting.
- The target tooltip card stays visible through an active barrage and through an interrupted barrage's landing tail. Card labels follow the live native `coreLanguage` global (`0x1403c0e1c`, read per frame: `1` = Russian, every other value falls back to English, so an options language switch applies immediately). Cyrillic strings are passed to the VCR fonts as single-byte CP1251 glyph codes (`0xC0..0xFF`), never UTF-8. While interrupted, the red flashing `BARRAGE INTERRUPTED` / `ОБСТРЕЛ ПРЕРВАН` warning (English / Russian) is centered above that card in `vcr_16` (static NUL-terminated ASCII / CP1251 slices) at the same anchor, blink cadence and linger timing. The hit-estimate line itself shows `TOO FAST` / `СЛИШКОМ БЫСТРО` (blinking red, in `vcr_14`) when too fast in range, or `OUT OF RANGE` / `ВНЕ РАДИУСА` (steady yellow `0xFFE9D329`) outside 100 km; both replace the estimate and follow the card's normal type sequence. Map visualization uses the native `Gfx_DrawWorldLine` primitive at the map
  renderer's stage-`0x3d` flush (`0x14030d620`), submitting into the pre-fisheye
  render target before the original flush. The `ShaderMapPostProcessing`
  `ps_fisheye` pass (`0x14030d68d`) then warps the range ring, targeting arrow,
  target card (including its warning text) and shell/impact visuals together with
  the native white marker and map markers/range circles, and `ps_main` (`0x14030d9b0`)
  adds the CRT pass. The marker-aligned native arrow is `Hud_DrawMissileRangeIndicator`
  (`0x14027c170`) in that same pre-fisheye target. CCU draws its arrow there too: its
  origin is the drawn white marker (`Player_GetAimPoint` / the lead `MapShipBody`
  projected with the current zoom divisor, plus the altitude-dependent
  `Gfx_WorldToScreenShaken` parallax offset in high zoom), and its tip is the target
  city projected with `1.3` in high zoom or `1.0` otherwise. While picking a city the
  tip is the live cursor converted from post-`ps_main` screen pixels back into the
  pre-fisheye source through the inverse of `ps_fisheye`, so it lands exactly on the
  cursor after the warp. The arrow uses a 1 px stroke. Right-clicking while still picking a
  city closes the selection and consumes the click (plus a paired event within
  200 ms) so the native `MAP_MAP` right-click cannot move the fleet. After a
  city is selected, the target stays programmed and the map is free again: a
  right-click moves the fleet normally without dropping the artillery
  selection. The range ring is centered like the native `displayLables` player
  range circles: on the logical fleet anchor (`fleet + 0x150`) projected with the
  current zoom divisor (`1.3` in high zoom, `1.0` otherwise), without the lead
  `MapShipBody` cache or the high-zoom `Gfx_WorldToScreenShaken` parallax offset.
  Its radius is projected by the same divisor. Text is the target terminal card beside the selected city.
  The target card is
  visible only at the two closest strategic-map zoom levels (`MAP_ZOOM_MODE` `1` and `2`). It
  has no border box: the text starts typing immediately on the first visible frame, one
  character cell every 55 ms in `vcr_14`, beginning with
  `EST.HIT:<decimal>` in English (exact prefix `EST.HIT:`) or `В ЦЕЛЬ:<decimal>` in Russian (exact
  prefix `В ЦЕЛЬ:`), with digits right after the measured prefix width (or the
  `TOO FAST`/`OUT OF RANGE` or `СЛИШКОМ БЫСТРО`/`ВНЕ РАДИУСА` warning). The `CIV.DMG:` (English)
  / `УЩЕРБ:` (Russian) line
  and its upset faces stay hidden until the selected target is inside the 100 km firing range
  and at least 1000 shells are selected; once both are true, `CIV.DMG:` types in and the
  faces begin decoding. Every full 1000 planned shells adds one `Midground2` `sign_angry` upset
  face (0-999: none; 1000-1999: one; 2000-2999: two; and so on). Faces sit on the `CIV.DMG:`
  line vertically centred with the text, wrap five per row, and each extra row adds 16 px of
  card height. Each new face first lumbers through random single-character decode glyphs (about
  160 ms per change, 750 ms total) staggered by 200 ms, then snaps in at full size. When the
  target drops below 1000 shells (e.g. 1000 -> 990) or otherwise stops showing the row, the
  existing `CIV.DMG:` text and faces run that decode animation in reverse from right to left:
  each cell is replaced by random decode glyphs (about 160 ms per change, 750 ms lifetime)
  staggered by 60 ms, then disappears; returning to 1000+ shells cancels the erase and types the
  row back in. The card's
  animation clock only advances while the two closest zoom levels are active, so selecting a
  city while zoomed out starts typing only once the player zooms in.
  The estimate is one-decimal expected hits for the planned rounds and live firing solution;
  its displayed value is held while the shell count is being adjusted and for 0.9 s after the
  last wheel/button adjustment, then updates only when the new estimate differs from the shown
  value by a fresh random 1.1–2.4-hit deadband and at least 1 s has passed since the previous
  accepted render. Accepted updates erase the old number in one
  frame and type the new digits in one character at a time at the card's 55 ms typewriter pace.
  Only the numeric field is rebuilt, so the static labels do not retype; when the `CIV.DMG:` row
  is active, the face count follows the planned shells every 1000 shells, with newly required
  faces running their decode animation.
  Each visible shell is one filled disc — a dot — drawn as two
  concentric `Gfx_DrawCircleClipped` rings (0.5 and 1.2 px radius, 1 px stroke) so
  the strokes close into a small disc; a single wide stroke over the primitive's
  six-segment ring draws radial spokes. Dots keep travelling
  when another fleet is selected and follow the battery's launch cadence. On the
  strategic map only, each barrage derives seeded per-round launch delays
  (bounded so round order is preserved), a truncated 2D Gaussian scatter
  (three sigma, scaled by magazine weight) and truncated Gaussian arc spread;
  the campaign firing/debit schedule and the tactical raid presentation are
  unchanged. At high cadence up to 24 airborne rounds are sampled by a fixed
  per-barrage stride, so a dot keeps its identity through impact instead of
  jumping as the sampling window moves. A landed round leaves a shockwave: one `Gfx_DrawCircleClipped`
  ring that expands from the landing point and fades, small and pale for a miss
  and larger and orange for an effective hit. Only the rounds that had a dot on
  the map leave a ring, so every shockwave belongs to a shell the player watched
  arrive. The visual fade does not hold up tactical resolution.
- Damage reaches the whole garrison. The raid spawns real 180 mm shells at the
  defenders it stages into `Missile.seria`, and the native setup limit leaves
  part of a large garrison out of the scene; the raid itself aims at only four
  of the spawned roster. After the native return, every campaign garrison ship
  the raid did not target takes the earlier revisions' calculated damage: the
  same per-ship hit model, capped at 240 shells like the real ones, and the same
  self-simulated shielded HE blast against the ship's own part layout, positioned
  through the body hierarchy transform (`Body::get_world_pos`, vtable `+0xe8`) the
  earlier revisions used — a part's raw shape centre is its own origin, so using it
  collapses the layout and one blast then damages the whole hull. The
  simulated part health is written to the campaign record with the garrison's
  unload opt-out set first, and a part that reached zero health is removed through
  the native non-explosive kill slot the earlier revisions used, so the ship comes
  back with missing chunks rather than a red hull. The pass logs one
  line per ship with its hull size, resolved shells, simulated hits, destroyed
  parts, hull HP lost and written part health.

## Native integration (Steam 1.163)

- `PLAYER_ESCADRA` at `0x143a13eb0` is the fleet used by native map orders.
  Read the `Escadra` ship-property list at `+0x100` and use
  `GetPropertyLinkedObject` (`0x14021b070`), as the game does in
  `Escadra_FindLandingShipNode` (`0x1400f5b40`). Look up the equipped guns
  through the ship's two gun groups and `GetStats` (`0x140281e00`).
  `FireGun` (`0x140032f4a`) reads the mount's rounds per minute at
  `Stats+0x150`; `Part_Tick` (`0x1400553b5`–`0x140055516`) uses the
  magazine and reload time to load rounds one at a time. The stock Squall
  definition is `MDL_CANNON_305_2`, so eligibility uses calibre, not the ID.
- `Location_CreateMapGuiNode` (`0x1400ea6e0`) puts the `Location` in
  `MAP_LOCATION`'s `Gui::gui_l1`. The preview takes only the clicked
  coordinates and never keeps that game's pointer between callbacks.
- Before staging a raid, shelling calls the stock fleet expansion routine
  (`0x1400f9460`, called by `UpdateStrategicFleet` at `0x14011471e`) for
  defenders with a negative ship load time (`Creature+0xc80`). Without it,
  compact three-part campaign records can deploy as ships and disappear on
  native return before any shell hits. The mod checks that compact designs
  exist, then re-reads the fleet and refuses to stage unresolved or still-compact
  defenders. `shelling defenders prepared` logs the part counts before loading.
- Shelling stages prepared defender fleet links in native side A and leaves
  side B empty, using the same Link construction and vector growth as
  native map engagements. `SetLevelSeriaToLoad_` loads `Missile.seria`. The
  shelling-only branches at `0x1402d4ce9` and `0x1402d4f93` skip the B[0] missile
  creation/count reset and restitution.
  `SCR_MISSILE_SpawnDefenders` (`0x1402d45c0`) only checks the first side-A
  fleet's altitude (`+0x168`) for its airborne branch. For campaign shelling
  raids whose staged garrison is airborne by the native deployment predicate
  (including an alarmed garrison still at altitude 0 with `m_unready` zero),
  CCU replaces the altitude-zero branch at `0x1402d4699` with a helper that sets
  `R13B` to the airborne value; the ACES Shipworks missile-defense override at
  `0x1402d46a1` remains downstream and still wins when active. Shipworks
  shelling test raids keep native placement.
  The setup (`0x1402d45c0`) and teardown (`0x1402d4f20`) otherwise remain native.
  Teardown moves surviving creatures back into the campaign and recomputes fleet
  state. The normal Combat spawners are untouched.
- **Airborne raid spawn and motion.** Campaign airborne shelling keeps the
  native `Missile.seria` staggered spawn slots and terrain clamp unchanged;
  Shipworks placement is untouched. The native airborne spawner only broadcasts
  gear retract, leaving the legs in the extended spawn pose, so `after_setup`
  calls native `ShipLink_SnapAllBodies` (`0x1401bccb0`) on each airborne
  defender to snap the landing gear folded before the first frame, as the
  normal combat spawner does. With no opposing ship, the defender driver
  stays in its state-0 hold path and calls `AiShip_SteerController`
  (`0x14006cb30`) with the waypoint pinned to the hull. For campaign airborne
  shelling raids, `shelling/airborne.rs` detours the controller entry and writes
  a forward waypoint along each defender's chosen radial heading into
  `Creature+0xbf0/+0xbf4`, and detours the controller's engine-command build
  site (`0x14006d7d9`) to replace the slow stock velocity controller with a
  continuous full 2.0 boost: all four command angles (`0x64`/`0x65` swivel
  servos and `0x66`/`0x67` engine banks) aim along the heading and both
  strengths are written directly each tick. Flight motion is armed only after
  the first active battle draw, so the setup anchors used for camera capture
  stay fixed through loading and defenders do not move before the scene is
  presented. Each defender picks a random heading in the upward half-plane (never
  downward) once armed and reflects horizontally off the bounded roaming box edges,
  turning horizontal at the top bound so boost never drives it into the terrain
  (expanded into the camera framing); nearby defenders add a separation push so
  they do not cluster. Every tick clears engine temperature, heat dose and lock
  timer (`+0x2ec/+0x2f0/+0x810`) on all engine parts of the tracked defenders, so
  continuous full boost never ignites or thermal-locks them. Defenders whose two
  bank thrust sums are not both active stay on the stock hold path. Real shells
  remain native unguided gravity arcs from `shell::spawn`; airborne target
  tracking is passive and never rewrites shell velocity or position. The raid
  tracks smoothed hull position, velocity and acceleration per defender inside
  `airborne::flight_tick`, predicts a module intercept with two quadratic
  fixed-point iterations, clamps acceleration/lead and biases airborne module
  selection toward the inner hull. A defender holds its current heading while a
  real shell is inbound, and a shell whose predicted path would cross a side
  wall or top ceiling is skipped in favor of another target or the next cadence
  beat. A native `Body_DieExplode` (`0x140023ac0`) is a hit confirmation; a live
  tracked shell that falls below its target's hull centre plus half-height and
  margin is untracked and refunded within a capped retry budget. On retry #2+
  the defender's own waypoint is nudged slightly toward the intercept line;
  shells are never bent or teleported. If the retry budget runs out, remaining
  misses simply finish the raid cleanly.
- **Background pass-down shells.** Airborne raids spawn independent
  non-interactive backdrop shells stochastically from the barrage RNG instead
  of deterministic looping lanes. Each shell chooses its own world-space start
  and end points across the full actual captured viewport (left/right/top/
  bottom from the framed projection, including the zoom-cap overscan), with a
  random fake perspective scale as the only visual/depth variation; every
  backdrop shell keeps the barrage's single attack angle (`approach_offset`)
  and the same world speed as the foreground/real shells (`SHELL_MAX_SPEED`).
  Bursts and pauses are random, the active pool is capped, and spawning is
  held until the opening whistling warning round lands (the same opening rule
  as the ground/real barrage), then stops when the barrage's firing budget is
  spent. They simply descend from above the
  screen to below it with a cheap two-layer tapered shaft; they have no terrain
  target, collision, impact FX or audio. The foreground flights keep their
  full depth-banded capsule and explosion path.
- `UpdateStrategicFleet` calls its unload helper at `0x1401126ec`. When
  `Escadra+0x52c` is enabled and the unload deadline has expired, it can replace
  expanded ships with a compact design (`0x140111f3e`); the gate checks the
  timed `m_damageCounter`, not each part's remaining HP. The raid clears the
  native `canBeUnloaded` flag only on a garrison that takes damage, through the
   ship's resolved fleet pointer at `Creature+0xa70`, as read directly by
   native extraction at `0x14020f3d3`. That flag is serialized by `Escadra_RegisterProperties`
  (`0x14010085b`) and keeps the whole fleet resident, trading memory for
  preserved ship state without a second damage path.
- The level is a host for the native encounter contract, not the owner of
  the raid presentation. There is no `Shelling.seria`: cloning the asset
  would still run `SCR_MISSILE`, and a new script would need its own setup and
  return path. The raid snapshots defender hull bounds and samples terrain
  with `Landscape_GroundHeightAt` (`0x1402ee0c0`). At the battle renderer
  dispatch (`0x140300d7d`), it temporarily overrides screen target and zoom, scales the
  native shake down for the full draw, and restores stock values afterward. Incoming
  tracers invert that same projection to enter from above the viewport
  and draw before the stock battle overlay flush (`0x140309408`), not through
  the player target-box branch.
- The raid does not drive, create or extend any `BLACK` overlay or fade cover:
  the stock native screen transition handles scene entry, and the raid hands
  control back to native teardown with no end-of-raid fade. Camera projection
  globals are written only inside the draw-scoped save/override/restore around
  `0x140300d7d`; the raid never writes what `UpdateZoom`/battle aim share from
  setup or tick.
- **Real shells.** `shelling/shell.rs` builds one shell exactly as `FireShell`
  (`0x1400300d0`) case `0x19` does, minus the gun: `New(0xa40)`
  (`0x140334094`), `Body::Body_Constructor(body, false)` (`0x140015ed0`),
  `CreateShell(body, x, y, 0.375, 0.375, 6666.666, 3)` (`0x14004edd0`),
  `Body+0x1fc = 1`, `(*(code **)(*Level_m_world + 0x50))(Level_m_world, body, 0,
  0)` with `Level_m_world` at `0x147fc6f88`, then
  `Body::Body_InitializeCannonShell` (`0x140052a80`) with the 180 mm HE record
  from `FindAmmoIndex("ITEM_AMMO_180MM")` (`0x14021abb0`, table at
  `0x143a13be0`, stride `0x188`), no owner, no firing body, no source body,
  `player_ship = false`, light 10000, health 1, shake 30 and a spread of 0.004
  rad instead of the vanilla 0.02. An owner-less shell has `Node::owner.id == 0`,
  so `b2CFilter_ShouldCollide` (`0x1402858c0`) gives it no own-ship immunity;
  `alignment = 0` keeps it neutral, so the same-side plane/bullet rule cannot
  filter it. `Body_Explode` (`0x140029b60`) finds no player owner and applies
  the non-player `0.66` damage scale. `FireShell`'s random launch timer at
  `Body+0x3c0` is written as zero, so no launch grace can swallow a shell.
  The two native calls with stack arguments are reached through assembly stubs
  that read their arguments from a caller-owned struct and own their stack
  frame, because stack arguments read from a Patchy callback frame are not
  reliable (CCU 0.2.33 crashed that way; see
  `hf_notes/docs/findings/engine/gui-shell-initializer-frame.md`).
- A spawned shell arms through logic id 100 (`+0x38c = mass * 25` after about
  20 world units of flight) and detonates on contact through
  `Projectile_DetonateOnImpulse` (`0x14001d1e0`) → `Body_DieExplode`
  (`0x140023ac0`) → `Body_Explode` → `Body_AreaDamageFromBlast`
  (`0x14002cdc0`). World gravity is 9.82 units/s² with +y down, so the launch
  direction and speed solve the arc from the spawn point to the aim point; the
  native speed jitter (0.98 to 1.2) and spread only move the arrival time and a
  few units of drop, because the trajectory still passes through the aim point.
- Cosmetic ground misses still use `FX_SpawnExplosionDebris` (`0x1401c7270`) for
  the stock particles and transient effect light, without `Body_Explode`, a
  projectile or a blast pass. The FX routine's audio tail (`0x1401c937f`) is
  skipped only during shelling's synchronous invocation; ordinary explosions
  still use stock audio.
- Vanilla 180 mm HE shells (`FireShell` case `0x19`) spawn with
  `lightPower = 10000`, the warm light colour `(1.0, 0.9843, 0.8235)` and a
  fast fade (`Body_InitializeCannonShell`, `0x140052a80`). The shell body has no
  sprite: its glow is that light. The cosmetic spectator tracer draws a long
  red-orange capsule with a deep halo and a small white-hot core. Its length is
  fixed in screen pixels (46 px before depth scaling) and
  divided by the live camera zoom, and each colour layer uses tapered end
  slices, so it stays compact and rounded instead of collapsing into a
  rectangle or stretching into a thin streak at replay distances. There is no
  wake.
- `FX_SpawnExplosionDebris` registers each particle effect in the global FX
  list (`0x1439e5fd8`, count `0x1439e5fe0`) and links it to the stage-`0x29`
  flash body. After the synchronous shelling spawn, the raid can scale the
  new FX objects' base and target RGB/alpha fields
  (`+0x1dc..+0x1e8`/`+0x1ec..+0x1f8`) by a per-impact random 0.70-1.00 scale,
  biased low with a squared unit roll; the list delta bounds the walk, so no
  effect from another scene is touched. That scaling is gated off in
  `SHELLING_FX_OPACITY_ENABLED` while the depth read is tuned. Ground hits
  scale the spawn size by `0.5x/1x/2x` before drawing. Foreground hits promote
  the stage-`0x29` flash body to `0x30` so the stage-`0x2a` ground bodies draw
  underneath them; far/mid/near keep the stock ground occlusion. The flash
  body's light power (`+0x92c`) stays stock so the scene light grid is
  unchanged. Body opacity is also left stock: scaling it amplified the flash
  instead of dimming it.
- Hull sizes come from `Creature+0x1848` (full bounding-box width) and
  `Creature+0x184c` (full height), both written by `CalculateStats`; the hit
  model uses the full width x height footprint in metres. The target garrison's
  airborne state matches the native defender-deployment predicate
  (`Battle_DeployFromReserve` `0x1402d24af`, `BattleSpawner_SpawnShips`
  `0x1402d1be1`): a fleet is airborne when its altitude (`Mark + 0x168`) is
  non-zero OR its `m_unready` (`Mark + 0x188`) is zero. `m_unready` drains to
  zero while the alarm (`Mark.alert`, `+0x190`) is active, so an alarmed
  garrison still parked at its city counts as airborne even if its altitude is
  still zero; native Combat spawns it in the air, and the shelling raid forces
  the same airborne branch in `SCR_MISSILE_SpawnDefenders` for this state.
- Shell tracers call `Gfx_DrawWorldLine` (`0x140248ba0`) with world-space
  endpoints. The native function performs campaign projection, screen clipping
  and HGE quad submission, avoiding the invisible font-overlay path.
- `Escadra` and `Location` share the `Mark` position at `+0x150/+0x154`.
  `Escadra_ApplyMapModeFields` (`0x1400f92b0`) sets the current altitude
  at `+0x168` to 9000; `+0x368` is the requested altitude, not the current one.
- The map renderer's stage-`0x3d` flush call (`0x14030d620` → `0x140083b50`) runs
  before the fisheye/CRT post-passes and observes the firing fleet's drawn marker
  position after its movement update. It follows the original fleet identity
  through selection changes, interpolates new tracer launches between
  observations, and never changes an airborne tracer's launch point. The barrage's
  initial origin is also sampled from the drawn fleet marker, so the first tracers
  leave from the white player circle; in high zoom each airborne tracer fades the
  launch marker's `Gfx_WorldToScreenShaken` parallax offset out along its flight so
  it starts on the marker and lands on the plain city projection.
- The preview uses the shared game-thread GUI click dispatch for the native
  fleet-panel artillery button, knobs and counter, with bounded fleet, gun and
  GUI-list reads. The old bottom-screen status, round and cancel/abort boxes
  were removed in v0.5.4. The lanyard adds two small hook sites: a
  detour on `HGE_Impl::Input_PushEvent` (`0x140173910`) that swallows the left
  press/release on the handle, and a call-site trampoline at `0x14026c89f`
  (`UpdateZoom`) that runs the native `Gui_ApplyMapModePanelShake`
  (`0x1402641f0`) and then adds the CCU firing-shake offset to the nine
  map-mode panels. The lanyard and handle are drawn with native screen-space
  `Gfx_DrawWorldLine` strokes at the post-`ps_main` overlay seam
  (`0x14030da75`); the targeting arrow is drawn pre-fisheye in `on_map_frame`.
  The lanyard anchor follows the native `MAPMODE_FLEET` shake plus the same firing shake. The native controls
  live on the fleet panel (button/knobs on stage 2, counter on stage 3), with
  the lanyard drawn post-`ps_main`.

## Next gameplay slice

The current resolver keys on the city coordinate and the hostile role-2
garrison within 5 units. Follow-ups: resolve against the `Location` identity
instead of coordinates, add the city-service refusal, and trigger the surviving
garrison's alarm.

The native strategic blast wrapper (`Escadra_ApplyBlastDamage`, `0x1400f0cc0`)
is not used. The tactical raid uses native missile encounter aftermath instead.

For refueling, stock station transfer runs separately from the fuel purchase
screen. Zeroing stock would remove fuel, not establish service refusal, and
wouldn't prove that another fill path cannot replenish it. The scripted
`RUINED_FUEL` action is not a service ban: it clears `Location+0x305` at
`0x1400b830b` after the player salvages fuel. The saved `m_ruined_fuel` byte
controls whether ruined-city dialogue offers `RUINED_CITY_ORDER_FUEL`
(`0x1400a9d93`), not whether a normal station sells or transfers fuel.
The first refusal implementation needs one per-city policy checked at the
native buy path (`FUEL_BUY_SLIDER`, `0x140137140`) and the docked player
transfer (`0x14011525c`), leaving transfer from other sources and unhit
cities alone.

## Manual checks

- With the option off, or on a fleet with only 130 mm or 203 mm guns, no
  preview control should appear. Select a different fleet with 180 mm guns
  and check that it appears.
- Buy several shells with the slider. Check that each shell costs 10 gold, adds
  to the owned BASE BLEED count, and removes the same amount from the city's initial
  stock (100-300 shells by default, per `shells_in_shop`). Cancel should make no changes. After a save and reload, check both
  counts and confirm BASE BLEED stays out of tactical selectors.
- Left-click a city in preview mode and adjust the round count. The target card
  must have no border box and must start typing immediately on the first visible frame.
  Expected hits should increase with rounds while ETA stays the same and matches the first map burst.
  The label must say the count is for the 120 × 80 m reference hull. When the target garrison is
  alarmed/considered airborne (including an alarmed garrison still sitting at its city), the FCR
  domain is the air-mode domain; a quiet landed garrison uses ground mode. Change the
  distance and check a target just inside and outside the 100 km range. Below 1000 shells or
  out of range, `CIV.DMG:` and faces must stay hidden; at 1000 shells in range,
  `CIV.DMG:` types in from the start and one upset face begins decoding. Set 1000-1999
  shells and verify one upset face decodes next to `CIV.DMG:`; 2000-2999 shows two, and each
  further 1000 adds one, wrapping five per row. Reduce from 1000 to 990 and verify the
  `CIV.DMG:` row and face are replaced right-to-left by random decode glyphs before
  disappearing; raising back to 1000 cancels the erase and retypes the row. At 100+ km/h in
  range the first line reads `TOO FAST` (English) / `СЛИШКОМ БЫСТРО` (Russian); at 100+ km the first
  line reads yellow `OUT OF RANGE` / `ВНЕ РАДИУСА` with no speed warning. With `coreLanguage` other
  than `1`, English labels apply (`TOO FAST`, `OUT OF RANGE`, `EST.HIT:`, `CIV.DMG:`, and
  `BARRAGE INTERRUPTED` when interrupted); with `coreLanguage == 1`, Russian labels apply
  (`СЛИШКОМ БЫСТРО`, `ВНЕ РАДИУСА`, `В ЦЕЛЬ:`, `УЩЕРБ:`, and `ОБСТРЕЛ ПРЕРВАН`).
- With an FCR fleet, turn the radar on, set ground mode, and pick a city inside
  the tracking range: the preview should show `| FCR` and roughly 50% more
  expected hits at 50 km (about 13.2 vs 8.7 per 100 rounds). Turn ground mode off
  or move the city outside the tracking range and the marker and bonus should
  disappear. With sector mode on, a city outside the
  selected sector must not get the bonus. Against an airborne garrison the domain flips:
  air mode gives `| FCR`, ground mode does not. During a barrage, moving or accelerating
  should only worsen accuracy for rounds launched afterwards; a mid-barrage scramble should
  drop the ground-mode FCR bonus on new launches and update the in-flight airborne state.
- Select a target and check the lanyard drops from under the fleet panel and
  swings when panning/zooming the map. Click the handle while moving fast,
  out of range, or with zero rounds: it should stay locked and a plain click
  must not fire or move the fleet. Grab the handle and pull it down while
  conditions are met; the barrage must start only after the downward pull, and
  the cockpit panels should shake briefly with each report. With `easy_lanyard`
  on, a single click on the handle must fire when conditions are met and still
  must not fire or move the fleet when they are not. Change the fleet's
  orders or altitude and confirm they still work. The countdown must advance
  with time compression and the gunfire must stop when another fleet is
  selected. Pressing the artillery button again must interrupt the barrage without changing the fleet's
  orders and leave unlaunched rounds available for the next order. During an
  active barrage, move the fleet beyond 100 km from the target: shelling must
  stop, `ОБСТРЕЛ ПРЕРВАН` must appear, and already launched rounds must still
  land. Splitting a ship with a 180 mm gun off the firing fleet must also abort
  the barrage, while splitting off a ship without 180 mm guns must let it
  continue.
- Pull the lanyard and keep both the fleet and target in view. Bright native-line
  shell tracers must visibly leave from the drawn white player marker, travel the
  whole route, and not sit at the muzzle or city. Pale bursts are misses; orange
  bursts are effective hits. Turn the battery and select another fleet: new tracers
  should follow the original battery, and airborne tracers should not jump.
- On a backup campaign save, let a barrage finish against a hostile garrison.
  Verify the camera holds the whole group near the bottom without chasing
  impacts, keeping only a softened version of the stock shake. Check the wind-only opening, the lulls between salvos,
  and that the real shells visibly descend from above and end in stock
  explosions on the hulls, with modules burning and breaking off in real time.
  Compare the `shelling barrage plan` shell count with what actually lands: the
  count is resolved from the defenders' hull sizes, so a large ship should take
  more shells than a small one at the same distance. Shell an alarmed/airborne
  garrison and verify its defenders spawn in the air in the raid instead of on
  the ground. Compare a single mount and
  a heavy battery: the latter should have more ground bursts, denser groups and
  a less uniform sound mix. Check the plan, impact, unload opt-out and
  native-return logs. Re-shell the same garrison; damaged survivors should not
  need expansion. Save/reload, then enter ordinary combat and confirm the same
  damage and no extra hit at spawn. Also check a city with no garrison and a normal missile
  attack, neither of which should open a shelling raid.
- Compare equally sized groups of 1-180s, Sarmats and Squalls. With the same
  round count, the higher-throughput battery should finish firing sooner.
- Cancel, switch fleets, open a modal, and leave and re-enter the map. Check
  that targeting does not leak into vanilla map orders or other screens.
