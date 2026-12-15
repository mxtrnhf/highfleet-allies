# Strategic shelling

CCU requires the bundled **Ammo Extended**. BASE BLEED is defined as a normal custom
ammo in `Modloader/config/ammo_extended.json` (`ITEM_HGBB`, calibre 250), so the
record exists from startup and CCU never creates or moves ammo-table records.
Leave `"enable": true` in `Modloader/config/ccu.json` before starting the game.

In any city supplies room, hover the painted BASE BLEED crate (Ammo Extended places
the shelf panel there) and click it, choose the number of shells with the
slider, then click **BUY**. Each shell costs **10 gold**. The first visit to a
city stocks 12,500 shells; the city keeps the remainder across visits and saves,
and the owned shells live in the profile item list. BASE BLEED carries calibre 250, so
it never appears in tactical ammunition selectors or gun reserves.

With ACES also installed, standalone Shipworks exposes **A.C.E. → SHELLING**.
That test panel uses the same range and hit model, lets you
pick the shell count with the campaign step buttons and the firing distance,
and stages the current roster in the spectator barrage. Its **DMG VIEW** shows
the captured module panels after the raid. See [Shipworks test encounters](shipworks-test-allies.md).

On the campaign map, select a player fleet with at least one working 180 mm
gun, click **SHELLING**, then left-click a visible city marker. Set the round
count with **−100**, **−10**, **+10**, and **+100**. A new plan starts at 100
rounds or the available stock, whichever is lower. Selecting a city drops a
lanyard handle on a rope from under the fleet/artillery panel. The rope is a
real jointed chain of point-mass segments solved with position-based distance
constraints, with the handle block as the heavy end mass; it is 40% shorter
than the first version and swings when the map camera pans, settling quickly
back to its calm hanging state. To fire, grab the handle with the left mouse button and pull it down past
the trigger distance with a real pull motion: at the travel threshold the pointer
must still carry downward speed of at least 600 px/s measured over a ~30 ms
window. Simply dangling the handle or slowly dragging it down
never trips the lanyard (a plain click does nothing). The handle is grabbable at
all times while a target is selected; when the target is out of range, the
fleet's map speed is at or above **100 km/h**, or no valid round plan exists,
pulling does nothing at all—no firing, notice or retract—and releasing returns the handle normally. The rope's joints are drawn as short alternating segments and the chain reels
back up under the panel when the selection is cancelled or the barrage starts. While the
previewed fleet is at or above the limit, the strategic map shows a blinking
red `СБРОСЬ СКОРОСТЬ` centered above the target card in the game's `vcr_16`
CP1251 font, even before firing. Target and round selection still work while
moving. The lanyard press and release are swallowed at `Input_PushEvent`
(`0x140173910`) so they never start a map click or drag underneath. Pulling the
lanyard fires the barrage immediately; pulling the lanyard immediately injects a
heavy-impact shake modelled on native missile/nuke strikes: a random-direction
`FAST_SHAKE_X/Y` impulse of 550-800 units (native strategic missile launch uses
500-800) plus a `SLOW_SHAKE` directional source (`0x148075d00/d04`, from the
target city toward the view centre), native slow decay `source *= 0.95`,
`SLOW_SHAKE = (SLOW_SHAKE + source) * 0.99` clamped to 100, and a 0.45 s
decaying random rumble burst at 18% scale. Panels receive the native smoothed
`FAST_SHAKE` panel offset plus the directional slow shove (scaled by the
per-panel native factor). **CANCEL** leaves
the preview. During a barrage **ABORT** leaves unlaunched rounds in stock.

The working mounts determine the firing time using their rates, magazine
sizes, and reload times. This is a strategic pacing estimate and skips
tactical crew/perk modifiers. The range is a flat **100 km**; altitude no
longer extends it. ETA is the first round's flight time at a fixed
strategic speed of 1 km/s (five seconds minimum). It depends only on the
distance when the fire order is issued, not on the firing window or battery
size. Subsequent fleet movement changes tracer origins, not the barrage's
arrival schedule or hit odds.

## Hit model

One shell's chance of landing on a ship is proportional to the ship's size in
metres, inversely proportional to the firing distance in kilometres, and reduced
by the firing fleet's speed. This is a **balance proposal**, not measured
ballistics:

```latex
p = \min\left(1,\; 0.01 \cdot M \cdot \frac{4}{V} \cdot \frac{L}{D}\right)
```

`L` is the target hull's longer bounding-box side in metres, `D` the firing
distance in kilometres, `V` the firing fleet's map speed in km/h clamped to
`1..=100` (so stationary counts as 1 km/h and the speed factor is `4 / V`), and
`M` the fire-control multiplier. One world unit is treated as one metre: the
game never shows a length in metres, and 1 unit ≈ 1 m is the scale that makes
world gravity (9.82 u/s²) and the ships' airspeeds physical. With the current
coefficient a stationary 120 m hull takes about 4.8 shells per 100 rounds at
100 km, 9.6 at 50 km and 48 at 10 km, and the chance saturates at about 4.8 km;
at 50 km/h those values are 0.096, 0.192 and 0.96. A 264 m hull takes about 21.1
shells per 100 rounds at 50 km and a 50 m hull about 4 when stationary. The
firing speed is fixed when the fire order is issued, like the distance and fire
control; later fleet movement only changes tracer origins.

The fleet's ground radar sets `M`. It is `1` normally and `1.25` when the firing
fleet has a working fire-control radar (`teleTracking` above zero), the radar is
on, ground mode is set, the target city is inside the FCR tracking range, and
the city is inside the selected sector when sector mode is active. A pure radio
radar gives detection but no tracking, so it does not earn the bonus. The preview
marks a bonus with `| FCR`; the tactical raid resolves the same multiplier, so
the visible shell count matches the preview. This is a flat balance value, not a
measured radar improvement.

The contact LED on the right map panel (`Mapmode2.png` sheet 3857,3860) lights
through the game's native GUI alarm overlay whenever any campaign city is within
the 100 km shelling range of the selected fleet and passes that fleet's
ground-mode FCR scan, even when no city is selected for an artillery strike. It
uses the same additive orange `radar_dot` lamp effect as the strategic missile
selection switches. It stays dark for air-mode radar, pure radio sets, a city
outside the selected sector, or cities beyond 100 km.

The map preview is a **generic estimate**: it assumes the 120 m reference hull
and says so in the label. The real count is resolved once the raid has loaded
its defenders, from each ship's own hull size, so the raid log and the preview
can differ. Each round is resolved on its own: it lands on a ship with that
ship's chance, or it misses. When the ships together would cover more than the
whole dispersion pattern the chances are scaled down, so a barrage can never
land more shells than it fired. A raid spawns at most 240 real shells; the
surplus is dropped and logged.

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
same 0.60 s descent as every other cosmetic shell. It waits above the viewport while the
whistle builds, enters around 2.34 s, and lands at 2.94 s, 0.5 s before its
3.44-second `incoming_whistle_1.ogg` cue ends. That opening blast is visibly
larger and uses a heavier three-layer bass impact. The ordinary barrage then
resumes. Every 10th scheduled shell also carries the whistle. Ground bursts use four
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
background sprite. The raid samples up to 180 ground strikes. Misses are
cosmetic and never damage anything. Salvo sizes follow a repeating 1-4-6-3-7-5-6 rhythm,
with an uneven human-paced pause between groups. Native
defender setup deploys up to four ships.

The tactical mix is deliberately much louder, with frequent stock samples
whose transients are already clipped, mixed with metal impacts and cracks.
The barrage palette is bass-heavy: ground misses use `explosion_big_far`,
pitched down so the impacts carry weight at the spectator camera distance. Real
shells bring their own stock detonation effect and sound.

After the last shell has landed and the scene has settled, the stock BLACK
overlay fades to opaque over one second and the raid hands the scene back to
the game. The cover remains through teardown. The native kill-confirmation cue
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
includes `shelling barrage ended; fading to black`, `shelling blackout reached
opaque` with the observed duration and alpha, and defender IDs, driver state,
HP and part counts before and after the barrage. `ALLY SPAWN` includes absolute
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


- One barrage runs at a time. Trying to fire from a second fleet's preview
  reports that another barrage is under way.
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
- When a barrage has launched **1000** rounds, CCU arms the `shelling_retaliation`
  trigger in `hf_events` for the target city. On the next landing there, a
  weighted-random file-driven pack event plays first, before any native city event:
  no refueling (`Location+0x274` fuel stock zeroed, `НЕТ ЗАПРАВКИ`), no shipworks
  (`NO_REPAIR`, `БЕЗ РЕМОНТА`), or no supplies (`NO_SUPPLIES`, `НЕТ СНАБЖЕНИЯ`).
  After the denial scene, `continue_native_event` resumes the native city event
  that was selected for that landing, if one spawned.
- An active barrage aborts immediately if the firing fleet's map speed reaches
  100 km/h again; **АРТ.УДАР** pressed while the barrage is under way and
  **ABORT** do the same. Interrupting stops future launches and leaves unlaunched
  rounds in stock, but the rounds already launched keep their map trajectories,
  impacts and normal end-of-barrage shelling sequence: the visual plan is
  truncated to the launched count and the spawned raid resolves with only those
  launched rounds.
- A barrage does not alter the firing fleet's speed, route, move orders or
  altitude. The user can maneuver throughout firing and while the last
  rounds are airborne. Firing is refused at a map speed of 100 km/h or more
  (`Mark::velocity` at `+0x158` is metres per second; km/h is x 3.6); the
  target and shell count remain selectable, and the blinking red warning stays
  centered above the target card while the fleet remains too fast.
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
- The target tooltip card stays visible through an active barrage and through an interrupted barrage's landing tail. While interrupted, the red flashing `ОБСТРЕЛ ПРЕРВАН` warning is centered above that card in `vcr_16`; both it and `СБРОСЬ СКОРОСТЬ` wait until the card has finished growing to full size and typing its contents. Map visualization uses the native `Gfx_DrawWorldLine` primitive at the map
  renderer's stage-`0x3d` flush (`0x14030d620`), submitting into the pre-fisheye
  render target before the original flush. The `ShaderMapPostProcessing`
  `ps_fisheye` pass (`0x14030d68d`) then warps the range ring, speed-limit warning,
  target card and shell/impact visuals together with the native map markers and
  range circles, and `ps_main` (`0x14030d9b0`) adds the CRT pass. The targeting
  arrow instead follows native `MISSILE_MARK`, which is a `Gui_RenderElementPass`
  element drawn after `ps_main` in raw screen coordinates: a second trampoline hooks
  the post-`ps_main` `MAPMODE_FLEET` flush (`0x14030da75`) and draws the arrow there.
  Its origin is the exact native arrow projection
  `Vec2_WorldToScreen(fleet+0x150, false, 1.0)` (no high-zoom `1.3` divisor and no
  fisheye mapping, matching vanilla at every zoom level), while its tip is the raw
  cursor screen position while picking a city. Once a city is selected, the same
  arrow stays drawn from the fleet to that city's raw projected position. The arrow uses a
  1 px stroke like native `MISSILE_MARK`. Right-clicking while still picking a
  city closes the selection and consumes the click (plus a paired event within
  200 ms) so the native `MAP_MAP` right-click cannot move the fleet. After a
  city is selected, the target stays programmed and the map is free again: a
  right-click moves the fleet normally without dropping the artillery
  selection. The range
  ring origin mirrors the native `displayLables` range circles: the escadra's
  logical map anchor (`fleet + 0x150`) projected with `Vec2_WorldToScreen` and the
  current zoom divisor (`1.3` in high zoom, `1.0` otherwise), with the ring radius
  projected by the same divisor. Text is the target terminal card beside the selected
  city plus the blinking red speed-limit warning centered above the card. The target card is
  visible only at the two closest strategic-map zoom levels (`MAP_ZOOM_MODE` `1` and `2`): a
  white border-only empty rectangle (150 x 60 px, placed 38 px from the city centre) grows from its centre in five discrete
  terminal-like steps over 0.325 s, then types `EST.HIT:<decimal>` and `CIV.DMG:` with one or
  two random `Midground2` `sign_angry` sad-face icons only while at least 1000 shells are
  selected (below that the `CIV.DMG:` label stays empty), one character cell every 55 ms in
  `vcr_14`. The card's animation clock only advances while the two closest zoom levels are
  active, so selecting a city while zoomed out starts the build only once the player zooms in.
  The estimate is one-decimal expected hits for the planned rounds and live firing solution;
  its displayed value is held while the shell count is being adjusted and for 0.9 s after the
  last wheel/button adjustment, then updates only when the new estimate differs from the shown
  value by a fresh random 1.1–2.4-hit deadband and at least 1 s has passed since the previous
  accepted render. Accepted updates erase the old number in one
  frame and type the new digits in one character at a time at the card's 55 ms typewriter pace.
  Only the numeric field is rebuilt, so the border does not regrow, the static labels do not
  retype, and the face count stays fixed for that target selection.
  Each visible shell is one filled disc — a dot — drawn as two
  concentric `Gfx_DrawCircleClipped` rings (0.5 and 1.2 px radius, 1 px stroke) so
  the strokes close into a small disc; a single wide stroke over the primitive's
  six-segment ring draws radial spokes. Dots keep travelling
  when another fleet is selected and follow the battery's launch cadence. At high
  cadence up to 24 airborne rounds are sampled by a fixed per-barrage stride, so
  a dot keeps its identity through impact instead of jumping as the sampling
  window moves. A landed round leaves a shockwave: one `Gfx_DrawCircleClipped`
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
  The setup (`0x1402d45c0`) and teardown (`0x1402d4f20`) otherwise remain native.
  Teardown moves surviving creatures back into the campaign and recomputes fleet
  state. The normal Combat spawners are untouched.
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
- `Gui_BlackoutOverlay_BeginClear` (`0x1402130b0`) and `_BeginOpaque`
  (`0x140213fc0`) use the singleton at `0x143a13b08`. Logic id 10000 handles the
  element in `creatureLogic`: state 0 ramps alpha (`+0x8f8`) toward the target
  at `+0x3d4` by `dt / +0x3d0` per tick, state 1 holds that target, state 2
  ramps alpha down by `dt / +0x3d0`, and state 3 is inert. The raid holds the
  `BLACK` cover opaque (`state 3`, alpha 1) across the level load, fades it out
  over 0.7 s when the wind cue plays, and fades it back in over 1 s once the last
  shell has landed. The fade-in creates a fresh element with
  `Gui_CreateBlackOverlay` (`0x1401ca120`, mode 1) because the level-load
  instance can be unlinked before the barrage ends; the returned pointer is
  polled for alpha instead of the singleton. This hides the visible level
  assembly without a new asset.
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
  model uses the longer side in metres.
- Shell tracers call `Gfx_DrawWorldLine` (`0x140248ba0`) with world-space
  endpoints. The native function performs campaign projection, screen clipping
  and HGE quad submission, avoiding the invisible font-overlay path.
- `Escadra` and `Location` share the `Mark` position at `+0x150/+0x154`.
  `Escadra_ApplyMapModeFields` (`0x1400f92b0`) sets the current altitude
  at `+0x168` to 9000; `+0x368` is the requested altitude, not the current one.
- The map renderer's stage-`0x3d` flush call (`0x14030d620` → `0x140083b50`) runs
  before the fisheye/CRT post-passes and observes the firing fleet's position after
  its movement update. It follows the original fleet identity
  through selection changes, interpolates new tracer launches between
  observations, and never changes an airborne tracer's launch point.
- The preview uses the ally DLL's existing game-thread GUI input and click
  dispatch for the round buttons and **SHELLING**/**CANCEL**, with bounded
  fleet, gun and GUI-list reads. The lanyard adds two small hook sites: a
  detour on `HGE_Impl::Input_PushEvent` (`0x140173910`) that swallows the left
  press/release on the handle, and a call-site trampoline at `0x14026c89f`
  (`UpdateZoom`) that runs the native `Gui_ApplyMapModePanelShake`
  (`0x1402641f0`) and then adds the CCU firing-shake offset to the nine
  map-mode panels. The lanyard and handle are drawn with native screen-space
  `Gfx_DrawWorldLine` strokes at the post-`ps_main` overlay seam
  (`0x14030da75`), alongside the targeting arrow. Its anchor follows the
  native `MAPMODE_FLEET` shake plus the same firing shake. The native control
  lives on stage 67, after the stage 65/66 cockpit panels, rather than on the
  default stage 60 shared with map markers.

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
  12,500. Cancel should make no changes. After a save and reload, check both
  counts and confirm BASE BLEED stays out of tactical selectors.
- Left-click a city in preview mode and adjust the round count. Expected hits
  should increase with rounds while ETA stays the same and matches the first map burst.
  The label must say the count is for the 120 m reference hull. Change the
  distance and check a target just inside and outside the 100 km range.
- With an FCR fleet, turn the radar on, set ground mode, and pick a city inside
  the tracking range: the preview should show `| FCR` and about 25% more expected
  hits. Turn ground mode off or move the city outside the tracking range and the
  marker and bonus should disappear. With sector mode on, a city outside the
  selected sector must not get the bonus.
- Select a target and check the lanyard drops from under the fleet panel and
  swings when panning/zooming the map. Click the handle while moving fast,
  out of range, or with zero rounds: it should stay locked and a plain click
  must not fire or move the fleet. Grab the handle and pull it down while
  conditions are met; the barrage must start only after the downward pull, and
  the cockpit panels should shake briefly with each report. Change the fleet's
  orders or altitude and confirm they still work. The countdown must advance
  with time compression and the gunfire must stop when another fleet is
  selected. **ABORT** must cancel the barrage without changing the fleet's
  orders and leave unlaunched rounds available for the next order.
- Pull the lanyard and keep both the fleet and target in view. Bright native-line
  shell tracers must visibly travel the whole route, not sit at the muzzle or
  city. Pale bursts are misses; orange bursts are effective hits. Turn the
  battery and select another fleet: new tracers should follow the original
  battery, and airborne tracers should not jump.
- On a backup campaign save, let a barrage finish against a hostile garrison.
  Verify the camera holds the whole group near the bottom without chasing
  impacts, keeping only a softened version of the stock shake. Check the wind-only opening, the lulls between salvos,
  and that the real shells visibly descend from above and end in stock
  explosions on the hulls, with modules burning and breaking off in real time.
  Compare the `shelling barrage plan` shell count with what actually lands: the
  count is resolved from the defenders' hull sizes, so a large ship should take
  more shells than a small one at the same distance. Compare a single mount and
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
