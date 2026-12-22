# 0.5.65

- Replace lanyard `shake` choices with `off` (0x), `low` (1x, new default replacing `standard` at the same 1x strength), `high` (3x, replacing `strong` and its old 2x meaning) and `on` (10x) in both `ccu.json` and MOD SETTINGS `LANYARD SHAKE` (key `shake` unchanged). Existing user configs keep working via input aliases: `noshake`/`no shake` -> `off`, `standard` -> `low`, `strong` -> `high` (3x), and the legacy 10x label -> `on`. Unknown JSON values log a warning and fall back to `low` (1x); MOD SETTINGS offers only `off;low;high;on` (default `low`).
- Localize the strategic-map shelling target card status/prefix strings by the live native `coreLanguage` (`0x1403c0e1c`, read per frame so an options language switch applies immediately; `1` = Russian, every other value falls back to English): too fast `TOO FAST` / `СЛИШКОМ БЫСТРО`, out of range `OUT OF RANGE` / `ВНЕ РАДИУСА`, hit estimate prefix `EST.HIT:` / `В ЦЕЛЬ:`, and civilian-damage label `CIV.DMG:` / `УЩЕРБ:`. Cyrillic is emitted as single-byte CP1251 glyph codes for the native `vcr_14` VCR font renderer (never UTF-8); colon placement, the trailing space before face icons, measured prefix offsets, typewriter/decode/erase timing, colours and card geometry are preserved.
- Localize the barrage-interrupted warning under the same live language rule: `ОБСТРЕЛ ПРЕРВАН` (CP1251, NUL-terminated) for Russian and `BARRAGE INTERRUPTED` (ASCII, NUL-terminated) for English, keeping `vcr_16` red styling, centre alignment above the card/city anchor, blink cadence and linger/dedup state unchanged.

# 0.5.64

- Replace the fixed 12,500 HGBB first-visit city stock with an inclusive uniform random integer drawn once per previously unstocked city via `time::pick`, controlled by the new JSON-only `shells_in_shop: [min, max]` key in `ccu.json` (default `[100, 300]`, also in bundled and compiled defaults, not listed in MOD SETTINGS). Both endpoints are inclusive and possible; the city keeps the remainder across visits/saves and the per-city name-keyed trigger marker still prevents restocking after sell-out (existing already-stocked cities keep their stock and gain the marker). Valid values are two integers in `0..=2147483647` (`i32::MAX`, the native item count type) with `min <= max`; a missing key uses `[100, 300]` and an invalid value logs a clear warning and falls back to `[100, 300]` without failing config loading. `starting_shells` and the one-time starting grant are unchanged.
- Add JSON-only `tactical_battle_adjustments` boolean to `ccu.json` (default `true` in compiled, bundled and live configs, not in MOD SETTINGS). When `false`, CCU restores native cruiser combat behavior for: (1) arena/landscape scaling and scaled cursor target-selection radius (effective map scaling now requires both `tactical_battle_adjustments` and `combat_level_scaling.enable`; native hooks stay installed and replay stock calls), (2) CCU's FCR off-screen guide labels/tips, and (3) CCU's yellow pre-aim lead square. Gating `tactical_hud::draw()` early also suppresses CCU's non-native `ALT` panel readout so the battle HUD is fully native; strategic shelling hooks and tracers are unaffected. `tactical_battle_adjustments: true` leaves current behavior unchanged.

# 0.5.63

- Restore the legacy unheadered `hf_ccu_shelling_v1` export alongside `hf_ccu_shelling_v2` so older ACES releases keep working against new CCU. The v1 table (`preview` at `+0`, `start` at `+8`, 16 bytes) and v1 `preview` output record (32 bytes, original field offsets and status semantics) are pinned by compile-time layout assertions; `hf_ccu_shelling_v1` returns null while CCU is disabled. Both `v1` and `v2` previews share the same `compute_preview` model calculation, and `v1` `start` reuses the unchanged `test_start` entry point. New ACES (`hf_aces` v0.6.2) remains v2-only and is unchanged.
- Copy `hf_events` v3/v2/v1 cross-DLL API tables with `read_unaligned()` after span-readability validation instead of `pointer.read()` so foreign table alignment is never assumed beyond byte readability.

# 0.5.62

- Harden 37 mm C-RAM native writes and mount filtering: validate full `Body` (`0xa40`) and modeled `PartStats` (`0x150`) spans and page writability on the weapon counter/block/latch range (`0x850..0x876`) before writing, centralize `BODY_WIDTH`/`BODY_HEIGHT`/`BODY_WEAPON_*` and `MAP_TARGET_POSITION` offsets in `shared/native_layout.rs` with RE citations and compile-time assertions, and load 37 mm ammo only on mounts that pass the clearance/belly filter so excluded belly mounts are never mutated. Apply page writability checks before C-RAM burst-latch writes too.
- Count working 37 mm mounts on unstaged campaign garrison ships without world-space belly/corridor rejection during post-raid calculated damage (those ships retain campaign map heading and unverified scene bounds centers; in-game comparison with staged counts remains for maintainer validation).
- Keep CIWS turret aim and the rendered 180 mm interception streak on the exact same schedule-time segment `[origin, target]` using identical `fraction * (0.75 + 0.25 * fraction)` progress, so camera framing/zoom changes mid-flight no longer make the tracers and turret fire diverge.
- Fix `entry_hold_blocks` geometry at the 20 km non-owner hold radius: hold when the destination lies inside the hold zone (including stationary inside the zone) or when the movement segment `[position, destination]` actually gets meaningfully closer to the city (minimum segment distance below `current_distance - 0.5 km`), and allow tangential fly-by or shallow-grazing orders to pass instead of pinning the fleet indefinitely. Fix stale `2 km` non-owner hold comments.
- Guard cross-DLL ABI boundaries with version/size validation and panic boundaries: `ShellingApi`/`ShellingPreview` now live in `hf_mod_support::shelling` with `abi_version`/`struct_size` headers and layout assertions and are exported as `hf_ccu_shelling_v2` (validated by raw header reads before writing/calling; `hf_ccu_shelling_v1` removed). `hf_events` client now prefers `hf_events_v3` (validating `abi_version == 3` and `struct_size >= 40` via raw scalar reads plus readable table spans before reading function pointers), falls back to unchanged `hf_events_v2` (24-byte layout) then `hf_events_v1` (16-byte layout, `schedule_city_event` only with once-only warning when `show_event` is called), and negatively caches a missing/unusable `hf_events` DLL so calls never repeatedly enumerate process modules or spam warnings. All tables are copied by value with compile-time size/offset assertions and no `'static` borrows; CCU never calls global `clear_scheduled_events`.
- Wrap GUI callbacks (`tick`/`click`), map render hooks (`on_map_frame`, `on_map_overlay_post`, `on_clock_hr_render`), raid hooks (`tick`, `after_setup`, `after_teardown`, `render_battle`, `draw_tracer` and other raid callbacks), wheel/build/shop/landscape/lanyard hooks in `catch_unwind`; raid setup/tick/teardown panics reset a poisoned `RAID` state back to `State::Idle` so native scene progression and teardown continue cleanly, and render/tick/clock hooks fall back to stock drawing or restored shader state on panic. Teardown now always clears raid state even if a mutex was poisoned.
- Short-circuit `log_panel_diag` before any memory reads or GUI scans in release builds (`cfg!(debug_assertions)`) and downgrade its output from `info` to `debug`; fix duplicated doc comment in `presentation.rs`.

# 0.5.61

- Scope native combat-scene interruption to the player escadras actually staged in the scene (`SIDE_A` and `SIDE_B` link vectors, matched by stable `FleetId` or overlapping tracked ships). An unrelated escadra keeps its barrage running across another escadra's missile attack, air raid, or fleet combat.
- Track `ОБСТРЕЛ ПРЕРВАН` warnings per fleet instead of one global record, so multiple interrupted barrages keep independent city anchors, blink clocks, and linger windows; duplicate same-city warnings are drawn once. Card warning state now also consults the fleet's warning record, fixing zero-round interruptions after a scene.

# 0.5.60

- Log the native combat scene interruption once per scene transition instead of on every frame of the tactical scene.

# 0.5.59

- Fix the `ОБСТРЕЛ ПРЕРВАН` warning still being lost across a native missile attack: keep the native-combat latch active while the loaded level script is `SCR_MISSILE`/`SCR_BOMBERS`/`SCR_COMBAT` even if `CAMPAIGN_MAP` is briefly non-zero during the tactical scene, return early from the map tick while a native combat scene is loaded (so battle-time clock changes cannot reset shelling state), and preserve the armed interrupted warning if the campaign clock jumps on return from a native combat scene. Added a log line when the campaign clock jump clears shelling state and when a native combat scene is detected off-map.

# 0.5.58

- Fix the `ОБСТРЕЛ ПРЕРВАН` warning disappearing after a native missile attack, air raid, or fleet combat: latch the native combat scene when its pending `SeriaToLoad` request or active `SCR_*` script is seen, so transient off-map loading frames (`SCR_MAP` / empty pending name before `SCR_MISSILE`/`SCR_BOMBERS`/`SCR_COMBAT` takes effect) no longer clear the interrupted warning and menu state. Interruption also triggers on the pending request frame while the map is still up. Added a resume log line for the warning.

# 0.5.57

- Interrupt active barrages when the player is pulled into native tactical scenes: a strategic missile attack (`Missile.seria` / `SCR_MISSILE`), an air raid (`Bombers.seria` / `SCR_BOMBERS`), or fleet combat (`Combat.seria` / `SCR_COMBAT`). CCU's own shelling raid (also `Missile.seria`) is excluded. Already-launched rounds keep their landing tail; unlaunched rounds stay in stock. The `ОБСТРЕЛ ПРЕРВАН` warning is preserved across the native pre-combat/battle sequence and resumes at its city-relative anchor for the normal linger when the strategic map returns.

# 0.5.56

- Tune 37 mm C-RAM interception down to about 15% of would-be hits in the normal four-Wanderer / 12-barrel case by lowering the interception ceiling from 50% to 40%: `P_int = 0.40 * (1 - exp(-N_eff / (3.0 + 0.5 * barrels)))` (4.4 effective mounts vs 12 barrels is now 15.5%, down from 19.3%).

# 0.5.55

- Make native C-RAM track incoming shells instead of firing straight up: intercepted airburst points now sit far out along the barrage approach line (430-720 m above the hull, offset laterally by the approach slope), turrets aim at the shell's moving tracer position each tick, intercepted visual flight lasts at least 1.05 s, and native fire begins 0.55-0.80 s before airburst. Added explicit stock `shell_out_small_far_01..03` audio on each successful native 37 mm shot.

# 0.5.54

- Give native C-RAM turrets time to aim: idle unassigned 37 mm mounts continuously track straight up via native command 200, intercepted rounds get at least a 0.85 s descent before airburst so the slow 37 mm servo can slew from its design angle, and both available mounts are assigned per interception.

# 0.5.53

- Fix defenders' native 37 mm `FireGuns` refusing with `block=1.500`: non-player AI guns can spawn latched in the native 3 s fire / 1.5 s pause cycle (`+0x870` block timer, `+0x874/+0x875` latch). Clear the block timer and latch on staged 37 mm mounts at spawn and before each C-RAM `FireGuns` call; leave the native rate timer (`+0x86c`) intact so FireGun still limits cadence. First-shot diagnostic showed `fired=false` with loaded=100, power=1.00, rate=0.000, block=1.500.

# 0.5.52

- Load defender 37 mm mounts when a shelling raid spawns them: resolve `ITEM_AMMO_37MM` via `FindAmmoIndex`, set each working 37 mm gun's ammo slot (when wrong), full loaded magazine (`weapon_ammo_loaded`) and a full reserve magazine (`weapon_ammo_amount`). Freshly spawned saved defenders start without serialized runtime weapon counters, which left native `FireGuns` with an undefined/empty magazine. Only staged tactical defenders are modified; campaign garrison counting for post-raid calculation stays read-only.

# 0.5.51

- Replace the synthetic CIWS tracer lines with real native 37 mm gun fire: assigned defender 37 mm mounts are turned with native command 200 (`Part_HandleCommand`) toward the airburst point and fired through native `FireGuns` (0x1400559e0), so the game spawns its own 37 mm shells, tracers, muzzle flashes and sound. Remove the fake `ciws_burst` renderer; keep the cosmetic incoming tracer and airburst. Add native FireGuns diagnostics and teardown shot counts.

# 0.5.50

- Rework 37 mm C-RAM visuals to read as panicked vanilla-style 37 mm fire instead of silent airbursts: tracers now leave each turret muzzle with a muzzle flash, travel the entire mount-to-airburst path as layered yellow-white streaks at a rapid cadence, use wider/wilder 37 mm spread with occasional off-axis rounds, and both mounts fire most of the time.

# 0.5.49

- Count 37 mm C-RAM mounts from the live ship part list instead of `Creature.gun_group_0/1`, which can still be empty at the native `Missile.seria` setup callback (logs showed `upward 37mm [0, 0, 0, 0]` on four Wanderers). Add C-RAM mount diagnostics and keep upper-half 37 mm turrets in armored recesses while still rejecting blocked belly mounts.

# 0.5.48

- Fix upward 37 mm mount detection on vanilla ships such as Wanderer: use the narrow barrel centerline above the mount and ignore open truss/hardpoint frames (`MDL_FERMA*`/`MDL_HARD*`) and parts overlapping the mount body. The earlier full-turret-width corridor falsely rejected upper side turrets in armored recesses, leaving every ship's upward 37 mm count at 0.

# 0.5.47

- Add 37 mm C-RAM air defense against incoming 180 mm strategic shells as a deterministic second-stage check after a ballistic hit: `P_int = 0.50 * (1 - exp(-N_eff / (3.0 + 0.5 * barrels)))`, capped at 50%, with allied ships contributing 40% of their upward 37 mm mounts. The standard dispersion hit model and `EST.HIT` preview are unchanged.
- Count working upward-capable 37 mm mounts (`PartStats.caliber == 5` / `MDL_CANNON_30_6`) on both staged defenders and untargeted garrison ships, using the mounting geometry to reject belly-mounted or overhead-blocked turrets.
- Render intercepted rounds as purely visual descending tracers ending in mid-air flak airbursts with rapid 37 mm CIWS bursts from 1-2 upward mounts (preferring the target ship, then allied umbrella ships). Visual interceptions are capped at 48 proportionally; no live 37 mm projectiles are spawned and airbursts cause zero hull damage.
- Post-raid calculated damage re-rolls the whole garrison (staged + untargeted ships) with the full garrison 37 mm umbrella counts so untargeted ships use consistent air-defense math.

# 0.5.46

- Make amplified `shake` modes snap back as a shake instead of a lingering camera displacement: the multiplier now scales only the fast lanyard impulse, while the directional slow shove keeps its normal 1x decay.

# 0.5.45

- Limit the `shake` multiplier to artillery-fire lanyard shake only. Camera panning (`TARGET_SCREEN` pan shake) and other native shake stay at normal strength; the selected multiplier now scales only the lanyard fast impulse and its directional slow shove.

# 0.5.44

- Add a configurable lanyard shockwave strength `shake` setting, exposed as `LANYARD SHAKE` in MOD SETTINGS: `noshake` (0x), `standard` (1x), `strong` (2x), and `Smack my bitch up` (10x). The selected multiplier scales the full panel offset (fast shake plus directional slow shove).

# 0.5.43

- Restore the lanyard-pull screen shake: v0.5.34 stopped CCU writing the map-mode panel positions and relied on the native `Gui_ApplyMapModePanelShake` pass, but CCU's synthetic impulse only fed its private shake simulation and never wrote the native `FAST_SHAKE` globals, so the native pass had no shake to apply. The render seam now writes the nine cockpit panel positions directly from the simulated shake again, as it did through v0.5.33, while keeping the pixel-snap alignment for CCU's knobs and shell icon.

# 0.5.42

- Increase the non-owner city-under-shelling hold radius from 5 km to **20 km**. The firing escadra's own close-range shelling handoff remains at 2 km.

# 0.5.41

- Allow a fleet held outside a shelled city to move away: the native hold check now also requires the fleet's move destination (`targetPos`) to point toward the shelled city. Right-clicking a destination away from the city releases the hold so the fleet spins back up; selecting the shelled city again re-arms the hold and Pyotr notice. The hold radius remains 5 km only for this non-owner city-under-shelling rule.

# 0.5.40

- Hold non-owner escadras at **5 km** from a city under another escadra's active barrage (the firing escadra's own close-range shelling handoff stays at 2 km). The first hold triggers the `city_under_bombardment` Pyotr notice, now with periods on both the prompt and reply.
- The `city_under_bombardment` reply now closes directly via the native `EXIT` answer token (with `hf_events 0.10.2`), removing the empty dialogue page after replying.

# 0.5.39

- Make the 2 km hold check run inside the per-fleet native `UpdateStrategicFleet` recalculation hook instead of the rendered-frame GUI tick. Under time acceleration the GUI tick can miss a fleet crossing the 2 km radius between frames; the native hook now evaluates the latest active-barrage snapshot, closes the dialogue trigger, zeroes `m_velocity` after recalculation and before movement, and releases the fleet on the first native tick after shelling ends.

# 0.5.38

- Fix the 2 km hold not stopping the approaching fleet: `UpdateStrategicFleet` recomputes `Escadra_RecalculateAggregateStats` every tick before moving, overwriting the earlier `m_velocity = 0`. The recalculation call site is now trampolined so held fleets have their freshly recomputed map speed zeroed immediately after the native stats calculation; releasing a hold lets the next native recomputation restore speed naturally and resume the existing move order.
- Update the `city_under_bombardment` reply to «Понял, подождём, пока артиллерия не закончит» (EN: "Understood, we will wait until the artillery finishes").

# 0.5.37

- Hold any non-owner player escadra at 2 km from a city under another escadra's active barrage by forcing its map speed to 0; restore its last natural speed automatically when the barrage ends. Owner fleets keep the existing close-range shelling handoff, and a fleet that is itself shelling the same city is not held. The first hold in an approach triggers Pyotr's one-answer notice through the `hf_events` `city_under_bombardment` event ("Мы не можем отправить флот в город под обстрелом" / "Понял, подождём, пока парни отработают").

# 0.5.36

- Align the two CCU knobs and the shell counter icon with the `MAPMODE_FLEET` panel's pixel-snap grid. Knobs and icon are drawn at scale 0.5, so `Sprite_PrepareRenderQuad` does not snap them and they previously slid subpixel against the panel's floored art during pan shake. At the map render seam CCU now adds the panel's subpixel snap correction `(floor(offset_x + 0.5) - offset_x, floor(offset_y) - offset_y)` to the knob child positions and to the icon sprite offset; the icon's resting screen point is also moved to the integer `(1482, 297)` (offset `[67.5, -1.0]`).

# 0.5.35

- Fix the artillery button visually jittering out of sync with the `MAPMODE_FLEET` panel during vertical map panning. The button's pre-snap screen Y was 280.5 while the panel art is at an integer Y phase; `Sprite_PrepareRenderQuad` floors snapped GUI sprite positions, so the button crossed integer pixel boundaries 0.5 px out of phase with the panel. Move the button center Y to 280.0 (same resting pixel, same snap phase as the panel); X stays at 1292.5 to match the panel's `.5` phase.

# 0.5.34

- Diagnostic follow-up: stop CCU's render-seam panel-shake simulation from writing the nine map-mode panels' positions. The native `Gui_ApplyMapModePanelShake` pass now owns all panel motion; CCU only reads the live `MAPMODE_FLEET` position minus its stored base for the lanyard anchor and diagnostics. Coordinate logging from v0.5.33 remains.

# 0.5.33

- Add diagnostic logging for the `MAPMODE_FLEET` panel and `CCU_BTN` (`АРТ.УДАР`) transforms: target/zoom/fast/slow shake inputs, native shake cache, applied panel offsets, panel/button local positions, screen positions, world positions and GUI/shake flags. Logged from both the render seam and game tick whenever values change (throttled ~60 Hz).

# 0.5.25

- Apply the airborne-garrison accuracy debuff (kata 9avp): binary landed vs airborne target state multiplies shell dispersion sigma by `k_air = 2.5` in `estimate.rs`, using `RoundShot.target_airborne` for resolved rounds and the live airborne predicate for previews/estimated hits.
- Retry-nudge after a single miss (`RETRY_NUDGE_MISSES = 1`): the defender's own waypoint is steered slightly toward the shell intercept after the first miss instead of waiting for two.

# 0.5.24

- Replace airborne-target shell homing/teleporting with honest ballistics: shells launch unguided from `shell::spawn` at a two-step quadratic intercept lead using smoothed per-defender position/velocity/acceleration, clamped acceleration/lead and inner-hull module bias.
- Hold a defender's heading while a real shell is inbound and defer slots whose predicted path crosses a side wall or top ceiling (pick another target or next cadence beat).
- Passive tracked-shell outcome checks: native `Body_DieExplode` confirms a hit; a live shell falling below the target hull returns a miss refund within a capped retry budget `(resolved/2).max(6)`. Retry #2+ nudges the defender's own waypoint slightly toward the intercept line; shells are never bent or teleported. Budget exhaustion lets the raid finish cleanly.

# 0.5.22

- Restrict airborne defender boost headings to the upward half-plane (`anywhere but down`), with boundary/separation handling clamped so engines never point downward into the terrain.

# 0.5.21

- Apply the architect's fix without blackout/fade coverage: remove the custom airborne 2x2 spawn hook (`0x1402d4b26`) and keep native `Missile.seria` airborne slots; keep the native gear-fold snap; delay airborne boost until the first active battle draw so setup anchors and camera framing stay fixed through load; keep the CCU tracer camera draw-scoped at `0x140300d7d` only (no persistent camera writes from setup/tick).
- Remove all CCU black overlay/fade handling, including the level-load hold and end-of-raid fade-to-black handoff; the raid returns to native teardown as soon as the barrage settles.
- Mark v0.5.16 as the stable baseline.

# 0.5.16 — stable

- Fix airborne spawn placement hook: replay its stolen `xor r8d,r8d; lea rdx,[rbp+0x67]` instructions after the call bridge restores volatile registers, preventing an immediate crash in `Landscape_GroundHeightAt` when spawning defenders.

# 0.5.15

- Reduce 1-180 fake ground-shell density with a steeper barrel-density curve while keeping 6+ barrel batteries dense.
- Fold airborne shelling defenders' landing gear on spawn using the native `ShipLink_SnapAllBodies` routine and spread the campaign airborne spawn slots on a wider 2x2 grid.
- Replace airborne shelling defender weaving, jinks and boost pulses with a continuous full boost along a random 0-360° radial heading inside the bounded box, clearing engine temperature, heat dose and lock timer each tick so boost never ignites or locks the engines.

# 0.5.14

- Lower the opening crowd + alert shout chance from 100% to 5%.

# 0.5.13

- Scale tactical shelling visualization and pacing by the firing fleet's working 180 mm barrel count: salvo sizes, cosmetic ground-miss budget, tempo, live in-flight cap, airborne backdrop tracers/bursts and real-shell spacing now follow a logarithmic 1–18+ barrel curve. Barrel count does not change how many real hits the hit model resolves.

# 0.5.12

- Track the firing fleet's ships during an active barrage. If a split-off ship carries a working 180 mm gun, abort the barrage with the `ОБСТРЕЛ ПРЕРВАН` warning; if the split-off ships have no 180 mm guns, the barrage continues.

# 0.5.11

- Abort an active barrage with the `ОБСТРЕЛ ПРЕРВАН` warning when the firing fleet moves beyond the 100 km range from its target city, matching the existing speed-limit and manual interruption behavior. Anchor the interrupted warning to the barrage's target city snapshot.

# 0.5.10

- Make the per-mount barrage shell load limits configurable through optional top-level `ccu.json` keys `load_limit_1_180` (default 125), `load_limit_2_180` (default 250) and `load_limit_squall` (default 750), not listed in the default config or MOD SETTINGS. Also omit `starting_shells` from the bundled default `ccu.json`.

# 0.5.9

- Cap a fleet's barrage rounds by mounted gun load limits: 125 per 1-180, 250 per 2-180/Sarmat and 750 per Squall, summed across all working mounts on all ships in the fleet and still capped by owned stock.
- Rename the MOD SETTINGS page from `CCU` to `CRUISERS & CARRIERS`.

# 0.5.8

- Add an optional top-level `starting_shells` value to `ccu.json` (default `500`, not shown in MOD SETTINGS). A new campaign starts with that many BASE BLEED shells in the profile stock; the grant is recorded in the profile trigger map so it happens once per campaign.

# 0.5.7

- Add an `easy_lanyard` toggle to `ccu.json` and the CCU MOD SETTINGS manifest, default OFF. When ON, a single click on the lanyard handle fires the barrage (when the normal firing conditions are met) instead of requiring a downward pull.

# 0.5.6

- Center the strategic-map artillery range ring like the native `displayLables` player range circles: project the logical fleet anchor (`fleet + 0x150`) with the current zoom divisor (`1.3` in high zoom, `1.0` otherwise) and omit the high-zoom `MapShipBody` cache and `Gfx_WorldToScreenShaken` parallax offset, so the ring stays concentric with the native player range circle at every zoom. The in-range color test uses the same ring center.

# 0.5.5

- Map shelling dispersion now uses a seeded 2D Gaussian scatter (truncated at three sigma) instead of small-modulus lattice offsets, and the lateral arc spread uses a truncated Gaussian; this removes the square/diagonal patterns visible at high game speed.
- Map launch intervals are jittered per barrage around the nominal cadence while staying in round order; the campaign firing/debit schedule and the tactical `Missile.seria` raid are unchanged.

# 0.5.4

- Remove the old artillery GUI boxes from the bottom of the strategic map (status/rounds label, FIRE/CANCEL/ABORT and −100/−10/+10/+100 buttons). Rounds are adjusted with the native fleet-panel knobs and counter; the artillery button cancels the preview or interrupts an active barrage, and the lanyard fires.

# 0.5.3

- Set scene wind volume to 30 and calm crowd volume to 70; use only `crowd_calm_01.wav`.

# 0.5.2

- Balance scene audio: calm crowd volume 58, wind volume 20.

# 0.5.1

- Set final scene wind volume to 28.

# 0.5.0

- Lower scene wind volume from 18 to 8.

# 0.4.99

- Raise calm crowd volume from 38 to 48 and lower the scene wind cue from 38 to 18.

# 0.4.98

- Pre-strike lead-in is now 2 s; the wind cue starts with the calm crowd, the crowd is lightly muted (volume 38) and keeps playing until the first impact. The voice alert now plays a fixed first 1.1 s (cutting only the last 0.45 s) before the leading impact instead of a random 0.4–0.6 s tail.

# 0.4.97

- Pre-strike delay is now 3 s: during it the scene plays `crowd_calm_01/02.wav` from a random excerpt (BASS channel seek on the live sound handle), then the warning whistle, then `voice_alert_04.ogg` cut off at the leading round's impact.

# 0.4.96

- Voice alert is now always `voice_alert_04.ogg`, and when the alert triggers the leading strike is delayed by 1 s for longer preparation.

# 0.4.95

- Rework the enemy voice alert around the opening round only: remove random mid-barrage voice lines; with a 100% chance (testing) the line starts 0.40–0.60 s before the leading round lands and is cut off exactly at that impact while artillery stays lightly ducked until the cut.

# 0.4.94

- Remove the `alarm_radio` squelch and `intercom_out` close click from enemy radio voice alerts; the lines now play without added clicks.

# 0.4.93

- Suppress both opening and mid-barrage enemy radio voice alerts when the defenders are airborne.

# 0.4.92

- Shorten mid-barrage voice lead-in to 0.20–0.40 s before the landing explosion (less gets cut off) and lightly duck artillery/explosion volume to 70% while a voice line plays, restoring full volume at cut-off or line end.

# 0.4.91

- Add mid-barrage enemy radio voice alerts: 55% chance per 2.5–5 s probe, scheduled 0.45–0.90 s before an upcoming cosmetic shell lands, and abruptly cut off mid-sentence at that landing via a zeroed native volume multiplier so the explosion swallows the tail.

# 0.4.90

- Rework the leading-round alert voice into a distant late enemy radio warning: 70% chance, a short 0.08-0.22 s delay after the blast, lower/randomized volume and pitch, an `alarm_radio` squelch opening the channel, and an `intercom_out` click closing it when the chosen line ends.

# 0.4.89

- Add `incoming_whistle_2..4.ogg` to the game install and release media, and randomly pick one of the four whistle variants; each variant's cue length drives the warning round and sampled-shell landing timing.
- Trigger a random stock `Media/Snd/voice_alert_01..05.ogg` voice line right after the leading (delayed warning) round lands; 100% chance for now.

# 0.4.88

- Watch artillery overlay: remove the continuous arc stroke and leave only the minute ticks/marks. Make the ticks discrete — round current minute and remaining time to whole minutes, and draw each lit tick at full alpha (`1.0`) with no partial illumination; >60-minute overlap ticks still recolor to `#FFFF4D`.

# 0.4.87

- Anchor the `ОБСТРЕЛ ПРЕРВАН` warning relative to the target city (fixed screen offset from the city's projected position) instead of a fixed screen point, so it moves with the map/camera like the city/card but keeps the same relative placement before and after visualization.

# 0.4.86

- Pin the `ОБСТРЕЛ ПРЕРВАН` warning to the first screen position where it appears instead of following the target card/map camera; the same fixed anchor is used while the card is visible and during the 2.5 s post-visualization linger.

# 0.4.85

- Watch artillery overlay: render at 50% opacity and use a brighter yellow (`#FFFF4D`) for the >60-minute overlap pass.
- Freeze the lingering `ОБСТРЕЛ ПРЕРВАН` warning anchor on its first frame so it stays at a fixed screen position instead of drifting with the map camera after shelling/visualization.

# 0.4.84

- Watch artillery overlay: make the >60-minute overlap shade clearly distinct (`#FFD84D`), and only show the overlay for a queued preview when the selected fleet can actually shell the selected city (within range, not too fast, nonzero rounds, valid firing solution).

# 0.4.83

- Watch artillery overlay: if the remaining shelling estimate exceeds 60 minutes, draw the overlapping minutes after the first full 60-minute turn (minute 61 onward) in a slightly lighter amber shade (`#F2A62E`) on both the arc and the minute ticks, so the second pass is visible instead of being clamped invisibly.
- `ОБСТРЕЛ ПРЕРВАН` warning now persists after shelling visualization/raid returns to the map: it lingers for 2.5 s at the last target-card anchor (falling back to the interrupted city's card position) with the same red blinking cadence. The warning state survives the CCU raid transition and clears on normal off-map exit/reload.

# 0.4.82

- Move the watch artillery arc and minute-tick overlay to the outer chapter ring so the tick overlays cover the watch's actual minute marks: ticks at radii 68–79 px, arc at 77–80 px (watch gauge is 160x160, no overscan beyond radius 80). Use warm amber-gold `#E89518` for both overlays.

# 0.4.81

- Watch artillery overlay: brighten and yellow-shift the continuous arc to `0xFFFFE000`, mute the map-HUD shader `floatParam1` around the overlay like the native clock alert branch so the previous marker's value cannot tint it, and light the 60-minute track ticks (`#B59B09`) from the current minute hand to the shelling end (one tick per minute, up to the full dial).

# 0.4.80

- Watch artillery arc now follows the **minute hand** and counts shelling time in minutes: the arc starts at the current minute-hand position, one full dial turn equals 60 minutes (one hour), and longer remaining shelling clamps at a full ring. Use a slightly brighter/yellower shade (`0xFFC8FF00`).

# 0.4.79

- Guard the watch artillery arc render hook to the live campaign map (`CAMPAIGN_MAP != 0`) so a stale cached arc can never draw if another screen renders a `MAPMODE_CLOCK_HR` element during a scene transition.

# 0.4.78

- Add a per-escadra artillery-time arc to the strategic-map watch using the native watch/alarm ring path: the `MAPMODE_CLOCK_HR` render branch gets a thin curved lime (`0xFFA8FC00`) stroke inside the watch annulus from the current hour hand to the selected escadra's active barrage landing end. The sweep follows campaign time in real time, clamps at one 12-hour dial turn, follows the selected escadra, and covers both an active barrage and a queued preview with a selected city and rounds. It clears when that escadra has no active barrage/queued plan or has finished landing.

# 0.4.77

- Allow two or more escadras to shell the same city in one combined damage event: overlapping landing windows are grouped per city, finished barrages wait while the rest of the group is still firing/landing, and the group resolves once into one combined raid visualization with all shots. Non-overlapping same-city barrages (A lands before B's shells start reaching) remain separate sequential events. Close-range handoff stays immediate per barrage.

# 0.4.76

- Treat a queued shell plan as selected shells for shelling, not only a started barrage: dialling/queueing shells in an escadra's preview immediately reserves them first-come first-served in the shared ledger, lowers other escadras' counters, and carries the same reservation into the active barrage when firing starts. Cancelling the preview or aborting releases the unlaunched/queued remainder. Stale queued previews for escadras that leave the live roster are pruned.

# 0.4.75

- Make campaign shelling state per-escadra instead of global: each escadra keeps its own preview, target, round plan, and active barrage, and several escadras can shell independently. Add a shared session-only reservation ledger for unlaunched rounds: the selected escadra's counter is physical BASE BLEED stock minus other escadras' reservations (own launches trickle down; another escadra reserving immediately lowers it; an early abort releases the unlaunched remainder and raises other counters). Per-escadra map visuals draw all active barrages, and concurrent raid handoffs are serialized through the single native raid scene while other barrages pause across a CCU raid and resume on return.

# 0.4.74

- Fix cursor ship-target selection after arena scaling: the target selector in `UpdateShipsAndMapFrame` uses a fixed 300 world-unit capture radius (`300/(distance+20)` angular cone). With the arena scaled, that un-scaled radius made cursor targeting behave differently. The instruction loading the 300 constant is detoured to a scaled radius (`300 * max(x_scale, 1)`), restoring vanilla cursor target switching for grown arenas.

# 0.4.73

- Fix prediction marker drift at different camera zoom levels: the aim point is now `gun origin + required direction * distance` instead of `hull centre + direction * distance` (which added the gun-to-hull parallax offset, magnified when zoomed in).

# 0.4.72

- FCR guide readability: each guide label now has a dark translucent backing plate (`Gfx_DrawSolidRect`, alpha 0.78) behind the red text, sized to the longest line, in addition to the drop shadows. Text remains deep red and the two-font split is unchanged.

# 0.4.71

- FCR guide red text: replaced the subtle outline with a thicker down-right drop shadow (5 sample offsets for `vcr_14`, two for `flash_large_shadow`) so labels read over bright sky.
- Aim prediction marker: native `sign_aim` square now uses ordinary alpha blending (not additive) and draws a dark down-right drop shadow before the bright yellow square.
- Own-ship panel `ALT` now uses the vanilla panel font: `vcr_30` at scale 0.5 (same as `DrawBattleShipPanel`).

# 0.4.70

- Own-ship panel `ALT` readout switched to `vcr_14` (VCR face).
- Aim prediction marker replaced with a clear yellow `sign_aim` square at the projected lead point for the player's current ship target (`Creature+0xb00`), clamped to the screen edge when the point is off-screen. Removed the tiny aim rings from off-screen labels. The lead solver now tries all guns in both groups until one has supported ballistics.

# 0.4.69

- FCR guide now uses two fonts: `SHIPNAME`, `ALT` and `DST` (renamed from `DISTANCE`) stay in `vcr_14` deep red, now with a thick 2 px black outline for readability; tactical/flavour lines (`AIM`, weapon events, `VEL ... MOVING`) use the allies `flash_large_shadow` face.

# 0.4.68

- Tie FCR guide flavour text to real events: `MAIN BATTERY FIRING` is gun group 1 (`+0x13c0`), `SECONDARY BATTERY ENGAGED` is gun group 0 (`+0x13a8`) (loaded-round decrements); `ASM LAUNCHED` is the anti-ship (Zenith) launch cooldown rise at `+0xd60`; `AAM LAUNCHED` is the anti-air launch counter/cooldown at `+0xc98/+0xd64`. `VEL ... MOVING` with the motion arrow now appears only when no weapon event is active.

# 0.4.67

- FCR guide readability/font fix: `SHIPNAME`, `ALT`, `DISTANCE` and the guide's extra lines now use `vcr_14` scale 1.0 in deep red with a one-pixel black offset shadow so they read over bright sky/clouds; the own-panel `ALT` readout keeps `flash_large_shadow`.

# 0.4.66

- Expand the CCU FCR off-screen guide: labels now use the allies PLAYER-label font (`flash_large_shadow`) in deep red, reveal line-by-line like a terminal (no fake decode glyphs), show the creature design name, altitude, distance and a ported debug-overlay ballistic `AIM ~X.XS` estimate with a yellow aim reticle at the screen edge. Added enemy weapon flavour text (`MAIN BATTERY FIRING`, `SECONDARY BATTERY ENGAGED`, `ASM LAUNCHED`, `AAM LAUNCHED`) and occasional `VEL X KM/H MOVING` with a red circle-and-arrow velocity indicator.
- Fix the own-ship panel ALT readout font to `flash_large_shadow` (allies PLAYER-label recipe), matching the requested HUD text style.

# 0.4.65

- Fix small-ship background gaps/seams after the arena-scale prototype: never shrink `g_levelLandscapeSize` below its native value (native 10000 for Combat.seria), because parallax Ground tile spacing/size is fixed in screen space while total layer coverage scales with the generator width; shrinking it exposed far-layer ends inside the viewport. Keep native landscape width for small/stock ships, and grow it for larger ships with a 15% far-layer margin instead.

# 0.4.64

- Fix FCR guide ship names: read the creature ship design name at `Creature+0xa90` instead of `Node.name` (which showed "PROFILE"), and use a deeper red (`0xffa00000`) for the off-screen guide labels.

# 0.4.63

- Add tactical HUD additions via CCU's existing battle HUD seam: `ALT <metres>M` on the own-ship panel using the native `vcr_30` face (matches the tactical ship panel); and FCR off-screen enemy guide labels in red `vcr_14` showing ship name, `ALT` and `DISTANCE` at the screen border when the flown ship has a live, enabled, powered FCR (`m_mdl_tracking > 0`) and a hostile ship is off-screen.

# 0.4.62

- Fix the Combat.seria arena-scale prototype's background regressions: run the scale before `generateCityLandscape` from the `SCR_COMBAT` call seam, scale the auxiliary bound copies and `g_levelLandscapeSize` as well as the arena bounds so wider fields generate ground/cloud sprites across the full width (bug A). Keep the vertical bounds at least at their original size so the camera's ground-follow eye level and wide-zoom framing do not expose the black band below the foreground terrain (bug B).

# 0.4.61

- Prototype Combat.seria arena scaling: while the Combat pre-combat screen is up, scale the in-memory `LVL_HIGH`/`LVL_LOW` arena bounds around the origin by the largest hull radius among the player reserve and enemy fleets (reference radius `50.0`, clamped `0.6..3.0`, configurable under `combat_level_scaling`). The scale freezes when `IN_COMBAT` starts and resets on the next level load; campaign shelling and other scenes are untouched.

# 0.4.59

- Raise airborne defender baseline dash thrust so ships move faster under barrage, and add rare full panic boosts at 2.0x strength (with a separate lower temperature gate and short pulse) alongside the normal boost pulses; hot/cooldown thresholds keep engines below ignition.
- Split defenders into left-to-right horizontal roaming sectors and add short-range separation steering so ships spread across the screen instead of clustering together; wander box widened to match.

# 0.4.58

- Delay airborne background pass-down shells until the opening whistling warning round has landed, matching the ground/real barrage rule; no backdrop shells spawn during the whistle wait.

# 0.4.57

- Fix background pass-down shells to use the barrage's single attack angle and the same world speed as the foreground/real shells (`SHELL_MAX_SPEED`). Only their screen positions, above/below overshoot and visual perspective depth are randomized; no random lateral angle or flight duration.

# 0.4.56

- Replace the deterministic looping background lanes with stochastically spawned, non-interactive pass-down shells. Each shell is generated on its own random screen lane, depth, speed and slight lateral drift, crosses the full actual viewport from above to below, and has no terrain target, collision, impact FX or audio. Spawns come in random bursts and stop when the barrage's firing budget is spent.
- Spread backdrop shell fire across the full captured viewport instead of only the hull-fitted ground box (which was narrower than the screen at the zoom cap).
- Make airborne defenders stay in a constant moving/evasive state: override all four engine/servo command angles and directly write both engine-bank strengths each tick along a persistent jink/weave dash instead of the slow stock velocity controller, with larger horizontal/vertical evasion bounds. Shell launches immediately retarget a lateral jink and short boost; pulse boosts and hot-engine coasting are gated so engines do not lock out. Guided real shells still track live modules and detonate on target.

# 0.4.55

- Airborne shelling raids now drive their enemy defenders through the native idle steering controller: each ship roams a bounded evasion box around its spawn formation, retargets its waypoint every 0.4-0.9 s, and pulses engine boosts (about 1.85x command strength, gated on engine temperature 330 C and the engine lockout flag). A real shell launched at a ship also triggers a rate-limited jink away from the battery side and a short boost.
- Track each real shell's aimed module and steer its Box2D velocity through the moving part until impact, then reposition and detonate it on the live module at its scheduled landing time. A `Body_DieExplode` hook removes shells that already detonated so no stale body is guided; real damage still resolves.
- Airborne raids frame the wider flight box and add 72 independent cosmetic background tracer lanes with a continuous fake perspective scale (far lanes higher, smaller and dimmer; near lanes lower, larger and brighter), using a cheaper two-layer shaft.

# 0.4.54

- Hide the `CIV.DMG:` row and its upset faces until the target is in range with at least 1000 planned shells (0-999 now stays hidden).
- Dropping below 1000 shells (for example 1000 -> 990) runs the face decode animation in reverse across the `CIV.DMG:` text and faces, right-to-left: cells flicker through random decode glyphs (~160 ms per change, 750 ms lifetime, 60 ms stagger) and then disappear. Returning to 1000+ cancels the erase and retypes the row.

# 0.4.53

- Remove the `AIRBORNE` tag from the shelling target card; airborne state stays internal for FCR domain and per-round tracking.
- Spawn campaign shelling-raid defenders in the air when any staged garrison fleet is airborne by the native deployment predicate (including an alarmed garrison still at altitude 0 with `m_unready == 0`), by overriding the `SCR_MISSILE_SpawnDefenders` altitude-zero airborne branch at `0x1402d4699`. Shipworks shelling test raids keep native placement and ACES's downstream test override still wins.

# 0.4.52

- Match native defender-deployment airborne detection for the target garrison: airborne when fleet altitude (`Escadra +0x168`) is non-zero OR `m_unready` (`+0x188`) is zero, so an alarmed garrison still at its city (its alarm drains `m_unready` to zero) is treated as airborne by FCR domain/accuracy tracking.
- Show a yellow `AIRBORNE` line on the shelling target card when the selected target garrison is airborne, shifting `CIV.DMG:` and its faces below it.

# 0.4.51

- Remove the border box and growth animation from the shelling target card; the card starts typing its text immediately on the first visible frame.
- Hide `CIV.DMG:` and upset faces until the selected target is inside firing range and a non-zero shell count is selected; their typewriter/decode animation starts only when both conditions become true.
- Replace frozen barrage firing parameters with a per-round `RoundShot` log sampled at launch: live fleet distance and speed, FCR lock in the matching domain (ground mode for landed targets, air mode for airborne targets), and a target-airborne state refreshed in flight until each round's impact.
- Resolve per-round hit chances in `shells_on_ships` with a cached repeated-snapshot fast path, record map effective hits incrementally as rounds launch, hand launched shots directly to the close-range raid, and update the preview card and `EST.HIT` estimate for the live airborne/FCR domain.

# 0.4.50

- Slow the target card border animation and split it into two phases: expand vertically from a thin centered bar to full height in five steps, then expand horizontally to full width in five steps.
- Add a per-selection speed variation: 20% chance 20% faster (0.8x), 20% chance 20% slower (1.2x), 60% normal (base 0.65 s).

# 0.4.49

- Slow the upset-face decode animation to a magnetic-tape cadence: character switches every ~160 ms, 750 ms per face, 200 ms stagger between faces.

# 0.4.48

- Remove the smooth face pop-in: upset faces now snap in at full size after their decode glyphs.
- Randomize the face decode glyphs and change them on an irregular ~45 ms cadence for a more jagged terminal decode.

# 0.4.47

- Narrow the target card to 184 px and replace `СБРОСЬ СКОРОСТЬ` with `СЛИШКОМ БЫСТРО`.
- Change the upset-face rule to one `sign_angry` face per full 1000 planned shells (0-999 none, 1000-1999 one, 2000-2999 two, and so on), wrapping five per row and growing the card height per extra row.
- Render faces decoding: each new face flickers through character glyphs, staggered 120 ms, then pops in at its text-aligned position (faces moved up to the `CIV.DMG:` line centre).

# 0.4.46

- Anchor the targeting arrow, range ring and barrage tracer origins to the drawn white fleet marker: draw the arrow pre-fisheye like the native `Hud_DrawMissileRangeIndicator` arrow, use the lead `MapShipBody` projection plus the high-zoom `Gfx_WorldToScreenShaken` parallax offset, project the selected city with the current zoom divisor, and inverse-map the cursor through `ps_fisheye` for the picking tip.
- Sample the barrage's initial visual origin from the drawn fleet marker and fade each high-zoom tracer's launch-point parallax offset along its flight, so shells visibly leave from the white player circle.
- Change `ВНЕ РАДИУСА` in the target card to the game's yellow label tone (`0xFFE9D329`) instead of red.

# 0.4.45

- Only arm the `СБРОСЬ СКОРОСТЬ` speed warning when the selected target is inside the 100 km shelling range; out-of-range selection never shows a speed warning.
- Move the speed warning from above the target card into the card's `EST.HIT` line, and widen the card to 200 px so the full `СБРОСЬ СКОРОСТЬ` text fits.
- Show a steady red `ВНЕ РАДИУСА` in the `EST.HIT` line instead when the selected target is outside 100 km.

# 0.4.44

- Replace the linear shelling hit formula with a 2D dispersion model: `sigma = (1/M) * sqrt(35^2 + (2.5 * D)^2 + (2.2 * V)^2)` and `p = 1 - exp(-(W * H) / (2 * pi * sigma^2))`, using the hull's width and height in metres (equal-area disk approximation).
- Keep the ground-FCR multiplier at `1.25`, now dividing dispersion instead of multiplying the hit chance; the `| FCR` tag, guards and `x1.25` raid log are unchanged.
- Resolve both the staged raid and the untargeted-garrison calculated damage from full hull footprints; update the preview card to a `120x80M` reference hull.
- Reference-hull hit rates (per 100 shells, FCR off): 8.7 at 50 km stationary, 2.4 at 100 km stationary, 66.9 at 5 km stationary, 5.1 at 50 km/h and 2.3 at 100 km/h at 50 km.

# 0.4.43

- Replace the direct 1000-shell city denial effect with an `hf_events` pack trigger (`shelling_retaliation`). The target city now plays one weighted-random file-driven denial event on landing before any native city event, then resumes the native city event selected for that landing.
- Add no-refuel, no-shipworks, and no-supplies denial events with Russian/English dialogue, native-style result banners (`НЕТ ЗАПРАВКИ`, `БЕЗ РЕМОНТА`, `НЕТ СНАБЖЕНИЯ`), and city service effects.
- Lower the BASE BLEED shell price in the Ammo Extended config from 15 to 10 gold without changing the Ammo Extended version.

# 0.4.42

- Narrow the target tooltip card slightly (160 -> 150 px).
- Show the `CIV.DMG` sad faces only while at least 1000 shells are selected; below that the card keeps the label with no faces.
- When a barrage reaches 1000 launched shells, apply one random native city denial effect to the target city through `hf_events`: deny shipworks (`NO_SHIPWORKS`) or deny the supplies shop (`NO_SUPPLIES`). Steam 1.163 has no native refuel-denial action, so refuel is not part of the random event.

# 0.4.41

- Halve the shelling hit-model balance coefficient from 0.02 to 0.01.
- Make firing-fleet speed affect accuracy: the hit chance is multiplied by `4 / clamp(speed_kmh, 1, 100)`, fixed with the firing order and applied in both the map preview and the shelling raid.
- Raise the BASE BLEED shell price in the bundled Ammo Extended config from 5 to 15 gold (`ammo_extended 3.0.1-allies.4`).

# 0.4.40

- Clear a stale shelling raid state when back on the strategic map, so quitting the shelling spectator view to the title screen and loading a save no longer makes the next close-range `BOMBARDMENT COULD NOT START` handoff fail.
- Log the specific reason when a shelling raid cannot start instead of failing silently.

# 0.4.39

- Keep the target tooltip card (`EST.HIT` / `CIV.DMG` box) alive through an active barrage and through an interrupted barrage's landing tail instead of hiding it when the lanyard is pulled or shelling is interrupted.
- Move the flashing red `ОБСТРЕЛ ПРЕРВАН` warning above that target tooltip card (it was previously placed above the status box).
- Delay both `СБРОСЬ СКОРОСТЬ` and `ОБСТРЕЛ ПРЕРВАН` until the target card has finished growing to full size and typing its contents, so the warning never overlaps or precedes the box.
- Stop shaking the map: remove all writes to the game's `FAST_SHAKE_X/Y` and `SLOW_SHAKE` source globals; the impact shake now drives only the cockpit/map-mode GUI panels and the lanyard anchor.

# 0.4.38

- Show the red flashing CP1251 `ОБСТРЕЛ ПРЕРВАН` warning above the shelling status box whenever a barrage is interrupted (speed limit, second АРТ.УДАР, or ABORT) and its launched shells are still resolving, using the same `vcr_16` blink style as the speed warning.

# 0.4.37

- Make shelling aborts preserve the launched rounds: the speed-limit abort, pressing **АРТ.УДАР** again, and **ABORT** now stop future launches and shrink the firing window to the rounds already launched, leaving unlaunched rounds in stock while the launched shells keep their map trajectories, impacts, and normal end-of-barrage shelling sequence (the spawned raid is resolved with the launched count). Unlaunched state no longer clears the map visualization.

# 0.4.36

- Abort an active barrage as soon as the firing fleet's map speed reaches the 100 km/h limit, then continue the normal map tick/flow (normal movement and encounters still execute).
- Pressing **АРТ.УДАР** again while its barrage is under way now aborts the barrage and lets the click run through normal button handling, closing the shelling menu (while audible abort cue plays).

# 0.4.35

- Match the native missile-impact/nuclear-strike feel on lanyard pull: initial random `FAST_SHAKE` impulse now uses the native strategic-missile-launch range (550-800 instead of 200), plus a directional `SLOW_SHAKE` source (0x148075d00/d04) pushed from the target city toward the view center with native decay/0.99 integration and 100-unit clamp, and a shorter stronger 0.45 s rumble burst. Panel displacement now combines the fast native panel-shake vector with the directional slow shove, both scaled by the per-panel native factor.

# 0.4.34

- Trigger the native-style cockpit shake immediately when the lanyard is pulled and the barrage starts, instead of waiting for the first loud report 1.5 s later.

# 0.4.33

- Apply the native-style panel shake at the map render seam (`on_map_frame`, before the cockpit panels are drawn) with a private simulation of the native `FAST_SHAKE` decay and `Gui_ApplyMapModePanelShake` smoothing formula, writing the nine panel positions directly. This removes the dependency on the `UpdateZoom` -> `Gui_ApplyMapModePanelShake` call path that was producing no visible panel motion, while still injecting the same pulse into the game's `FAST_SHAKE_X/Y` globals for the native world shake. Logs the computed shake vector (`CCU: panel shake ...`) while the burst is active.
- Remove the now-unnecessary call-site trampoline at `0x14026c89f`.

# 0.4.32

- Apply the reapplied native panel-shake offset additively on top of the live panel position (the same write path as the earlier working CCU shake), instead of overwriting from the stored base fields; the lanyard anchor records the final applied `MAPMODE_FLEET` displacement.

# 0.4.31

- Make the native shake actually move the cockpit panels: the post-`Gui_ApplyMapModePanelShake` callback now reapplies the exact native smoothed formula (`target = ZOOM*TARGET_SCREEN + 10*FAST_SHAKE`, `cached += 0.1*delta`, `delta/sqrt(|delta|)` with the nine per-panel factors) to the panel positions after the native call, so the `FAST_SHAKE` burst is no longer lost even if the native pass skips or partially resolves its panels. The `MAPMODE_FLEET` offset recorded for the lanyard anchor is the actually applied offset.

# 0.4.30

- Fix the lanyard tripping during slow/small drags: replace the noisy per-frame acceleration check with a short time-windowed downward speed measurement (`>= 600 px/s` over ~30 ms) at the travel/extension threshold, so only an actual yank fires.
- Fix the vanished native shake: `SomethingInputTask` calls `UpdateZoom` twice per frame, so a single 200-unit `FAST_SHAKE` impulse was decayed almost to zero before the panels rendered. The first loud shot now also runs a 0.65 s decaying burst of random-direction `FAST_SHAKE` impulses (starting at 22% of the initial 200 impulse, 35-100% random magnitude each frame), matching the native takeoff rumble, and logs the written `FAST_SHAKE` values.

# 0.4.29

- Require a real pull to fire the lanyard: passing the travel/extension threshold must coincide with downward pointer speed >= 450 px/s or downward acceleration >= 6500 px/s². Slowly dangling or dragging the handle never trips it.
- Replace the synthetic cockpit shake with the game's native shake pipeline: the first loud shot injects a random-direction 200-unit impulse into `FAST_SHAKE_X/Y` (`0x148075cf0/cf4`), which `UpdateZoom` decays (`x -= x * 1.2`) and `Gui_ApplyMapModePanelShake` (`0x1402641f0`) turns into the same smoothed cockpit-panel shake the game uses for takeoff and explosions. The lanyard anchor now follows the native `MAPMODE_FLEET` panel offset.

# 0.4.28

- Simulate the lanyard rope as a real jointed chain: 12 point-mass rope joints solved with position-based distance constraints, with the handle block as the heavy end mass. The handle now hangs from the last segment direction and the rope visibly bends/sags with the chain physics.
- Cut 40% off the rope length: rest anchor-to-handle-centre distance is now 132 px (visible rope ~108 px instead of ~181 px), keeping the same handle block.
- Make the rope settle into its calm hanging state faster with stronger velocity damping.

# 0.4.27

- Keep the lanyard handle grabbable at all times while a target is selected; it always looks ready. When any firing condition is not met (range, speed, rounds or stock), pulling it down past the trigger does nothing (no notice, no firing; release returns the handle normally) instead of locking the handle.
- Limit the cockpit panel shake to the first loud barrage shot (`SHELLING_LOUD_SHOT`), removing the pull-start and subsequent report shakes.

# 0.4.26

- Fix the lanyard being impossible to grab: accept the handle press from a `GetAsyncKeyState` polling fallback in addition to `Input_PushEvent`, store the press point with the event, and log grab/arm transitions for diagnosis. The handle is now grabbable whenever the selected target is in range and the fleet is below the speed limit; pulling with zero/faulty rounds retracts the lanyard and reports the usual plan notice instead of locking the handle.
- Draw the rope as a chain of short alternating woven segments instead of one straight stroke.
- Reel the handle back up under the panel when the artillery selection is cancelled, when the barrage starts, or when the preview closes, instead of disappearing instantly.

# 0.4.25

- Replace the preview's **FIRE** button with an artillery lanyard hanging under the fleet/artillery panel: it drops into view when a target city is selected and swings as a physical block-on-rope pendulum as the map camera pans.
- Fire by grabbing the handle and pulling it down past the trigger distance while the firing conditions are met; a plain click does nothing, the handle locks while out of range/too fast/without a valid plan, and the handle press never starts a map click or drag underneath (`Input_PushEvent` `0x140173910`).
- Add a small decaying cockpit/map-mode panel shake on the lanyard pull and on each barrage report, applied after the native `Gui_ApplyMapModePanelShake` (`0x14026c89f` call site) to the nine map-mode panels; the lanyard anchor follows the same panel shake.
- Move **CANCEL** into the former FIRE slot to the left of the preview status bar.

# 0.4.24

- Keep every shell on the barrage's single attack angle near map edges instead of mirroring it: real shells now spawn off-level along the same approach line, and the PreTask out-of-bounds cleanup call site (`0x14028712f`) skips only the active raid's tracked shell bodies so they survive until impact.

# 0.4.23

- Keep the 1 px targeting arrow from the firing fleet to the selected target city after a city is chosen (not just while picking with the cursor).
- Enforce a 1-second minimum cooldown between accepted `EST.HIT` re-renders, so close-range movement cannot make the numeric field blink/retype rapidly.
- Show the blinking red `СБРОСЬ СКОРОСТЬ` warning above the target card whenever the previewed fleet is at or above the firing speed limit, before FIRE is pressed as well as after a refused FIRE.

# 0.4.22

- Keep the selected artillery target when the player right-clicks the map to move the fleet after picking a city, matching native missile targeting's return to normal map control. Right-click cancel without movement now only applies while still picking the city (`PickCity`), not after the target is programmed.

# 0.4.21

- Fix shells near the tactical frame edges falling almost vertically: edge defenders whose global barrage approach pointed outward had their real-shell spawn clamped to the level arena wall, collapsing the horizontal drift. Edge-target rounds now mirror to the inward approach side (and their cosmetic tracers use the same per-flight bearing), preserving the full angle.
- Move the strategic-map `EST.HIT` target card 10 px farther from the city centre (38 px gap).
- Move `СБРОСЬ СКОРОСТЬ` on top of the target card, centered horizontally above it; render it in red and blink it at 0.4 s on/off intervals instead of the old static yellow label.

# 0.4.20

- Raise the close-range shelling handoff threshold from 1 km to 2 km. Vanilla fleet encounters trigger at 1.0 km in `UpdateStrategicFleet` (`CheckMapMotionEncounter`), so the 1 km handoff raced the native map tick and lost, opening normal pre-combat instead of the shelling raid.

# 0.4.19

- Abort an active barrage and hand off to the shelling spectator view as soon as the firing fleet comes within 1 km of the target city and the city has a hostile garrison. Only already-launched rounds resolve in the raid; unlaunched rounds stay in BASE BLEED stock. The raid keeps the barrage's firing distance and fire-control multiplier fixed at FIRE, so moving closer during shelling never changes hit odds.

# 0.4.18

- Thin the artillery targeting arrow to a 1 px stroke like native `MISSILE_MARK`.
- Right-clicking while artillery targeting is active cancels the target selection and swallows the click (including the paired short click event) so the fleet is not ordered to move, mirroring native missile-targeting cancel.

# 0.4.17

- Match native `MISSILE_MARK`'s arrow origin exactly: `Vec2_WorldToScreen(fleet+0x150, false, 1.0)` with no high-zoom `1.3` divisor and no fisheye display mapping. v0.4.16's divisor/mapping shifted the origin and changed the arrow angle at max/pre-max zoom.

# 0.4.16

- Fix the artillery targeting arrow pointing away from the cursor: native `MISSILE_MARK` is drawn in `Gui_RenderElementPass` after `ps_main` in raw screen coordinates, so the pre-fisheye arrow tip was barrel-warped relative to the cursor. Hook the post-`ps_main` `MAPMODE_FLEET` flush (`0x14030da75`) and draw the arrow there; its origin is the fisheye-display-mapped fleet anchor so it still meets the range-ring centre, and its tip uses the unwarped cursor position.

# 0.4.15

- Replace the tenths-stepping `EST.HIT` animation with a full numeric re-render: when a new estimate is accepted, the old value is erased in one frame and the new digits type in one character at a time at the card's original typewriter pace.

# 0.4.14

- Shorten the `EST.HIT` shell-adjustment settle delay from 1.5 s to 0.9 s.
- Make accepted `EST.HIT` re-renders gradual: after the deadband check accepts a new estimate, step the displayed tenths toward it in discrete 40 ms ticks (up to 16 steps) instead of jumping straight to the new value.

# 0.4.13

- Thin the strategic-map artillery range circle from a 5 px stroke to a 2 px stroke.

# 0.4.12

- Gate the strategic-map target card's grow/typewriter clock to the two closest zoom levels: selecting a city while zoomed out no longer starts the border build until the player zooms in, and zooming out pauses it.
- Rename the card line to `EST.HIT:<decimal>`. Hold the value while the player is adjusting the shell count, wait 1.5 s after the last wheel/button adjustment, and only update the displayed value when the new estimate differs by a fresh random 1.1–2.4-hit deadband.

# 0.4.11

- Rework the strategic-map artillery target card: the first line now reads `EST.HITS:<decimal>` with the estimated hits for the planned rounds and live firing solution instead of a percentage; grow the white border in five discrete terminal-style steps instead of a smooth ease; type the lines more slowly; draw the `CIV.DMG` icons with the `Midground2` `sign_angry` sad-face animation; and move the card 10 px farther from the city centre.

# 0.4.10

- Add a terminal-style target card beside the selected artillery city on the strategic map. It is shown only at the two closest map zoom levels (`MAP_ZOOM_MODE` 1 and 2), starts as a white border-only empty rectangle that grows from its centre, then reveals `HIT%: N` and `CIV.DMG: <1-2 random skull icons>` one cell at a time in the `vcr_16` terminal font. The `HIT%` number is the rounded any-hit percentage for the planned rounds and live firing solution; a change updates only the numeric field, without regrowing the box, retyping the labels, or rerolling the skulls.

# 0.4.9

- Draw the strategic-map shelling visuals before the map's full-screen `ps_fisheye` pass instead of after it: hook the stage `0x3d` flush at `0x14030d620` and submit into the pre-fisheye target before the original flush. The native white marker and `displayLables` range circles are warped by `ps_fisheye` about the screen centre; matching that pass removes the remaining ring/arrow displacement and pan drift while keeping the CRT `ps_main` pass.

# 0.4.8

- Center the artillery range ring and targeting-arrow origin the way the native range circles in `displayLables` are centered: project the escadra's logical map anchor (`fleet + 0x150`) with `Vec2_WorldToScreen` and the current zoom divisor (`1.3` in high zoom, `1.0` otherwise), without the per-ship map body cache or `Gfx_WorldToScreenShaken` parallax offset. Also project the ring radius with the same divisor so its screen size matches the native projected range circles.

# 0.4.7

- Anchor the artillery range ring and targeting-arrow origin to the game's native `Player_GetAimPoint` screen position. In high zoom this uses the lead per-ship body's cached marker screen position, including the pan-dependent `Gfx_WorldToScreenShaken` parallax offset; outside high zoom it uses the projected logical fleet position. This removes the ring/arrow drift when panning the strategic map.

# 0.4.6

- Change the map speed warning to `СБРОСЬ СКОРОСТЬ` and raise it slightly above the target city.
- Move the strategic-map shelling visuals (range ring, targeting arrow, speed warning, shell dots and impact rings) from the M11 seam to the map renderer's flush immediately before the bloom and `ShaderMapPostProcessing` CRT pass, so the map's post-process affects them.
- Center the artillery range ring on the drawn ship/fleet in every zoom mode instead of using the high-zoom cached aim point; follow the lead per-ship map body whenever the fleet's map body list is present and fall back to the fleet's logical map position when it is empty.

# 0.4.5

- Rename the player-facing shell name from HGBB to **BASE BLEED**: the shelling preview, stock notices and the Ammo Extended preset display names now use BASE BLEED (`ITEM_HGBB` remains the internal item id, so existing saves and stock remain valid).

# 0.4.4

- Add a 100 km/h firing speed limit. Target selection, round selection and FIRE stay available while moving, but a FIRE attempt at 100 km/h or faster is refused without starting a barrage. The map speed comes from `Mark::velocity` (`+0x158`, metres per second; km/h is x 3.6). While the fleet remains at or above the limit, the strategic map shows `СЛИШКОМ БЫСТРО ДЛЯ ОБСТРЕЛА` above the target city using the game's `vcr_16` CP1251 font; the panel also reports `TOO FAST TO SHELL`.
- Remove the stale altitude read-span leftover from the shelling fleet snapshot. The old speed/altitude hold code is gone; no shelling path writes the fleet's speed, route or altitude. The snapshot now validates and reads the speed field directly.

# 0.4.3

- Reuse the game's native alarm-lamp overlay for the КОНТАКТ lamp instead of the
  custom `CCU_LAMP_GLOW` art. The `CCU_LAMP` child now matches `MAPMODE_MISSILE_SW`:
  `alarm` toggled on the ground-FCR contact predicate, `alarmColor` orange
  (`0xffff9900`), zero offset, `alarmSpeed = 0` (steady, no decay) and scale 1.0.
  `Gui_DrawFlashOverlay` draws the game's additive `radar_dot` quad exactly like the
  missile-selection lamps. Removed the custom glow PNG/`Extra.res` block.

# 0.4.2

- The map-fleet contact lamp now scans the campaign's city locations every
  100 ms, independent of the shelling menu and target selection: it glows when
  any city is within 100 km of the selected fleet and inside that fleet's
  ground-mode FCR picture. The lamp no longer requires a city to be selected
  for an artillery strike; pure radio, air mode, sector misses, and cities
  beyond 100 km keep it dark.
- Brighten the reused `Mapmode2.png` orange glow and update an older installed
  `CCU_LAMP_GLOW.png` when the DLL starts.

# 0.4.1

- Light the LED/contact lamp added to `Mapmode2.png` (sheet 3857,3860) on the
  `MAPMODE_FLEET` panel. It glows with an orange glow cropped from the same
  `Mapmode2.png` (`ecm_alarm`) only while the selected preview city is within
  the 100 km shelling range and is scanned by the firing fleet's ground-mode
  FCR. Radar off, air mode, a pure radio set, outside the sector, or a target
  beyond 100 km keeps the lamp dark.
- Install the glow asset as `Media/Tex_Extra/CCU_LAMP_GLOW.png` and append its
  `CCU_LAMP_GLOW` animation block to `Extra.res`; the map overlay builds the
  lamp as a native `MAPMODE_FLEET` child.

# 0.4.0

- CCU now relies on ammo_extended for the HGBB ammo record. The record is defined once in
  `Modloader/config/ammo_extended.json` (`ITEM_HGBB`, calibre 250, 5 gold per shell) and is
  present from process start; CCU no longer creates, grows or rebuilds the ammo table. The
  whole runtime table-append/rebuild path, its native-block emulation and its crash surface
  are gone.
- HGBB stock is the native profile item count: one `ITEM_HGBB` item is one shell. The native
  ammo shop opened by ammo_extended's shelf panel buys and sells exactly what shelling spends,
  so CCU no longer owns an ammo window, slider interception, price swap or trigger-map pool.
- CCU still stocks a city's first visit (12,500 shells, i.e. 50 crates of 250) in the city's
  native item list, before ammo_extended builds its shop, and keeps a name-keyed "already
  stocked" marker so a sold-out city is not refilled. The ammo_extended shop shows the panel
  through `shop_position` / `shop_depth` / `shop_art` from the vendored PR #22.
- If `ITEM_HGBB` is missing from the table (ammo_extended not installed or an old config), CCU
  logs an error, withdraws the profile items to keep the native register valid, and disables
  the offer instead of crashing.
- The HGBB crate shelf, purchase window, register rebuild and profile mirror are gone; the
  native supplies register and ammo_extended's shop are the only sellers.

# 0.3.74

- Full compatibility with ammo_extended's published release (the Rust `Vec` table). Instead of
  skipping the HGBB record on a foreign header, CCU rebuilds the table into a block in the MSVC
  `std::allocator` layout the game's vector code expects: `New` with the 0x1000-byte, 32-byte
  big-block back-pointer, the game's own `CopyAmmoWithClear` to re-create every record with
  game-owned strings, and the mod padding (`+0x04`, `+0xcc`, `+0x184`) restored. `ITEM_HGBB` is
  appended in the same block, the header is published, and the old foreign block is leaked once
  because it is not a block the game can free.
- The native insert path is unchanged when the table is already native. The rebuild only runs when
  the header fails the game's own free-path precondition; the profile item is withdrawn and the
  offer skipped only if the rebuild itself cannot run (unreadable header or no records).
- The rebuild moves the records into the new block, so ammo_extended's shrapnel settings, which it
  keys by record address, stop applying in that session. That only matters when `shrapnel_*` keys
  are present; ballistics, the custom-ammo shop grid, rocket speed and rocket sounds are
  unaffected.

# 0.3.73

- Compatibility with ammo_extended's published release. That build replaces the game's global
  ammo vector with a Rust `Vec` and leaves the capacity word pointing into the old vanilla
  block. The game's `VectorAmmo_GrowInsert` (`0x14019a380`) then reads a raw allocation pointer
  from `begin-8`, does not find one, and calls `_invalid_parameter_noinfo_noreturn` — a silent
  fastfail with no log line, which is what the tester saw on entering supplies.
- CCU now validates the ammo header before appending `ITEM_HGBB`: ordering, the 0x188 record
  stride, the 32-byte big-block alignment and the MSVC allocator back-pointer at `begin-8`,
  which is the same precondition the game's free path asserts. The check runs at every use,
  because `DefineAmmos` can run after the mods load.
- When the header is not native, CCU removes the profile's `ITEM_HGBB` entries so the vanilla
  register — built before `SHOP_BUILD_SEAM` — cannot index past the table, logs the header once,
  and skips the HGBB shop offer for that visit. The crates stay in the profile trigger map, so
  shelling is unaffected and the shop returns once the table can be grown again. Updating
  ammo_extended to a build with PR #24's CVec table restores the offer.

# 0.3.72

- Knob input is native now. Removed the whole `Input_PushEvent` detour, including the knob
  drag and the press/release swallowing. A `GUI_WheelFunc` (`0x140159440`) entry hook handles
  the wheel the same way the vanilla `MAPMODE_MISSILE_TYPE_SELECT` knob does: it matches the
  two CCU knobs, turns the native angle (`wheelDelta * mouseWheel / 10`), plays `switch_on`
  (15.0, pitch 0.7), changes the shelling amount by `wheelDelta` steps, re-applies the knob
  angles and refreshes the counter text, then returns early so the event is swallowed.
- The knobs are now `clickable = 1` and their `ClickFunc` handler swallows the click, so a
  press on a knob cannot start a map drag now that the event interception is gone.
- Diagnostics: a one-shot `CCU: native wheel reached knob N` line proves the native wheel
  dispatch is reaching the child.

# 0.3.71

- Lower the shell icon 5 px from v0.3.70 (10 px above the old seam-drawn point).

# 0.3.70

- Move the shell icon 15 px up inside the counter box.

# 0.3.69

- The v0.3.68 build only bumped the version and changelog; its source change never landed, so it
  behaves exactly like v0.3.67. This build carries the change.
- Counter look restored to the pre-native overlay instead of the generic `dinpro_18_black`:
  - font `radio_20`, the vanilla `MAPMODE_CARGO_GOLD`/`MAPMODE_RP` counter face (19x21 glyph
    cells with the dark readout baked in), tinted white, blend 2;
  - six characters, centre-aligned in the 114x21 box, exactly as before;
  - the `sign_shell_hi` shell icon is back as a native sprite of the counter element: offset
    `+67.25/+8.5` from the counter centre, scale 0.5, tint `0xFFC2B7A5`, which reproduces the
    old seam-drawn screen point `(1481.75, 296.0)`.

# 0.3.67

- Crash fix (C++ `0xe06d7363` / `stringTooLongError`): `CopyString` is
  `assign(dst, src, count)`, not a C-string setter. The counter font-name and text assignments
  passed only two arguments, leaving `count` (`r8`) as garbage; v0.3.66 happened to leave a huge
  value there and the native string threw. Both now go through the game's own
  `EscadraName_AssignFromCStr` (`0x140015390`), which computes `strlen` first.
- Counter text: this is also the real cause of the invisible font. With the broken call the
  font name was written with a zero/garbage length, so `Gui_Draw` had no font. Removed the
  speculative `sprite_unset` backing sprite and the `Body+0x1c0` `meta` write: the type-1
  marker is emitted for every body with opacity > 0 and the ready flag `+0x910`, so no sprite
  or meta change is needed. The one-shot probe now records `meta`, `code`, `stage`, `ready`,
  `opacity`, `computed`, projected screen position, text/font length and sprite count.
- Hover, pressed art and the `switch_press` click sound are unchanged from v0.3.66.

# 0.3.66

- Counter text: added the zero-scale `sprite_unset` backing sprite that v0.3.65 announced but
  did not actually contain, and set the `Body+0x1c0` low flags (`&5`) so
  `Body_UpdateHudMarkers` registers the element for the type-1 draw-virtual pass
  (`Hud_MarkerType1Render`). The low flags are copied from `MAPMODE_MISSILE_TYPE` when it is
  present. A one-shot `CCU: counter probe …` line records the resulting flags, code, stage,
  opacity, text/font lengths and sprite count.
- Button: restored hover art (`button_artillery_on`), pressed art (`button_artillery_check`) and
  the `switch_press` sound on click; art state changes only when the hover/press state changes.
  The `CCU: button click …` / `CCU: shelling menu open=…` probes remain.

# 0.3.65

- Native button click: removed the `OVERLAY_LIVE` gate from the `ClickFunc` handler (it can be
  false at the input moment) and added `CCU: button click …` / `CCU: shelling menu open=…` log
  lines. A click now also swaps the button sprite to `button_artillery_check` for six ticks as
  visual feedback.
- Counter: added a zero-scale `sprite_unset` backing sprite so the marker pass registers and
  transforms the text element; the native `GUI.text` draw should now have a live screen position
  and computed opacity.

# 0.3.64

- The two knobs, the six-digit shell counter and the artillery button are now created as native
  `Gui` children of `MAPMODE_FLEET` at the return of `initializeFleetMapGui?`
  (`0x1401e2300`). The return hook detours the single epilogue at `0x1401e4a7c`
  (`pop r15/r14/r13`), after the panel Link `0x143a13e90` is set. Each child uses the vanilla
  sequence: `New(0xe70)` + `GUI_DefaultConstructor` + parent vtable `+0x50` add +
  `Body_ConfigureGuiShell` + `SetBackground_` (shadow/knob or button art) + `GUI_Load` +
  `resetGuiStrings`, then font/text/flags.
- Layers: button and knobs are stage 2 (panel stage `0x41` -> `0x43`), the counter stage 3
  (`0x44`). The engine now owns their visibility, lighting, shake, depth and lifetime. The
  `Body_UpdateRenderTransform` seam detour, the M11 fallback, the `hgeFont` counter and the
  late tick/ensure path are gone.
- Input: the `ClickFunc` hook handles the native button (`CCU_BTN`); the `Input_PushEvent`
  hook only consumes knob wheel/drag (the knobs are `wheelable=1`). The counter text is copied
  into `GUI.text` (`+0xca8`) only when the shell count changes.
- Confirmed: `Body_ConfigureGuiShell` width/height are caller stack slots `[rsp+0x20]` /
  `[rsp+0x28]` (callee-entry `0x28`/`0x30`); `resetGuiStrings` clears only `mediaHandle` and
  the four backname strings, so text/font are set after it.

# 0.3.63

- The native knobs now land on layer `0x44`: `MAPMODE_FLEET` is stage `0x41` (written at the end
  of `initializeFleetMapGui?`), so `CCU_KNOBS+0x8d8 = 3` puts them one layer above the panel face
  (`SetBackground_` index 2 -> `0x43`) and one below the cursor (`0x45`). v0.3.62's stage 2 was
  the same layer as the face.
- The child build now follows the vanilla order: `SetBackground_` appends the four sprites, then
  `GUI::Load` (vtable `+0x88`) resolves them, then the sprite offsets/scales are written. v0.3.62
  wrote the offsets/scales before `Load`, which can be undone by the media resolution. The
  sprite scale is still `0.5`.
- One-shot log: `CCU: knob probe panel_stage=… child_stage=… sprite0_114=… sprite0_68=… sprite0_128=…`
  on the first successful child build, so the next run can prove the layer and sprite state.

# 0.3.62

- The native map knobs now actually draw. `SetBackground_`'s index argument is written to
  `Sprite+0x114` and added to the body's stage layer; v0.3.61 passed `-1`, which put them on
  layer 5, below the campaign band (`Hud_MarkerRenderLayers` `0x1402fd1a0` starts at layer 6).
  Passing `0` puts them on layer 6, the same first campaign layer as the vanilla
  `MAPMODE_FUEL_HANDLE` / `MAPMODE_MISSILE_TYPE_SELECT` knobs. The child then inherits the
  panel's transform, opacity, `+0x954` lightness and shadow, inside the map post.
- The counter and artillery button are submitted from the first stage loop's
  `Body_UpdateRenderTransform` detour again, inside the map post and before the cursor, so they
  are shaded like the `fleet_panel_04` face and the cursor stays above them. M11 remains the
  fallback for the frames where loop 1 aborts (ESC) or never reaches the cursor; loop 2's cursor
  is above it there. The M11 cursor re-submit was removed: the cursor body's first sprite is at
  `+0x8c0`, not `+0x8b8`, so the old re-submit never drew.
- The prelanding hide now requires the stage-`0x44` `BLACK` cover to be active **and visible**
  (opacity > 0). The cover survives the screen faded at the same stage, so the old stage-only
  test latched the overlay off after returning to the map. A pending swallowed press is cleared
  when the overlay stops drawing.

# 0.3.61

- The two map knobs are native now. They are a `Gui` child of `MAPMODE_FLEET` with the same
  `radio_switch_01(_sh)` sprites and stage 2 as the game's `MAPMODE_FUEL_HANDLE` /
  `MAPMODE_MISSILE_TYPE_SELECT` knobs, so the game draws them with the cockpit, applies the
  map post-process lightness and the event effects, and hides/dims/shakes them with the panel.
  The seam knob draw, its manual tint and the `Body_UpdateRenderTransform` detour are gone.
- The counter and the artillery button stay on M11: the `fleet_panel_04` pixels are a post-post
  composite (`0x14030d9b5`) and no sprite or child of the element is drawn there. M11 is after
  that composite and inside the ESC shade. When the pointer is over the button, the cursor's own
  sprite is re-submitted on top.
- `map_ready()` no longer hides the overlay on `MAP_TARGET_TOOL` (the missile-aiming latch) or on
  `ACTIVE_DIALOG` (a drag-capture element). The overlay stays with the panels during missile
  target selection; the artillery menu refuses to open while a warhead is armed so the two
  targeting modes do not compete.
- The overlay hides on the native landing ship-selection screen (`PRELANDING_TXT` /
  `PRELANDING_OK`, `Landing_BuildPrelandingPanel` `0x1401dbdc0`), and keeps drawing under the ESC
  shade, which dims it like the panels.

# 0.3.60

- Reverted the v0.3.59 M11-only overlay draw. The move fixed the draw-order mismatch on paper, but
  it regressed four visible cases: the knobs lost the map post-process lightness and read at the
  wrong brightness; the overlay vanished when missile target selection started; it stayed visible
  over the landing ship-selection screen; and it vanished under the ESC shade. In all four the
  state (`MAP_TARGET_TOOL`, `ACTIVE_DIALOG`, the landing screen, the shade) is set after the first
  stage loop but before M11, so the stage-loop draw still runs while the M11-only draw is gated off.
  The overlay is back on the `Body_UpdateRenderTransform` stage-loop detour with the M11 fallback.
- The draw-order split (knobs inside the post-process, the fleet-panel counter and button outside
  it) needs a separate pass with in-game checks; see
  `hf_notes/docs/findings/gui-render/04-draw-order-and-symptoms.md`.

# 0.3.58

- Fixed shells vanishing when aimed at the 4th defender in `Missile.seria`:
  `SCR_MISSILE_SpawnDefenders` (`0x1402d45c0`) places slot 3 only 200 units inside the arena edge
  (`2000 - 3 * 600`), so a slanted shell entry point landed outside `lvlLowXLowY..lvlHighXHighY`
  (`0x1403c2bc8` / `0x1403c2bc0`) and was immediately despawned on its first physics tick (in the
  2026-12-09 00:03 raid, all 34 shells aimed at `Gladiator MRL` vanished with 0 HP dealt).
  `spawn_real_shell` now clamps its entry origin inside the live level bounds with a 64-unit margin
  and computes flight time from the actual clamped path length.

# 0.3.57

- Fixed `map_overlay` shading: `floatParam1` (`+0x1c0` on the map HUD shaders) is a lightness
  boost whose neutral value is `0.0`, not `1.0`. Resetting it to `0.0` restores normal panel
  shading while still keeping the overlay from inheriting a previous HUD element's highlight.

# 0.3.56

- Stopped CCU's strategic-map overlay (`map_overlay`) from flickering: `on_body_transform` now
  flushes `D3DEngine` (`0x140083b50`) before and after submitting our sprites and sets both map
  HUD shaders' `floatParam1` (`0x143a13a20` / `0x143a13a30` `+0x1c0`) to `1.0` so we never
  inherit the prior HUD element's `+0x954` fade/lightness; `map_overlay::draw` always clears
  `DRAWN_SINCE_M11` before checking `map_ready()`; and `scan_gui_state` no longer clears
  `COCKPIT_BUILT` on a truncated GUI list scan. `paint_button` also skips `move_gui_rect` when
  a button's position and size have not changed.
- Fixed the shelling range ring and strategic shell launch origin to match `Player_GetAimPoint`
  (`0x1400f4fd0`): zoomed out (`ZOOM_LEVEL != 1`) both centre on the player escadra circle
  (`fleet + 0x150`), and in high zoom (`ZOOM_LEVEL == 1`) both follow the lead `(0, 0)` flagship
  map body (with its cached `+0xa40` screen centre for the ring).
- Shrunk strategic-map shell dots from ~9 px (`[0.5, 2.0, 3.5]` width 2) to a compact ~3.4 px dot
  (`[0.5, 1.2]` width 1).
- Fixed calculated damage on untargeted garrison ships: destroyed parts are now removed
  deepest-first (leaves before parents) and any destroyed structural parent that still owns
  surviving children stays at zero HP without calling `Body_Kill` (preventing `KillAndQueueDead`
  from recursively wiping surviving child modules); `Creature_CalculateStats(ship, 1, 0)`
  (`0x14007fcf0`) now refreshes the ship's derived stats after `commit()`; and untargeted ships
  share one combined `shells_on_ships` roll with the staged defenders instead of taking an
  independent full-barrage roll.
- Improved `Missile.seria` artillery strike visualization: real-shell targeting is now weighted
  random with anti-repeat and a per-ship cooldown (`0.35 s`) instead of greedily focus-firing
  the ship with the most shells left; leftover shells from a destroyed ship fall as cosmetic
  ground/wreck misses instead of dumping onto a single surviving heir; and real-shell spacing
  (`0.12–0.30 s`) and entry scatter (`220` units) are widened so salvos read as an area
  bombardment.

# 0.3.55

- The calculated damage removes the parts it destroys again, so a bombarded ship comes back with
  missing chunks instead of a hull painted red. v0.3.53/0.3.54 wrote the simulated health and left
  zero-HP parts in the record: the 2026-12-08 23:25 raid logged `63/63 part HP written (55 at zero)`
  on a ship whose layout was already correct. The earlier revisions' outcome is restored — surviving
  parts keep their reduced health, and a part that reached zero goes through the native non-explosive
  kill slot (`Body_Kill` → `Node_KillSelf` → `KillAndQueueDead` with the delete flag, which detaches
  it from its master before queueing). The walk writes surviving parts first and stops as soon as the
  ship itself is gone, as the old commit did.
- The calculated-damage log line reports `N parts removed` instead of `N at zero`.

# 0.3.54

- The calculated damage is local again. v0.3.53 positioned the copied parts from each part's raw
  `center_x`/`center_y`, which is the part's own shape centre, so every module of a ship collapsed
  onto one point and one simulated blast damaged the whole hull (27 shells destroyed 58 of 59
  modules in the 2026-12-08 23:19 raid). Parts are positioned again through the body hierarchy
  transform the earlier revisions used (`Body::get_world_pos`, vtable `+0xe8`), which only reads
  body data and therefore works on a campaign record too.
- The calculated-damage log line now carries the copied layout's extent (`layout WxH`) and warns when
  the part positions span less than a unit, so a collapsed layout is visible instead of silent.
- A defender with no module left to aim at and no heir to take its shells now logs the dropped
  shells. In the same raid 55 of 148 resolved shells vanished that way without a line, leaving
  `93/148 real shells spawned` unexplained.

# 0.3.53

- Garrison ships the raid never targets now take damage. The native setup limit leaves part of a
  large garrison out of `Missile.seria`, and the raid aims at only four of the spawned roster, so
  those ships used to come back untouched. After the native return, every campaign garrison ship the
  raid did not target takes the earlier revisions' calculated 180 mm HE damage: the same hit model
  (`shells_on_ships`, capped at 240 shells like the real ones) and the same self-simulated shielded
  blast, resolved against the ship's own part layout and written to its part health. Destroyed parts
  are left in place at zero health instead of going through the native kill path, which queues a
  body on the dead-node list that is only collected in a tactical scene. The garrison's unload
  opt-out is set first, so the damaged record survives.
- New log lines: the per-defender real-shell plan at setup (`shelling defender plan`), and the
  calculated-damage pass after the return (`shelling calculated damage`, one line per ship with its
  hull size, resolved shells, simulated hits, destroyed parts, hull HP lost and written part HP).
- Strategic-map shells are a filled disc instead of an asterisk: three concentric
  `Gfx_DrawCircleClipped` rings whose 2 px stroke is no wider than their own segments, so the
  strokes close into a circle. One wide stroke over a six-segment ring drew radial spokes.

# 0.3.52

- Strategic-map shells are a round filled dot, drawn with the same `Gfx_DrawCircleClipped` primitive
  as the impact rings: a 2 px radius whose stroke (4 px) is wider than the ring's diameter, so the
  segments close into a disc. v0.3.51's dot was still a line quad, not a circle.

# 0.3.51

- Firing starts the moment FIRE is pressed: the barrage's map visualization begins on the click
  instead of after the 4.75 s wind-up prelude. One rangefinding `shell_out_big_far_01..04` round
  plays first, then the turret servo and the crew radio acknowledgement together. After a 1.5 s
  pause the previous sequence resumes (heavy opening report, per-barrel volley, bursts).
- Strategic-map shells are plain dots instead of a tracer with a cross-shaped centre.
- Strategic-map impacts are shockwaves: one ring that expands from the landing point and fades,
  drawn with the same `Gfx_DrawCircleClipped` primitive the game uses for its missile launch radius.
  Only the rounds that had a visible dot leave a ring, so no shockwave appears before the shell it
  belongs to has reached the city.

# 0.3.50

- The shell icon moves 10 px left: centre (1481.75, 296) instead of (1491.75, 296).

# 0.3.49

- The shell icon moves 15 px right: centre (1491.75, 296) instead of (1476.75, 296).
- Its tint is `C2B7A5` at full alpha (`0xffc2b7a5`) instead of `B1A694`.

# 0.3.48

- The shell icon moves 10 px right and 2 px up: centre (1476.75, 296) instead of (1466.75, 298).
- It is tinted `B1A694` at full alpha (`0xffb1a694`), so the white art takes the panel's beige. The
  shared quad's four corner colours are restored after the draw, as for the knobs.

# 0.3.47

- The shell counter's line moves 10 px right: its centre is x 1414.5 instead of 1404.5.
- The shell icon is drawn at half size (6.5x14.5) and 16 px further left: centre (1466.75, 298) instead
  of (1482.75, 298).

# 0.3.46

- The shell counter sits one character width (19 px) further left in the readout box, so the line
  starts against the box's left border; its centre is now x 1404.5 instead of 1423.5.
- A shell icon labels it in the space that leaves free at the right of the box: `Animation
  sign_shell_hi` of `Media/Tex/Midground2.res` (rect 4056,2512,13x29, hotspot 6,14), drawn untinted at
  (1482.75, 298), the middle of panel x 373.5..415 at the box's own y 498. A missing resource only
  costs the icon.

# 0.3.45

- The shell counter is drawn inside the readout box now painted into the lower part of the
  `fleet_panel_04` art. The box's dark interior measures x 255..415, y 477..519 inside the panel's
  461x660 rect, so its centre is (335, 498) there and (1423.5, 298) on screen; the 114x21 line of six
  `radio_20` cells is centred in it, with its top at y 287.5. It was at (1397, 279), under the knobs.

# 0.3.44

- The shelling radius is centred on the fleet as it is drawn, not on its logical position. While a
  fleet is in the air the game draws its ships as per-ship map bodies that
  `MapShipBody_FollowRoute` steers toward the fleet's cell with a rate limit and a 20-unit step clamp,
  so they trail the position at `+0x150`; the ring now takes the first of those bodies
  (escadra `+0x288` list, node `+0x10`, body `+0x50`) and falls back to `+0x150` once the fleet has
  landed and the game has emptied that list. The centre is also projected by the mod rather than
  taken from `Player_GetAimPoint`, whose high-zoom branch returns a tracked sensor contact instead of
  the ship.
- The ring is red only while the target is out of reach. While a city is still being picked that is
  decided by the arrow: white while its tip is inside the ring, red once it reaches outside, compared
  in screen space against the same world radius scaled by the map's zoom multiplier
  (`0x1403c11c4`), which is what `Gfx_DrawCircleClipped` applies. With a city picked it is still the
  firing solution's range.
- The targeting arrow disappears again once a city is picked; v0.3.43 drew it in the preview phase
  too.

# 0.3.43

- Pressing the artillery button now shows the shelling radius around the selected escadra, drawn the
  way the game draws its strategic missile launch radius: one `Gfx_DrawCircleClipped` call centred on
  `Player_GetAimPoint`, zoom-scaled, `style = 3`, `width = 5`, solid, with no clip rect. The ring is
  the game's own missile-radius red (`0xffdd2727`) while no target is in reach and white
  (`0xffffffff`) once the selected city lies inside the range. It shows while the artillery selection
  is open — from the press until firing starts — and not while a barrage is under way.
- The radius is the shelling range itself (`estimate::range_km`, 100 km), so the ring is the distance
  at which the preview stops reporting `OUT OF RANGE`.

# 0.3.42

- The left knob sits 22 px further left, at (1355, 253) instead of (1377, 253). The counter under the
  knobs stays where it was.

# 0.3.41

- The map overlay's two knobs and its panel button are wired to the artillery amount.
- Pressing the panel button again cancels the artillery selection. A press while a barrage is already
  firing for the selected fleet does nothing; aborting stays on ABORT.
- The left knob moves the amount by 100 shells per adjustment, the right knob by 10. One adjustment is
  one mouse-wheel notch over the knob, or each 15 degrees of knob rotation while dragging. The knobs
  only turn the amount while the selection is open; otherwise they turn and tick as before.
- The amount is capped the way the menu's own `-100` / `-10` / `+10` / `+100` buttons cap it: at what
  the selected fleet can fire from the shells in stock. `Menu` now keeps that amount in one field
  instead of a per-phase round count, so the menu buttons, the knobs and the counter read the same
  value; the selection no longer starts at a default of 100 rounds.
- The counter under the knobs drops to 0 when the artillery button is pressed, then shows the amount
  that will be fired, and returns to the currently available shells once firing starts.

# 0.3.40

- The raid no longer hangs in `Missile.seria`. The v0.3.39 state log caught it exactly: a 3000-round
  barrage spawned 54 of its 145 real shells and then froze at `real_left=91` for the rest of the
  session, with `ground_left=0`, `flights=0` and the last landing long settled — so the barrage's end
  condition could never hold and the SCR_MISSILE tick was never told the raid was over.
- The cause was a livelock in the shell hand-off. A defender with no module left to aim at passes its
  remaining shells to another live defender, and the heir was chosen from every live ship — including
  one that had just handed its own shells away for the same reason. Two such defenders pass the same
  shells to each other for ever, so `real_shells_left` never reaches zero.
- `Raid` now carries one `exhausted` flag per defender. A defender with no aim points is marked, is
  never chosen as a target again and can never be an heir, so its shells either reach a defender that
  still has modules or are dropped. When nothing is left to take them the shells are dropped and the
  barrage ends; the log line is now `dropped N shells: no defender is left to take them`.
- The end-condition report of v0.3.39 stays for this build, so a run can confirm the barrage now
  reaches `shelling barrage ended; fading to black` and `shelling raid native return completed`.

# 0.3.39

- Diagnostics for the raid that never leaves `Missile.seria`. The logs show a barrage that schedules
  every round within about 17 s — 24 incoming whistles, the last at 20:47:56 — and then goes silent
  for over a minute while the raid scene keeps rendering, with no `barrage ended; fading to black`
  line. So `barrage_tick` never returns 0 and the SCR_MISSILE tick is never told the raid is over.
- While a raid is live, `tick` now reports its end condition every 2 s of game clock, capped at 120
  lines per raid: the shells still to spawn, the cosmetic rounds left, the flights in the air, the
  last landing and the finish time, plus the spawned and failed shell counts. That says which of the
  four conditions is stuck, or whether the tick stopped being called at all.
- No behaviour change. The successful runs (`v0.3.18`, `v0.3.2`, and every build before `v0.3.3`)
  all reached `shelling raid native return completed`; the failing ones (`v0.3.3`, `v0.3.38`) never
  logged `barrage ended`.

# 0.3.38

- A 6-character shell counter now sits under the two knobs, drawn with the game's own counter font
  `radio_20` — the one `changeMapStateOnClick?` gives `MAPMODE_CARGO_GOLD` (`0x140270857`) and
  `MAPMODE_RP` (`0x1402709a1`), whose 19x21 glyph cells carry their own background. It shows the
  campaign's HGBB shells (`hgbb_stock::available`), not the crates they are stored in, right-aligned
  and space-padded like the game's own gold counter, which starts as `"     0"`. The line is centred
  under the knobs at (1397, 279) and moves with the panel shake.
- The counter draws through the game's own font path: `LoadNameIntoMedia` (`0x1401703e0`) for the
  font, `Font_SetGlyphParam` (`0x14016f0c0`) and `Font_SetColor` (`0x14016f120`) for the style, and
  `Text_DrawRotatedLabel` (`0x14016eb40`) for the string. Both setters write the 256 glyph sprites as
  well as the font's own fields, so the saved scale, blend and colour are restored through them and
  the shared font is never left restyled.
- The panel button now opens the shelling menu, exactly as a click on `ALLY_SHELLING` does: the
  overlay calls `shelling::open_menu()`, which runs the same `on_click` path with the same name and
  button. It stays inert while shelling is disabled, and it does nothing while a barrage from the
  selected fleet is already under way — both are the native button's behaviour.

# 0.3.37

- The overlay is drawn from one pass and one pass only. v0.3.36 logged every call site the cursor
  body is transformed from, and there are at least three: `0x140313101` in
  `VideoTask_RenderMenuScene` — the title/menu renderer, which has none of the map's render state —
  `0x14030d2e7` in `VideoTask_RenderMapScene`'s first stage loop, and `0x14030df33` in its second
  loop, which only runs behind the ESC shade. The overlay took whichever touched the cursor first in
  a frame, so the sprites were sometimes submitted into the menu scene, and sometimes into a pass
  that runs before the game's `MAPMODE_SHADOW` overlay, which then darkened the knobs on top of the
  overlay's own tint.
- The detour now filters on the game's return address and draws only from `0x14030d2e7`, the pass
  that draws the screen-space GUI and the cursor right after it. M11 stays the fallback and now
  reports the last call site it saw, for the first eight renders in which it has to draw.
- The call-site and reused-stamp log lines of v0.3.36 stay; both are capped.

# 0.3.36

- Diagnostics only: no behaviour change. The remaining occasional blink looks like the knob tint or
  the drop shadow not being applied, which is an ordering problem — the overlay lands in whichever
  pass of `VideoTask_RenderMapScene` first touches the cursor body, and the game's own
  `MAPMODE_SHADOW` overlay (`pnl_shadows`, stage `0x3f`, `opacity = 0.75`) darkens it on top of the
  overlay's own tint when that pass runs before stage `0x3f`.
- The detour now carries the game's return address into the callback (in R8, which is volatile and
  therefore free across the call) and logs the call site of every cursor transform, capped at 24
  lines. That says which pass draws the cursor, whether more than one pass touches it, and whether a
  pass after M11 is involved — the three things the next fix depends on.
- `hgeSprite::SetColor` (`0x140172ae0`) was re-read to rule the tint itself out: with `corner = -1` it
  writes only the four corner colours, and `Gfx_QuadSetGeometry` (`0x1401720e0`) writes only
  positions, angle, cos/sin, extents and the scale sign. The overlay's save-and-restore around the
  tint is therefore complete, and the shared `radio_switch_01` quad is left exactly as it was found.

# 0.3.35

- The cursor is above the overlay again. v0.3.34 moved the detour from the entry of
  `Body_UpdateRenderTransform` to the two call sites that look like `VideoTask_RenderMapScene`'s
  screen-space stage loops, `0x14030d2e2` and `0x14030df2e`. Those two loops iterate the HUD marker
  layer tables — `g_pHudMarkerTable`, `0xea600` bytes per layer, counts at `g_nHudMarkerCounts`
  (`0x143a51160 + layer * 4`) — and the cursor body is not in them, so the hook never fired, M11 drew
  the overlay, and the cursor disappeared under the knobs and the button. The detour is back on the
  function's entry, which is the only place guaranteed to run in the pass that draws the cursor.
- The scheduling fix of v0.3.34 is kept: the detour draws on the first call it sees for the cursor in
  a render, and M11 draws only when no draw has happened since the previous M11. Nothing depends on
  the game's frame stamp any more.
- Both log lines of v0.3.34 earned their keep. `map render reused frame stamp` confirmed the blink
  cause, and `map overlay drawn from M11` is what showed the call-site hook was wrong; both stay.

# 0.3.34

- The knobs and the button no longer blink while the map zooms. The overlay used to decide whether
  it had already drawn in a frame by comparing the frame stamp the game passes to
  `Body_UpdateRenderTransform`, and its fallback at M11 compared the same two values — so a render
  whose stamp was not new drew nothing at all, from either seam. The stamp is one int the map scene
  takes once per render, from the HGE vtable `+0x108` at `0x14030b8cf`, and reuses for every pass,
  so zooming could leave the overlay switched off for a whole render.
- The overlay now owns its scheduling: the stage-loop callback draws whenever it sees the cursor
  body, and M11 draws only when no draw has happened since the previous M11. A repeated stamp is
  reported once in the log, as is a render in which M11 had to draw the overlay itself.
- The detour moved from the entry of `Body_UpdateRenderTransform` (`0x14004dd50`) to the two calls
  the map scene's screen-space stage loops make to it, `0x14030d2e2` and `0x14030df2e`. Each is
  detoured in place: the callback runs with the call's own arguments, then the game's call is made
  and execution resumes after it. The function is called from seven places in that one scene — the
  two stage loops, the prebloom/outline loop (`0x14030ba36`), two HUD marker loops (`0x14030c0c7`,
  `0x14030c48d`) and, once `ZOOM_LEVEL > 3`, `Map_RenderSkyLayers` (`0x1402fbdb0`) and
  `Hud_MarkerRenderLayers` (`0x1402fd1a0`) — so a detour on the entry could submit the overlay into
  whichever pass touched the cursor body first, and then suppress the draw that mattered.
- The GUI list scan moved into the draw itself, so it runs once per map render instead of once per
  frame stamp.

# 0.3.33

- The button is its own sprite again, and its states are an art swap like the game's. The overlay
  draws `button_artillery` at rest, `button_artillery_on` while the pointer is over it and
  `button_artillery_check` while the press is held and for six frames after a click. All three are
  `Animation`s of one sheet in `Media/Tex_Extra` (`button_artillery.png`, 258x41, hotspot 43,20), so
  no pixel of the button can move between states — the mechanism `!ClickFunc` uses on vanilla map
  buttons, where every family ships a base, an `_on` and a `_check` art of one rect and hotspot.
- `hf_dev_tools/ccu_button_artillery_states.py` generates the two states from the base art: it
  measures the inner shadow of the vanilla `button_std` / `button_std_on` / `button_std_check` trio
  and applies each profile to the button's inner panel (art x 9..74, y 10..31), copying every other
  pixel byte for byte. Against the installed art the `_check` state changes 1004 pixels and `_on`
  698, all inside that rectangle.
- The panel-variant swap of v0.3.31 / v0.3.32 is gone: `install_media`, the `MAPMODE_FLEET` sprite
  scan and `Gui_SetSpriteAnimation` are removed, and with them the stale-art guard that disabled the
  pressed look on every launch. The mod installs no art of its own any more; the button sheet and its
  three `Animation` blocks live in `Media/Tex_Extra`.
- The hit box is the whole 86x41 art, and the button sits where it used to be painted: art top-left at
  screen (1249.5, 260), centre (1292.5, 280.5). Clicks over the rectangle are only swallowed while the
  art actually resolved, so a missing sheet leaves the map clickable there.

# 0.3.32

- The pressed look works again. v0.3.31 never swapped the panel art: `install_media` looks for the
  `Animation fleet_panel_04` block in `Media/Tex/Mapmode2.res` to check the pressed variant against
  the live art, and it matched the header with its line break — but the shipped `.res` files use
  **CRLF**, so the block was never found, the art was declared stale and the pressed look was turned
  off on every launch. The header is now matched without its line break and the block is accepted
  only when the next non-space byte is the opening brace, which also keeps `fleet_panel_04_eng` from
  matching. The rect and hotspot the guard expects were correct all along (`3445,3411,461,660` /
  `230,330`).

# 0.3.31

- The pressed look is the game's own **art swap**, and the mod draws nothing over the button.
  `!ClickFunc` presses a vanilla map button with `genericPressButton(element, "<art>_check", 0, 0)`,
  which is `Gui_SetSpriteAnimation` (`0x140052a10`) on the element's sprite 0, and in every vanilla
  pair the frame is pixel-identical and only the inner panel changes. The button is painted into the
  `fleet_panel_04` art, so there is no per-button sprite to swap; the swap is applied one level up.
  A pressed variant of the whole panel — identical to `fleet_panel_04` outside the button's 67x25
  inner panel — is swapped onto sprite 3 of `MAPMODE_FLEET` while the press is held and for six
  frames after a click, and the original art is put back afterwards. The game draws the panel
  itself, so its `MAPMODE_SHADOW` darkening, the panel shake and the ESC shade apply to the pressed
  art exactly as they do to the base art.
- The pressed art is `Media/Tex_Extra/CCU_FLEET_PANEL_04_PRESSED.png`, installed at startup together
  with its `Animation CCU_FLEET_PANEL_04_PRESSED` block in `Media/Tex_Extra/Extra.res`, the same way
  the HGBB shop icon is installed. It is generated from the live `Mapmode2.png` by
  `hf_dev_tools/ccu_fleet_panel_pressed.py`, which measures the inner shadow of the vanilla
  `button_std` / `button_std_check` pair and applies the same profile to the button's inner panel.
  The registry only knows it from the next launch, so the swap resolves the name first and leaves
  the panel alone when the art is missing.
- `install_media` compares the live `Animation fleet_panel_04` rect and hotspot with the ones the
  pressed art was generated from and turns the pressed look off with a log line when the panel art
  has been re-exported, because a stale pressed copy would change the whole panel on press. The
  script has to be re-run then.
- The swap is restricted to the exact name `fleet_panel_04`. With `coreLanguage == 2` the game
  appends `_eng` and loads `fleet_panel_04_eng` from `Media/Tex/Mapmode6.res` (rect
  3152,3431,461,660), whose art has no button painted into it.
- The pressed art is put back when the overlay stops drawing. `map_ready()` goes false as soon as a
  dialogue, the detach screen or the target tool opens, while the cockpit is still on screen, and
  while the ESC menu is up the overlay swallows nothing, so a press recorded before it must not
  leave the panel swapped.

# 0.3.30

- The pressed look now matches what the game does to its own baked-in buttons: **only the inner panel
  is shaded**, the frame is left alone. `!ClickFunc` swaps sprite 0's art to the family's `_check`
  art — `button_red` to `button_red_check` for `MAPMODE_RADAR_SHORT` / `MAPMODE_RADAR_CONT` — and in
  that pair the frame is identical and only the inner panel drops into recess. The overlay draws the
  same thing over the painted button: a translucent black quad over the 67x25 inner panel
  (`0xa0000000`) plus a darker 3 px band along its top and left edges (`0xe0000000`), which is where
  the `_check` arts carry their inner shadow. Nothing is drawn over the button's frame.

# 0.3.29

- The pressed look is a real shadow and can no longer turn white. The overlay now stretches the solid
  `white16` sprite (`Media/Tex/Midground1.res`, rect 2616,4070,16x16, hotspot 8,8) over the button's
  inner panel and tints it translucent black (`0x80000000`), so the panel keeps showing through,
  darkened. The sprite's blend value gets `& 2` (ordinary alpha) for the draw and is restored
  afterwards, along with its corner colours; a quad without that flag can only add light.
- The `Distortion` state-mesh path is gone. It was never verified: `Media_FindByNameAndApply`
  (`0x140170270`) is `CopyNameIntoMedia_(media, 0xb, name)` followed by the found object's vtable
  `+0x8`, and what that returns for a `Distortion` was never checked, so the pointer written into the
  scratch body at `+0xb78` was not known to be a `TextGrid`. The white overlay came from that path,
  not from the cell choice.

# 0.3.28

- The pressed look is a shadow, not a highlight. The overlay now lays the `gui_std` `Distortion`
  (Media/Dst/distortion.png, cell 1,1,32,32, mesh 4x4 — light frame, **dark grey interior**) over
  the button's inner panel while it is held and for six frames after a click. v0.3.25 to v0.3.27
  used `gui_std_click`, whose cell is the same frame with a *light grey* fill, which turned the
  painted-in button white.

# 0.3.27

- The overlay no longer draws the button. It is now painted into the `fleet_panel_04` art of
  `Media/Tex/Mapmode2.png` (rect 3445,3411,461x660), which the game draws itself as a sprite of
  `MAPMODE_FLEET` — the way it bakes its own static buttons into that panel. `detachment_button_plain`
  is no longer resolved or drawn, and nothing in `Media/Tex/*.res` had to change for this.
- The hit box and the pressed mesh moved onto the painted button's inner panel: `Mapmode2`
  x 3615..3681 and y 3881..3905, which is 67x25. On screen that is x 1258.5..1324.5 and y 270..294
  of the 1920x1080 frame — `MAPMODE_FLEET` sits at (1505.5, 540) and its `fleet_panel_04` sprite at
  (-187, -410) from it, with the art's hotspot at 230,330. The `gui_std_click` mesh now covers
  exactly that 67x25 rectangle, so the pressed look and the clickable area are the same box.

# 0.3.26

- `detachment_button_plain` follows the re-exported art: it is now rect `3991,474,92,43` with
  hotspot `46,21` in `Media/Tex/Mapmode6.res` (was `4003,464,80,53` / `40,26`). Nothing else in
  `Mapmode6.png` moved — every declared rect still covers its art and no opaque pixel falls outside
  one. The hit box follows the new size, and the `gui_std_click` mesh now covers the new inner
  panel, measured from the art as x 9..81 and y 10..34 of the 92x43 rect (73x25, centred one pixel
  left of and one pixel below the art's centre).
- `Media/Tex/Mapmode6.res` in the test install was updated to match; the previous file is kept as
  `Mapmode6.res.bak_pre-92x43-button`.

# 0.3.25

- The pressed look is the game's own state mesh again, this time over the right rectangle.
  `detachment_button_plain` has no pressed art of its own, and neither does a native card: the
  pressed look is the `gui_std_click` `Distortion` (Media/Dst/distortion.png, cell 34,1,32,32,
  mesh 4x4) stretched over the *element's* rectangle by `TextGrid_LayoutProjected`
  (`0x140168410`). A native `MAPMODE_MISSION_SHIP_CANVAS` is 75x50 under a 96x85 plate, so the grey
  fill covers only the inner area. The overlay lays the same mesh over this button's inner panel,
  measured from the art as x 9..67 and y 10..42 of its 80x53 rect (60x34, centred 2 px left of the
  art's centre).
- The `button_03_check` frame overlay is gone. It is 80x54 with hotspot 40,27 against this art's
  80x53 with hotspot 40,26, so overlaying it moved the frame by a pixel and read as the button
  shifting rather than being pressed.

# 0.3.24

- A press no longer makes the button disappear. `button_03_check` is a **frame with a transparent
  interior** (71% opaque, centre alpha 0): on a native card it is drawn over the
  `detachment_button` plate, which shows through it. v0.3.23 replaced `detachment_button_plain`
  with it, and because that art has the panel filled (98% opaque) the swap dropped the panel and
  left a hole. The check art is now drawn **on top of** the button while the press is held and for
  six frames after a click, so the button stays visible and its frame recesses.

# 0.3.23

- The button now uses the new `detachment_button_plain` art from `Media/Tex/Mapmode6.res`
  (rect 4003,464,80x53, hotspot 40,26) in place of the `detachment_button` plate, so the `МОРАЛЬ`
  label is gone. The art is the normal state of the `button_03` frame family — the same frame as
  `button_03_on` with the inner panel filled — so its pressed art is `button_03_check`
  (Static1 4011,3766,80x54), which the overlay swaps in while the press is held and for six frames
  after a click. The `button_03_on` frame that used to sit on top of the plate is no longer drawn,
  and the hit box follows the new size (80x53).
- `Media/Tex/Mapmode6.res` in the test install gained the `Animation detachment_button_plain` block
  for the art added to `Mapmode6.png`; the previous file is kept as `Mapmode6.res.bak_pre-plain-button`.

# 0.3.22

- The ESC shade now dims the overlay, because the overlay is drawn on the correct side of it.
  `VideoTask_RenderMapScene` (`0x14030a6b0`) runs its stage loop, then M11 (`0x14030dae4`), then a
  full-frame **screen-shade post-process** (`0x14030db31`), then a second stage loop. While the quit
  menu is open the first loop **aborts at `QUIT_BLACK`** (`0x14030d2cf`), before it reaches
  `Body_UpdateRenderTransform`, so the overlay's detour only ever fired in the second loop — after
  the shade. Every earlier attempt was therefore on the wrong side: hiding, drawing from the shade's
  own transform (which also only fires in the second loop) and tinting by the element's opacity
  (which models only the black polygon, not the shader).
  The overlay now mirrors the game's own abort predicate (`0x14030d299` to `0x14030d2cf`: animated
  shade amount `0x143a11968` non-zero, a live `CODE_GUI` element that is still active in the shade
  `Link`, named `QUIT_BLACK`) and, while it holds, draws from M11 — between the two loops and before
  the pass — instead of from the cursor detour. The game's own post-process dims the sprites, and
  the cursor, drawn in the second loop, still lands on top. No tint of our own is applied any more,
  and clicks are not swallowed while the menu is open.

# 0.3.21

- The shake is no longer computed at all: it is read off a panel the game already moved.
  `Gui_ApplyMapModePanelShake` moves each panel with `setXposYpos(panel, base + vector * factor)`,
  where `base` is the panel's stored position at `+0x488` / `+0x48c` and `setXposYpos`
  (`0x1400520b0`) writes the result to `+0x128` / `+0x12c`. The overlay takes
  `position - base` of `MAPMODE_INSTRUMENTS`, one of the panels the game offsets by `vector * 0.5`,
  so it follows the panels exactly whatever the game did this frame — no globals, no smoothing
  factor, no state of our own, and no assumption about how many times the vector stepped. Both
  earlier approaches computed a vector of their own (one integrated, one reconstructed from the
  stored cache) and drifted against the panels whenever the map moved.

# 0.3.20

- The ESC dimming no longer depends on finding the quit menu in the GUI list. `Gui_BuildQuitMenu`
  publishes its `QUIT_BLACK` shade through a `Link` at `0x143a159a8` (`SetLink` at `0x1401ece76`)
  and stores its opacity at `+0x8f8` (`0x1401ecdb0`, 0.3). The overlay reads the shade from that link,
  checks that the element really is `QUIT_BLACK`, and multiplies its own sprites by `1 - opacity`
  every frame, so it follows the shade's animation instead of a fixed 0.7. The list scan that
  v0.3.16-v0.3.19 used never saw the quit menu, which is why nothing was tinted.

# 0.3.19

- The shake no longer jitters against the panels when the map moves. The overlay used to integrate
  its own copy of the cached shake vector once per draw, so whenever it was submitted twice in a
  frame the vector stepped twice and the knobs and the button drifted against the cockpit panels.
  It now reads the game's own cached vector (`0x143a2c5e8` / `0x143a2c5ec`, written by
  `Gui_ApplyMapModePanelShake`) and recovers the delta the game applied with
  `delta = (target - cached_after) / 0.9`, which is exact because the game stores
  `cached += delta * 0.1` after applying it. Nothing is integrated, so the value is the same however
  many times the overlay draws in a frame.
- The ESC menu now dims the overlay instead of relying on the draw order. `QUIT_BLACK` is a black
  quad at `opacity = 0.3`, so the overlay multiplies its own sprites by 0.7 (`0xffb3b3b3`, and
  `KNOB_TINT` scaled the same way) while any `QUIT_` element exists, and restores each quad's corner
  colours afterwards. The click swallowing stays off while the menu is open.

# 0.3.18

- The pressed look now uses the art of the button's own family, so nothing changes size. The
  technique is the native one — a sprite swap through `Gui_SetSpriteAnimation` (`0x140052a10`) — and
  the reference is the mission panel's ship card, which is built from the same plate:
  `setMissionBackground?` creates the canvas with `detachment_button` plus a `button_03_on` frame,
  and `Sound_UpdateRadioBandNoises` at `0x14013ea08` points that frame sprite at `button_03_check`
  for the pressed state. `button_03_on` (Static2 3,4038,80x54) and `button_03_check`
  (Static1 4011,3766,80x54) share their rect and hotspot, so the swap only turns the frame's
  interior from transparent to dark and recessed.
  The overlay now draws the plate with the `button_03_on` frame at all times and swaps the frame
  art to `button_03_check` while the press is held and for six frames after a click.
- `button_std_check` is gone: it belongs to the 54x54 `button_std` family that
  `!ClickFunc`'s `MAPMODE_INTERCOM` branch uses, which is why the button appeared to be replaced by
  a smaller one.

# 0.3.17

- The button's pressed look is the map panel's own: a sprite swap, not a tint and not a mesh.
  `!ClickFunc`'s `MAPMODE_INTERCOM` branch (`0x140134d30`) calls
  `genericPressButton(element, "button_std_check", 0, 0)`, which is `Gui_SetSpriteAnimation`
  (`0x140052a10`) pointing sprite 0 at `button_std_check` (Static2 rect 4018,928,54x54).
  `button_std` and `button_std_check` are the same button with the inner panel raised and sunk, so
  that swap *is* the pressed look. The overlay now draws `button_std_check` in place of the plate
  while the press is held and for six frames after a click. The `gui_std_click` mesh and the
  scratch body that laid it out are gone: `MAPMODE_INTERCOM` never sets `backnameUse`, so that mesh
  was never the pressed look of these buttons.
- The overlay is drawn under the ESC menu's shade instead of hiding. `Gui_BuildQuitMenu`
  (`0x1401ecb10`) builds `QUIT_BLACK` at stage `0x45` with `opacity = 0.3`; the overlay is now
  submitted from that element's own `Body_UpdateRenderTransform`, immediately before the shade is
  drawn, so the knobs and the button dim with the rest of the map. While the menu is open nothing is
  drawn from the cursor body and nothing is drawn from M11, and the click swallowing stays off.

# 0.3.16

- The button's pressed look is the game's own. `setMissionBackground?` (`0x1402743b0`) gives
  `MAPMODE_MISSION_SHIP_CANVAS` the `gui_std` / `gui_std_focus` / `gui_std_click` state names and a
  **75 x 50** rectangle (`0x140354850` = 75.0, `0x140352824` = 50.0), smaller than the 96x85 plate,
  and the pressed state is the `gui_std_click` mesh laid over that rectangle by
  `TextGrid_LayoutProjected` (`0x140168410`). The overlay now calls that same function with a
  scratch body carrying the same rectangle and its own centre, so the mesh, its nine-slice cell
  layout and its tint are the game's. The `button_03_on` frame is gone: it is part of the card's
  base art, not a pressed state, which is why it read as a frame pushed out of the plate.
- The knob sound is the native one. `variousRadioIRSTPanels?` (`0x140159440`) plays
  `playSFXSound_(0xb, "switch_on", Level_m_world, 15.0, pitch)` for every knob turn, with pitch 0.7
  for the map-mode knobs (`0x14015a5b5`), 1.0 for the radio signal knob and 1.2 for the band knob.
  The overlay played `switch_metal` at volume 40, which is the map-instrument sound from
  `Sound_UpdateMapInstruments` and far too loud. It now plays `switch_on` at 15.0 / 0.7, once per
  wheel event and once per detent while dragging.
- The overlay no longer draws, and no longer swallows input, while the ESC menu is open.
  `Gui_BuildQuitMenu` (`0x1401ecb10`) builds a `QUIT_BLACK` shade at stage `0x45` with
  `opacity = 0.3` plus the `QUIT_*` buttons; the overlay is submitted after every stage, so it sat
  above that shade and stayed fully lit. Any element whose identifier starts with `QUIT_` now
  suppresses it.

# 0.3.15

- The knobs and the button now swallow what they consume. A detour on `HGE_Impl::Input_PushEvent`
  (`0x140173910`) — the one function every mouse event passes through before
  `SomethingInputTask` (`0x14018dbf0`) drains the queue — rewrites the event type to 0 for the
  left-button press that starts on a knob or the button, for the release that ends it, and for the
  wheel while it is over a knob. The game therefore never starts a map click, a map drag or a zoom
  from them. `Input_PushEvent` itself still runs, so the engine's key state and mouse capture are
  untouched.
- The overlay's input is now driven by those events instead of by polling. The press, its release
  and the wheel notches are recorded in the callback; the turning, the click sound and the pressed
  look still happen on the render thread. This also removes the dependence on the input-device
  record, whose left-button latch is at `device + 0xa9`, not `+ 0xa8`: the game stores the latch at
  `(key != 1) + 0xa8`, and the raw-input handler passes `key == 1` for the left button (2 right,
  4 middle, 5 and 6 the extra buttons).
- The pressed look is the vanilla one. Instead of tinting the whole 96x85 plate, the overlay draws
  `button_03_on` (Static2, rect 3,4038,80x54, hotspot 40,27) on top of it while the press is held
  and for six frames after a click — the same art the mission panel's ship card switches its second
  sprite to on a click (`handleRadioPanelSounds_` at `0x140159095`,
  `Gui_ApplyMissionShipMapMode` `0x1401bc500`). The darkening and the 2 px push are gone.

# 0.3.14

- Fixed the input-device addressing, which is why the button never clicked and the knobs spun on
  their own. `0x1439e9388` holds a **pointer** to the first 0xf0-byte device record (the vector's
  begin; `0x1439e9390` is its end), and v0.3.13 read the latch and the wheel at
  `0x1439e9388 + 0xa8` / `+ 0x90`, i.e. off the global itself instead of the record. The wheel read
  was therefore garbage on every frame, and the latch byte was whatever unrelated global lives
  there, so "the left button is held" was stuck and every pointer movement over a knob turned it.
  Both are now read from the record the pointer points at.
- The button now looks pressed: while the press that started on it is held, and for six frames
  after a click, it is drawn with a darker tint and pushed 2 px into the panel. The tint is applied
  through `hgeSprite::SetColor` and the quad's own corner colours are restored afterwards, exactly
  as for the knob.
- The `GetAsyncKeyState` fallback no longer requires the game window to be the foreground window.
  That gate is what kept the earlier builds from ever seeing a press.

# 0.3.13

- The knobs now turn the way the native panels do: the mouse wheel over a knob adds
  `wheel * mouseWheel / 10.0` to its rotation, the same expression `variousRadioIRSTPanels_`
  (`0x140159440`) applies to `MAPMODE_FUEL_HANDLE`, and a press-and-drag turns it by the pointer
  movement. Both wrap the angle like the game does.
- The button now clicks audibly: a press that starts and ends inside it plays the game's own
  `switch_press` through `SX::play` (`0x1402e30e0`), the exact call the vanilla GUI buttons use.
- Every knob detent crossed plays the map instruments' `switch_metal` tick.
- The left-button state now comes from the game's own latch at `mouse device + 0xa8`, which
  `HIDS_SetActive` (`0x14018d760`) sets and clears from the HGE button events.
  `GetAsyncKeyState` remains as a fallback for the case where an active GUI element swallows the
  button-down event. The previous build only polled `GetAsyncKeyState` behind a foreground-window
  test, which is why nothing reacted.

# 0.3.12

- The knob tint is brighter again: `0xff666666` -> `0xff999999` (0.400 -> 0.600 of the atlas art).

# 0.3.11

- The two knobs turn: dragging one rotates it towards the pointer, and it keeps its angle. The
  button is clickable: a press that starts and ends inside it is reported in the log. Neither
  changes anything in the game — the press still reaches the map underneath and no state is
  written back.
- The pointer is the game's own cursor body position (`+0x128` / `+0x12c`, centre-origin) plus the
  screen half extents, so it is in the same virtual 1920x1080 frame the overlay draws in. The
  button state is `GetAsyncKeyState(VK_LBUTTON)`, read only while the game window has the focus.

# 0.3.10

- The knob tint is brighter: `0xff4d4d4d` -> `0xff666666` (0.302 -> 0.400 of the atlas art).

# 0.3.9

- The map overlay no longer covers the mouse cursor. The cursor is a GUI body at `stage = 0x45`,
  the last stage `VideoTask_RenderMapScene` draws before its clean screen-space seam, so anything
  submitted from that seam landed on top of it. The overlay is now drawn from a detour on
  `Body_UpdateRenderTransform` (`0x14004dd50`) immediately before the cursor body is drawn, and
  the seam keeps drawing it only on frames without a cursor.
- Added `detachment_button` from `Media/Tex/Mapmode6.res` at screen pixel (1303, 279) at its own
  size, next to the two knobs. It follows the same panel shake and is drawn untinted.
- `map_knobs.rs` is now `map_overlay.rs`.

# 0.3.8

- Fixed the knobs vanishing from the strategic map. The v0.3.7 cockpit gate compared names with
  `gui::cstr_is`, which reads the native identifier's inline bytes and is only correct for the
  inline form of that string. `MAPMODE_INSTRUMENTS` is 19 characters, so its identifier is
  heap-backed and `Gui::identifier` holds a pointer; the comparison read pointer bytes and never
  matched. The gate now reads the identifier the way the game does — data at `+0x00`, length at
  `+0x10`, capacity at `+0x18`, heap when capacity exceeds 15 — and accepts either
  `MAPMODE_INSTRUMENTS` or `MAPMODE_FLEET`.

# 0.3.7

- The knobs are gone from the intro. The map renderer's M11 seam already runs behind the intro
  logos and the title, so the flag gate was not enough; the knobs now also require the
  strategic-map cockpit GUI (`MAPMODE_INSTRUMENTS`) to exist in the element list, which only
  happens once `initializeFleetMapGui_` has built the map screen.
- The knob tint is a little brighter: `0xff404040` -> `0xff4d4d4d`.

# 0.3.6

- The two strategic-map knobs no longer appear in the intro or in any other dialogue scene
  rendered over the map: they are drawn only while the strategic map itself is up and
  interactive, the same gate the SHELLING button uses.
- The knobs now move with the map-mode panels when the map zooms or pans. They reproduce
  `Gui_ApplyMapModePanelShake` (`0x1402641f0`) from the same globals and use its factor of
  `0.5`, the one it applies to `MAPMODE_FLEET`, `MAPMODE_INSTRUMENTS`, `MAPMODE_WIRES`,
  `MAPMODE_CARGO_PANEL` and `MAPMODE_CARGO_OVER`.
- The knobs are tinted darker so they sit at the brightness the game gives its own knobs. A
  sprite drawn from the map seam lands after every stage 60..70 layer, so it escapes
  `MAPMODE_SHADOW` (`pnl_shadows`, `Mapmode5`, stage 0x3f, `opacity = 0.75`), the black overlay
  whose alpha is 0.97 across the top of these knobs. The tint is a uniform stand-in for that
  darkening and is a single constant in `map_knobs.rs`.

# 0.3.5

- The two strategic-map knobs are now half size (1/2 of the resource's 80x82 rect) instead of
  quarter size, and each one carries the game's own drop shadow: `radio_switch_01_sh` is drawn
  underneath `radio_switch_01` with the same +5/+10 offset the game uses for
  `MAPMODE_FUEL_HANDLE` and `MAPMODE_MISSILE_TYPE_SELECT`, scaled with the knob.

# 0.3.4

- Two quarter-size copies of the stock `radio_switch_01` knob (`Media/Tex/Mapmode3.res`)
  are now drawn over the strategic map's cockpit panels, at 1/4 of the resource's 80x82
  size, centred on screen pixels (1377, 253) and (1417, 253) of the 1920x1080 frame.
  They belong to the map screen itself: they are drawn on every strategic map frame,
  whether or not the shelling menu is open.

# 0.3.3

- Shelling now uses the firing fleet's ground radar picture. When the fleet's radar is on,
  ground mode is set, and the target city lies inside the FCR tracking range (and inside the
  selected sector when sector mode is active), each shell's hit chance is multiplied by 1.25.
  The preview and the tactical raid use the same multiplier.

# 0.3.2

- Real shells now fly at the engine's actual projectile speed limit. Box2D clamps
  every body to 2.0 m per 0.02 s step, i.e. 2000 world units/s, so the previous
  aims above that were silently capped and the shells arrived about 1.5x later
  than the cosmetic tracers. Both now descend at that ceiling, so one barrage has
  one speed.
- The raid camera zooms in a little more (sky headroom 1400 -> 800, zoom cap
  0.85 -> 1.15). There is less sky to cross, which makes the shells quicker while
  keeping them off screen and keeping the defenders in frame.

# 0.3.1

- Real shells now enter from just above the framed viewport, on the same line as
  the cosmetic tracers, and take the same 0.6 s to come down, so real and fake
  rounds of one salvo read as one battery. Their launch speed is several times
  the vanilla muzzle speed to cover the frame in that time.
- Real shells are spaced apart: 0.05 s to 0.22 s between two of them, tightening
  as the barrage resolves more shells, and each entry point is scattered sideways
  so two shells never share a path.

# 0.3.0

- Shelling range is now a flat 100 km. Altitude no longer extends it.
- New hit model: one shell's chance of landing on a ship is proportional to the ship's
  size in metres and inversely proportional to the firing distance in kilometres,
  `min(1, 0.02 * size_m / distance_km)`. A 120 m hull takes about 2.4 shells per 100
  rounds at 100 km, 4.8 at 50 km and 24 at 10 km. The map preview keeps a generic
  estimate for a 120 m reference hull and says so; the raid resolves the real count
  per ship from the defenders' own hull sizes. The coefficient is a proposal and is
  meant to be tuned.
- Shelling damage is now applied by the game. The raid spawns the resolved shells as
  real 180 mm HE shells aimed at live modules of the defenders, and the stock
  collision, detonation and blast rules do the damage while the player watches it.
  The self-simulated HE damage, the cosmetic hull-impact replay and the blackout
  hand-off that wrote final part HP are gone; cosmetic ground misses remain.
- The garrison's assembled ship records are now preserved from the start of the raid,
  because real damage lands during it.

# 0.2.94

- Cities that already carry HGBB stock get the name-keyed marker on entry, so
  selling a city out and returning no longer restocks it after the key change.

# 0.2.93

- Fixed the crash on entering the supplies room with a saved HGBB item. The
  vanilla ammo register is built before CCU's `supplyRoom` seam, so a profile
  carrying `ITEM_HGBB` indexed an ammo record that did not exist in this
  session; `Gui_BuildAmmoPurchasePanel` then copied a garbage string length and
  `CopyString` threw an unhandled `std::length_error`. The record is now created
  at `supplyRoom` entry, before the register.
- Fixed per-city HGBB stock collapsing to one city. The stock marker was keyed
  by the level seria name at `Location + 0x288`, which is
  `City_generated.seria` for every generated city, so only the first visited
  city was ever stocked. It is keyed by the city's `Node::name` again.

# 0.2.92

- Raised the terminal objective-text nudge from 20 to 23 GUI units.

# 0.2.91

- The terminal objective list (`TERMINAL_SCORES`, whose heading is
  `TERMINAL_TARKHANS`) is nudged 20 GUI units down so the cockpit HUD no
  longer covers "ВСТРЕТИТЬСЯ С ТАРХАНАМИ:". The nudge is idempotent and
  reapplied whenever the terminal rebuilds the element.

# 0.2.75

# 0.2.90

- The purchase window no longer doubles the owned crates. It lent the owned
  crates to the profile on top of the register mirror, so its start value was
  twice the real amount; it now relies on the mirror alone.
- The window's maximum is the city's stock plus the owned crates, as in
  vanilla. The temporary stock added around the window build doubled the city's
  side of that maximum and let the slider ask for more than the city holds.
- HGBB now appears in the ammo register on the first room entry. `supplyRoom`
  builds the register before this mod's hook runs, so the register is destroyed
  by name prefix and built again once the profile items are current.

# 0.2.89

- Fixed purchases adding crates to the city instead of taking them. Both item
  list editors add a *signed* amount, so a purchase must pass a negative amount;
  the positive amount made every order fail with AVAILABLE QUANTITY CHANGED and
  inflated the city's stock by the attempted quantity each time. The sale path
  already passed a positive amount and was correct.

# 0.2.88

- Fixed the shop reading zero crates: the native `Ship_GetAmmoCount`,
  `FindAmmoIndex` and `Location_ChangeAmmoCountByName` calls were given a
  `&str` pointer, which is not NUL-terminated, so the record was never found.
  The city was never stocked and the shelf read SOLD OUT. The name is now a
  `&CStr`.
- The per-city marker is keyed by the city's saved level seria name at
  `CURRENT_LOCATION + 0x288`. `CURRENT_LOCATION` is a `Location`, not a `Node`,
  so the earlier key read unrelated bytes and was never stable.
- A profile whose trigger map has never been written is treated as holding no
  value instead of failing the quote, and inserting a trigger no longer
  depends on our bucket validation.
- Purchases and sales take the applied amount from the city's own item list.
  `AddAmmoToLocation` and `Location_ChangeAmmoCountByName` report a delta
  clamped to the crates the city already had, and 0 when they create the item,
  so requiring the reported value to match blocked every sale to a city with
  fewer crates than were sold.
- Clicking the shelf with no stock now keeps the real reason on the label
  (SOLD OUT, NOT ENOUGH GOLD, HGBB STOCK FULL) instead of SHOP UNAVAILABLE.

# 0.2.87

- Temporary: a city is stocked with 50 HGBB crates instead of 100 the first
  time it is visited. Cities already stocked in an existing save keep what they
  have, because the "already stocked" marker is unchanged.

# 0.2.86

- City stock lives in the city's own native item list instead of a mod trigger:
  `Ship_GetAmmoCount` reads it, `RemoveAmmoFromLocation` takes crates on a
  purchase, `AddAmmoToLocation` returns them on a sale, and the game's save
  keeps it. Each city is stocked once, the first time it is visited, and the
  per-city key is only a "already stocked" marker.

# 0.2.85

- Per-city shop stock again, but keyed by a hash of the city name instead of
  the location id. The id is assigned again on load, which is why the per-city
  stock never survived a restart; the name is stable, so each city keeps its own
  pool of 100 and selling back adds to that city's pool.

# 0.2.84

- Shop stock is one campaign-wide pool stored as the crates still available.
  The per-city key never survived a restart, so every launch handed out a fresh
  100 crates per city. Selling is no longer capped by the city's 100, which is
  what blocked dragging the slider back.
- Mirror the owned crates into the profile's item list when the room is built,
  so HGBB shows in the supplies register. The record carries a calibre no weapon
  uses at rest (250), so the rounds can never be loaded into a gun; the calibre
  is switched to 180mm only while the purchase window is built, so its board
  still lists Sarmat and Squall.

# 0.2.83

- Fix selling: the zero guard added for the broken ownership seed treated a
  slider dragged to zero as "no change", so the first attempt at selling did
  nothing. The guard now only applies when the window really did not receive the
  seeded ownership (profile count below the campaign's).
- Give `ITEM_HGBB` the 180mm calibre (`Stats +0x144` index 25) and the `180mm`
  line, so the native purchase window lists Sarmat and Squall, the only hulls
  the shelling feature fires from.

# 0.2.82

- Play the stock shop sounds on confirm. Intercepting `BUY_BUY` skips the native
  transaction, which is where the game plays `sold_01` after a purchase or sale
  and `switch_press` when nothing changed, so the mod now plays them itself
  through `playSFXSound_` (kind `0xb`).

# 0.2.81

- Preserve the ammo record fields the game's copy treats as padding
  (`+0x04`, `+0xcc`, `+0x184`) across our table append. If appending
  `ITEM_HGBB` grows the vector, every record moved into the new block loses
  them, including the aircraft strength contribution the game reads. The values
  are snapshotted before the insert and written back afterwards.

# 0.2.80

- Fix the crash on entering the supplies room. `Gui_BuildBuyAmmoPanel` was
  given `HGBB_BLANK`, whose resource block had been appended to `Extra.res`
  during the same session, so the media system did not know the animation and
  the builder faulted at `0x1401cc3f5` on the shelf sprite.
- The art is now chosen from what was registered at startup: `HGBB_BLANK` when
  its block predates the process, otherwise the `HGBB_ICON` fallback with the
  sprite hidden and the hit box widened as before.
- Logs whether the blank art is available.

# 0.2.79

- Use a transparent 85x140 `HGBB_BLANK` art as the shelf sprite. The native
  builder sizes the panel's mesh and pick box from that art, so the whole
  tooltip rectangle is hoverable and there is nothing to hide: the runtime
  sprite hiding and the direct hit-box writes are gone.
- Match the confirmation by its identifier `BUY_BUY` only; `OK_BUTTON` is the
  button's text key, never its identifier.
- Address the ammo record through `offset_of!(Ammo, ..)` from highfleet-rs
  instead of local offset constants.

# 0.2.78

- Find the panel among the room's direct children and take the newest match.
  After a room rebuild the global name lookup returned a destroyed panel, so the
  tooltip child was never found again.
- Log the profile item count right after seeding ownership, and the window's
  value/min/max plus our owned count at confirm. The log showed the window read
  owned 0 while the campaign owned 472, which turned every confirm into a
  472-crate sale.
- Treat a zero reading with non-zero owned as "no change" so the window cannot
  try to sell the whole stock while that reading is wrong.

# 0.2.77

- Diagnostic only: log the identifier, element, button and parent name of any
  click whose name contains `BUY_`, `OK_` or `SLIDER`, so the confirmation
  button's real name can be read from the log instead of inferred.

# 0.2.76

- Accept the window's confirm by element name `OK_BUTTON` as well as the action
  name `BUY_BUY`; the click hook sees the element, so ДА did nothing.
- A confirm with no change now closes the window instead of leaving it open
  (clicking ДА at the owned value was a no-op).
- Hide the shelf and tooltip sprites by scaling them to zero and pushing them
  far outside the room; the scale alone was being rebuilt from the mesh during
  the window, bringing the ring back. The tooltip ring comes from the markup's
  inline `{animation=HGBB_ICON}` cell.

- The native window now remembers owned crates: the campaign's stock is lent to
  the profile as an `ITEM_HGBB` count while the window is open, so the slider
  starts at what the campaign owns, and the count is removed again when the
  window closes (confirm or cancel), never reaching the save.
- Confirming computes `wanted - owned`: buying adds crates, dragging below the
  owned count sells them back (`sell_crates`: refund gold, restore city stock,
  drop rounds).
- Hide the tooltip child when the window opens. The cursor leaves the panel, so
  the native leave branch never ran and the ring stayed visible until the room
  was rebuilt.

# 0.2.74

- Widen the hover box by writing the pick fields directly (`+0x20c` radius,
  `+0x218/+0x21c` rect) instead of calling `Gui_DrawScaledShape`, which rebuilds
  the mesh from the background sprite and restores both the sprite scale (ring
  visible again) and the icon-sized rect.
- Kept `0.2.73`'s hide-after-resize ordering, which no longer matters but is
  harmless.

# 0.2.73

- Resize the hit box before hiding the shelf sprite: `DrawScaledShape` rebuilds
  the mesh from the sprite and restores its scale, which made the ring visible
  again and left the hover target icon-sized.
- Log whether the tooltip child was found when relabelling.

# 0.2.72

- Open the game's own trading window (`Shipworks_BuyAndSellShips`
  `0x1401d1740`) for `ITEM_HGBB` instead of the hand-built purchase panel.
- Seed the city stock around that single call so the slider has a range, then
  remove it again: the Item is created and deleted inside one callback, so no
  native item reaches the save.
- Intercept the window's `BUY_BUY` confirm and run the existing
  `hgbb_stock::buy_crates` transaction, then destroy `BUY_PNL` and rebuild the
  room. The window is presentation only; the HGBB economy is unchanged.
- Delete the hand-built panel: `open_purchase`, `add_control`, `add_slider`,
  `update_slider`, `purchase_total`, `selected_crates`, `find_child`,
  `set_label`, `close_purchase`, `attach_child`, the slider seam and their
  constants.

# 0.2.71

- Make the whole tooltip rectangle the hover target, like a vanilla ammo panel:
  after the native builder runs, the panel's mesh and hit box are resized to the
  85x140 px box (`85/7` x `140/7` room units), so the merchant shows the
  tooltip when the cursor is anywhere over the rectangle, not only on the ring.

# 0.2.70

- Hide the always-visible shelf ring: the sprite tint (`+0x118`) does not affect
  the draw, so the parent's sprite scale is zeroed instead. The tooltip's ring
  comes from the markup's inline `{animation=HGBB_ICON}` cell, which the native
  builder sizes like vanilla.
- Leave the child's sprite alone; it is what draws the ring inside the box.

# 0.2.69

- Build the HGBB offer with the game's own `Gui_BuildBuyAmmoPanel` instead of
  hand-writing both GUIs. The panel gets the native shelf sprite (held
  transparent), the native cloned tooltip child, the native 85x140 box and the
  native hover toggle.
- Register `ITEM_HGBB` in the native ammo table on first use, through the
  game's own create/insert/destroy calls, with display lines, icon and price and
  no ballistics, so nothing selects it in combat.
- The look stays driven by our markup, which now includes the inline
  `{animation=HGBB_ICON}` cell.

# 0.2.68

- Fix the tooltip background. `Body_DrawMeshPolygon` draws the mesh quad at 1
  unit per pixel when `scalable == 0`, so dividing the rect by 7 produced a
  20x12 px sliver. The box is now the native 85x140 px, portrait, which also
  puts the text top 70 px above the icon like vanilla.

# 0.2.67

- Move the anchor onto the crate at the 1.8 depth: the icon sat 420 px right
  and 148 px low of it, which at 7/1.8 px per unit is 108 x 38 room units, so
  the anchor is now `110.4, 41.2`.

# 0.2.66

- Glue the icon to the painted crate layer with `Body.z` instead of the sprite
  parallax. `SetShipZoom` divides the room offset by the product of `Body.z`
  along the parent chain, which is what native ammo panels use (1.8/1.4); the
  sprite `+0x64` only moves the sprite quad and desyncs the pick box.
- Depth 1.8, the likely layer of the hall crate; the sprite scale and the pick
  rect are compensated (`53 / (7 * 1.8)`) so the icon stays 53x54 px and its hit
  box matches.
- Anchor re-solved for that depth: `P * (88, 44) + pan * (P - 1)` with the
  entry pan `(75, 0)`, i.e. room `218.4, 79.2`.

# 0.2.65

- Put the icon back on the native panel layer (`parallax = 1.0`, the 130mm
  incendiary panel's value). Setting `1.4` moved the sprite drawing but not the
  pick box, which is why hover showed no tooltip and clicking no longer opened
  the purchase panel.
- Centre the tooltip text grid (`Gui.centered = 1`) so the label sits on the
  icon instead of starting at the box edge.
- Widen the icon gap to 35 px so the count lands under the icon, filling the
  native 140x85 box.

# 0.2.64

- Move the crate further down to room `88.0, 44.0`, onto the crate in the hall
  art.
- Log the tooltip's text grid size, anchor, alignment, centring flag and text
  shift, plus the mesh box, to explain why the label sits off the icon.

# 0.2.63

- Push the icon onto the hall art's mid layer: sprite parallax `1.4`
  (`supplies_mid`) instead of the front layer `1.0` it inherited, which is the
  beam's layer and why the icon tracked the beam instead of the crate.
- Log the room painting's layer parallax values for the next check.

# 0.2.62

- Move the crate onto the ammo crate in the hall art: room `71.0, 32.5`,
  measured from the previous anchor (95 px left, 63 px lower at 7 px per unit).
- Draw the tooltip at the native panel stage and the crate one above it, so the
  tooltip is above the room painting but still behind the icon. Copying the
  native stage and subtracting one put the tooltip below the painting.

# 0.2.61

- Match the shelf parallax: copy the background sprite's parallax (`+0x64`)
  from a native ammo panel onto the HGBB icon. With the default value the icon
  slid across the hall art when the room view panned, instead of staying on the
  painted crate.
- Log the native parallax, our parallax, and both body `z` values.

# 0.2.60

- Put the crate at the same draw depth as a native ammo panel: copy the stage
  field of the first native `SUPPLIES_AMMO` child of the room and place the
  tooltip one below it, the way `Gui_BuildBuyAmmoPanel` clones its child before
  bumping the parent's stage. The previous `room + 2` guess put the crate above
  the foreground layers instead of level with the shelf panels.
- Log the room stage and the copied native panel stage.

# 0.2.59

- Anchor the crate to the painted crate the user circled in the hall art:
  room `85.0, 23.5`, calibrated against the `100MM_AP` shelf panel
  (`116, 47`) with the room drawn at 7 px per unit. The previous anchors
  (native panel offset, room-painting centre) put it on the floor instead.

# 0.2.58

- Put the crate on the crate painted in the room art: anchor it to the centre of
  the room painting (body anchor plus the largest background sprite's offset)
  instead of beside a native shell panel. The stage fix from 0.2.57 keeps it
  drawn on top of that painting.
- Log the room anchor, sprite count, widest sprite and offset.

# 0.2.57

- Draw the crate above the room art. The room body paints its own parallax
  layers, and a child only covers them when its stage is above the room's;
  stage 5 was below them, so the crate and its tooltip box were hidden behind
  the shelves and crates painted in `Hall3`.
- Take the stage from the room: `max(room stage, deepest child stage) + 2` for
  the crate and one less for its tooltip, and log both numbers.

# 0.2.56

- Anchor the crate to the shelf instead of a hand-tuned room point: walk the
  room's children for a native shell panel (`130MM_AP`, `180MM_AP`, `100MM_AP`,
  `130MM_LG`, `180MM_LG`) and place the crate just right of its drawn width.
  `supplyRoom` computes those panel positions itself, so the crate follows the
  room art in every city.
- Drop the inline `{animation=HGBB_ICON}` text cell: the shelf sprite already
  draws the icon, so the tooltip showed two rings. The third line stays empty
  and the icon fills it.

# 0.2.55

- Use the native tooltip box: a fixed 140x85 quad (20x12.14 room units) with
  `meshRender = 1` and `meshColor = 0x77000000`, instead of fitting the box to
  the measured text.
- Put the ammo icon in the text itself, as the native builder does:
  `@5 {animation=HGBB_ICON} @ ` between the price and the count.
- Refresh the tooltip after a purchase through the offer's first child
  (`Node.children` at `+0x100`); the name lookup could return a native ammo
  child with the same `SUPPLIES_AMMO_ICON` name.
- Guard the click path against a zero parent and route the "shop unavailable"
  message into the tooltip markup instead of writing `Gui.text` on the icon.
- Demote the per-element GUI diagnostics to debug.

# 0.2.54

- Place the tooltip child at local (0, 0): a child body's position is added to
  its parent's, so the icon anchor was applied twice and the tooltip landed a
  full panel offset down and to the right.
- Log the parent/tooltip anchors and the tooltip mesh (radius, centre, rect,
  render flag, colour, opacity) so the remaining geometry can be checked from
  the mod log.

# 0.2.53

- Build the HGBB tooltip as a native-shaped child instead of the failed
  native clone: same anchor as the icon, one stage below it, `meshRender = 1`
  with `meshColor = 0x77000000`, and `opacity = 0.0` so `mainMap` shows it on
  hover and the leave branch hides it again.
- Lay out the native markup (`{font=flash_large}{color=4293514025}{align=2}`,
  name, price, an icon-height gap, count) and size the mesh box from the
  measured text grid, so the translucent box hugs the text.
- Drop the native-child clone attempt: it never found a child at the shop seam,
  so every build silently used the old manual element at room (0,-12) with
  opacity 1.0.

# 0.2.52

- Draw the HGBB shelf icon at natural size (scale 1.0, control box 53/7 x 54/7
  room units) instead of upscaling the 53x54 texture by 1.4.

# 0.2.51

- Crop the custom icon to the native 53x54 frame and use the native 1.4 scale.
  The 64x64 padded texture made the icon smaller and softer than the native
  ammo icon.
- Draw the tooltip label once: a cloned native ammo child renders its text grid
  (`Gui_LayoutText`), a manual child renders `Gui.text`. Setting both duplicated
  the line.

# 0.2.50

- Scale the 64x64 `Tex_Extra` icon by `53/64 x 1.4` so it matches the native
  53px icon's on-screen size, while the control box stays at the native
  10.6 x 10.8 room units.

# 0.2.49

- Clear `Body.gui` on the `SUPPLIES_AMMO` parent. `Body_PickAtPoint` only
  converts the cursor into room space when `gui == 0` and `scalable == 0`;
  leaving `gui = 1` is why hover never fired.
- Clone a native `SUPPLIES_AMMO_ICON` child for the tooltip, keeping its native
  translucent mesh box, font and text grid. The clone starts at opacity 0.0;
  `mainMap` raises it on hover enter and lowers it on leave.
- Rebuild the plain HGBB text grid with `Gui_LayoutText` after setting the
  label.

# 0.2.48

- Move the custom icon to `Media/Tex_Extra` as a plain 64x64 texture
  (`HGBB_TEX` / `HGBB_ICON`) and append the blocks to `Extra.res`. The
  4096 Midground7 atlas path produced a black square at the screen edge.
- Stop installing the Midground7 files.

# 0.2.47

- Switch the shelf icon back to the custom `HGBB_ICON` now that
  `DrawScaledShape` positions the background sprite correctly.
- Move the offer to room (45, 33), closer to the "14" crate.

# 0.2.46

- Call `DrawScaledShape` (0x140052070) after `SetBackground_` so the icon and
  tooltip sprites are sized and positioned to their controls instead of drawing
  at the room origin (the black square at the screen edge).
- Use the native `sign_ammo_proxy` icon for this placement test; the custom
  `HGBB_ICON` returns once the sprite placement is confirmed.

# 0.2.45

- Use the custom `HGBB_ICON` animation for the shelf icon instead of the native
  `sign_ammo_proxy` diagnostic fallback.
- Keep the tooltip child visible like the native ammo panel. `opacity` at
  0x8f8 is not the text/mesh alpha; the native child is visible with 0.0.

# 0.2.44

- Move the offer icon from the silver-bottle shelf to the shell cluster and
  "14" crate (room 57, 39).

# 0.2.43

- Use the native `SUPPLIES_AMMO` / `SUPPLIES_AMMO_ICON` names so `mainMap`'s
  hover pass (0x1401432a0) raises the tooltip child opacity. The parent carries
  the always-visible shell icon; the child is the hidden dark tooltip with the
  plain name/price/count text. A `gui_s1` marker distinguishes our panel from
  the native ammo panels.

# 0.2.42

- Scale the icon sprite by 1.4 instead of 1/7 x 1.4. The native animation is
  53 x 54 pixels and the control box is 10.6 x 10.8 room units, so the sprite
  was 7x too small.

# 0.2.41

- Attach the icon with the native `SetBackground_` (0x14001be50), the same call
  `Gui_BuildBuyAmmoPanel` uses for ammo shelf art. Unlike `GUI::Load`'s name
  resolution, it adds the sprite to `Body.sprites`, so the icon can be scaled
  and drawn by the normal body pass.

# 0.2.40

- Extend the diagnostic log with the actual `Gui.backname`, `Gui.font`, and
  resolved media handle. The v0.2.39 log showed an empty sprite vector for
  every element, so this checks whether the string fields are being written
  and whether `GUI::Load` resolved them.

# 0.2.39

- Diagnostic build: use the native `sign_ammo_proxy` animation for the icon and
  log each offer element's background sprite size and scale. This isolates
  whether the custom `Midground7` animation or the GUI background path is
  failing.

# 0.2.38

- Tint the `gui_std` box dark and put the text above the icon, closer to the
  native shell tooltip layout. The icon stays below the name/price line.

# 0.2.37

- Scale the `HGBB_ICON` background sprite by 1/7 x 1.4 so the full yellow-ring
  icon fits the control box instead of showing a clipped gray center.
- Move the offer to room (78, 22) so it sits over the ammo crate rather than
  to its left.

# 0.2.36

- Replace the inline `{animation=...}` label with a separate direct icon child
  using `HGBB_ICON` as its GUI background, plus a plain-text label. The text
  renderer was drawing the markup tags literally; the icon now uses the same
  `GUI::Load` background path as the purchase-panel buttons.
- Keep the box/click target, icon and text as three direct room children, all
  with `SUPPLIES_` names for native cleanup.

# 0.2.35

- Build the HGBB offer without the native shell initializer. Patchy callbacks
  cannot reliably pass stack arguments to game functions, so the offer's
  identifier, text, `gui_std`/focus/pressed names, font, scale, alignment,
  flags and stage are written directly into the constructed GUI. `GUI::Load`
  then resolves the background and font.
- This keeps the single direct-room-child layout and the Midground7 icon asset
  while avoiding the stack-argument call that crashed v0.2.33.

# 0.2.34

- Revert the initializer ABI experiment that crashed the game at
  `0x14016a463`. The shop controls use the original 12-argument call again.
  The single direct-child offer layout and the Midground7 icon asset remain.
- Restore the v0.2.31 DLL in the test install while this build is validated.

# 0.2.33

- Correct the GUI shell initializer to the 14-slot native frame: four
  pointers (this, identifier, two ignored), then mesh width/height and the
  shell position in XMM0-3, then text, background, focus, pressed, font and
  font scale on the stack. The 0.2.32 16-slot attempt still shifted the text
  by two slots.

# 0.2.32

- Use the verified 16-slot native GUI shell initializer for the shop controls.
  The legacy 12-argument call put the background, focus, pressed and font
  strings in the wrong frame slots, so the label's font was never set;
  `Gui_LayoutText` then bailed with an empty grid and drew nothing.
- Render the HGBB offer as one direct room child, the same shape Ammo Extended
  uses, instead of a grandchild label. It keeps the `gui_std` box, the
  `0x77000000` mesh tint, the shell-icon markup and stage 4 above the room
  masks.
- Keep the purchase panel and stock logic unchanged.

# 0.2.31

- Move the HGBB icon to the free `Media/Tex/Midground7.res` slot; Midground6
  is claimed by another mod. Existing Midground7 files are still never
  overwritten.
- Build the icon label through the native `Gui_LayoutText`
  (`0x1401636d0`) text-grid path, the same call `Gui_BuildBuyAmmoPanel` uses
  for `{animation=...}` markup. The previous build only assigned `Gui.text`,
  so the shell-icon cell was never laid out and the icon stayed invisible even
  though the click target worked.
- Set the markup before the GUI load/reset and activate the label explicitly.
- Log the label's active state, position, size, stage, mesh and opacity to make
  any further placement issue diagnosable from the Modloader log.

# 0.2.30

- Replace the gray HGBB placeholder box with the native shell-panel treatment:
  a click target on the supplies-room shelf with a translucent `flash_large`
  tooltip showing the HGBB name, price and remaining crates.
- Add the `HGBB_ICON` animation from the new RGBA texture in the free
  `Media/Tex/Midground6.res` include slot. The DLL writes the PNG and `.res`
  when they are missing, so a DLL-only install still gets the icon; the release
  pack can also ship both files.
- Keep the purchase panel and stock logic unchanged.

# 0.2.29

- Restore the ship-sized zoom: frame the camera on the defender hulls only,
  not the cosmetic miss/CEP points that were inflating the vertical span. With
  the 1,400-unit sky headroom and 95% ground line this keeps the ships readable
  while leaving most of the frame above them as sky. No foreground band.
- Reduce the foreground depth offset from 10% to 4% so the close-strip bursts
  stay on screen at the restored zoom.

# 0.2.28

- Remove the dark foreground band entirely. No artificial black strip is drawn
  in the replay.
- Push the sky much further: headroom rises from 3,000 to 6,000 world units and
  the sampled ground returns to 95% of the viewport height, leaving roughly
  80-90% of the frame as sky.
- Tracers are unchanged from 0.2.26/0.2.27 (46 px screen capsule, wider layers).

# 0.2.27

- Keep the foreground silhouette behind the scene bodies again, so the
  low-strip bursts and the tracers stay visible on top of the dark near-field.
  The 0.2.26 overlay pass darkened the terrain but also hid the foreground
  impacts.

# 0.2.26

- Move the foreground silhouette into the battle overlay pass, after the scene
  bodies and before the tracers. It now darkens the lower terrain and the
  foreground bursts too, so the whole bottom reads as one near-foreground
  silhouette instead of a band behind the scenery. Tracers still draw on top.
- Keep the hard 20% band plus a softer 12%-height edge strip above it.

# 0.2.25

- Fix the shelling camera override. The frame zoom is computed at render time
  again and stored for the depth offsets, instead of being captured when the
  viewport globals may still be empty. This is why the 3,000-unit headroom and
  78% ground line from 0.2.24 could fall back to the stock camera.

# 0.2.24

- Push the replay further toward the distant-observer framing: sky headroom
  rises from 1,400 to 3,000 world units and the sampled ground sits at 78% of
  the viewport height instead of 95%.
- Add a dark foreground silhouette across the bottom 20% of the replay. It is
  submitted in screen space before the battle bodies, so the terrain ridge and
  foreground bursts draw on top while the empty lower field reads as a near
  foreground. A softer 12% edge strip sits above the hard band.
- Shorten and thicken the tracers: 46 px screen length (was 58) with 13/8/3.5/1.8
  px layers, and tighter depth length/width scales, so they read less stretched.

# 0.2.23

- Rebuild the tactical shell tracer as a soft-ended capsule instead of four
  full-length rectangles. The glow is now a fixed 58 px screen length divided
  by the live camera zoom, with tapered 2/5/9/14% end slices per colour layer,
  so it stays long and rounded at replay camera distances.
- Depth still scales the capsule: far rounds are shorter and dimmer, foreground
  rounds longer and brighter.

# 0.2.22

- Pause the per-impact opacity/brightness scaling. `SHELLING_FX_OPACITY_ENABLED`
  is now `false`, so the shelling burst keeps stock FX colours and alpha. The
  mechanism is retained: the walker finds exactly the FX objects created by the
  synchronous spawn from the global FX-list count delta and scales their base
  and target RGBA at `FX+0x1dc..+0x1f8`; re-enable the gate to restore it.
- Draw foreground bursts above the generated ground bodies. Foreground impacts
  promote their flash owner bodies from the stock explosion stage `0x29` to
  `0x30`, so the terrain sprite no longer hides the low strip explosions.
  Far/mid/near keep the stock ground occlusion.

# 0.2.21

- Add a fourth, foreground depth band for the low dark strip in front of the
  terrain. About 20% of ground rounds now sit 10% of the viewport below their
  base point, with 2.2x size, full opacity, the thickest tracer and the close
  clipped explosion at high gain with an always-on low echo. Ground shares are
  now 30% far, 30% mid, 20% near and 20% foreground.
- Foreground whistles use volume 62.

# 0.2.20

- Make far-depth impacts prefer a real terrain point on a nearby rise instead
  of a free-air offset. The search looks up to roughly 2.4 hull widths away,
  accepts terrain up to a sky-height band above the framed hulls, and still
  rejects points under a hull. Far bursts therefore read as ground hits on the
  distant ridge; flat ground falls back to the screen offset.
- `Missile.seria` has no separate background ground bodies: the only background
  asset is the fullscreen `background_mid_01` sprite, and the visible ridges are
  generated terrain. True occlusion behind the backdrop is not available
  without a render-order patch, so the replay places distant hits on the
  generated terrain silhouette instead.

# 0.2.19

- Give tactical ground impacts three faked depth layers. Roughly 40% are far,
  40% mid and 20% near. Far rounds sit 18% of the viewport higher, use half the
  size and 55% opacity, the thin `explosion_small_far` palette at low pitch and
  no rumble. Mid rounds use `explosion_med_far`; near rounds sit 3% lower, run
  1.5x size and use the full `explosion_big_far` weight with the low echo.
- Scale tracer width, alpha and length with depth so background shells are
  smaller and dimmer while near shells read larger and brighter.
- Hull hits keep their impact point on the ships and use the near scaling so
  real damage stays heavy. The opening warning round is near. Barrage whistles
  follow the depth volume: far 34, mid 46, near 56.

# 0.2.18

- Push the spectator shelling framing down into the sky: sky headroom rises
  from 220 to 1,400 world units and the sampled ground sits at 95% of the
  viewport height instead of 93%. The landscape and defenders now occupy the
  lower part of the frame with a large sky field above them.

# 0.2.17

- Give the warning round the standard 0.60 s visible descent. It still lands at
  2.94 s, 0.5 s before the whistle ends, but now waits above the viewport and
  enters around 2.34 s instead of 1.4 s, so it no longer looks slower than the
  rest of the barrage.

# 0.2.16

- Mix the incoming whistle into every 10th scheduled barrage shell. The shell
  keeps the normal 0.60 s visible descent, but the 3.44 s cue starts while it is
  still above the viewport; the shell enters for the final 0.6 s and lands as
  the cue ends. These cues play quieter than the warning round.

# 0.2.15

- Raise the warning round's literal descent speed by 1.325x. Entry stays at
  1.4 s and the same 2.04 s descent now takes 1.54 s, so the round lands at
  2.94 s, another 0.3 s earlier than 0.2.14.

# 0.2.14

- Land the warning round 0.2 s earlier, at 3.24 s instead of 3.44 s, so the
  opening blast is not masked by the whistle's fade. Entry stays around 1.4 s,
  which shortens the visible descent.

# 0.2.13

- Make tactical barrage impacts bassier and louder: misses and hull hits now
  draw from the `explosion_big_far` / `explosion_med_far` family at a lowered
  pitch, and a low echo rolls under every other landing.
- Give the early warning round a heavier opening blast: a doubled visual size,
  a guaranteed second plume, and a dedicated three-layer bass impact that sits
  clearly above the ordinary barrage.
- Speed up the tactical barrage shells: the normal descent is now 0.60 s
  (was 0.85 s) with 0.12 s of jitter. The warning round keeps its whistle-synced
  timing.

# 0.2.12

- Open every barrage with one heavy cannon report, pause 1.5 s, then play the
  existing `shell_out_big_far` report once for every 180 mm barrel before the
  normal burst cadence resumes.
- Add an early warning round to the tactical replay: one cosmetic ranging shot
  enters the viewport around 1.4 s and lands exactly as the new
  `incoming_whistle_1.ogg` cue ends (3.44 s). The normal barrage follows.
- Ship `Media/Snd/ARTILLERY/incoming_whistle_1.ogg`. The replay loads it by
  file path, so no vanilla `sound.res` edit is required; the local install also
  registers the `incoming_whistle_1` name.

# 0.2.11

- Raise the shelling particle opacity/brightness range to 0.70-1.00 and bias the
  roll toward the low end (squared unit value). Most bursts settle around
  0.70-0.85, so the near-full flashes read as distinct events.
- Randomize ground-burst visual size at equal odds: 0.5x, 1x or 2x. Hull-hit
  size is unchanged.

# 0.2.10

- Keep the flash body's light power vanilla so the scene-wide 30x20 light grid
  is not dimmed. The per-impact random 0.30-0.60 scale now applies only to the
  explosion particle RGB/alpha (smoke, sparks, fireballs).

# 0.2.9

- Randomize the shelling burst opacity/brightness per impact in the 0.30-0.60
  range instead of using one fixed scale. The roll affects particle RGB/alpha
  and the flash body light together, so consecutive impacts vary without
  dropping to the diagnostic 1% value.

# 0.2.8

- Fix the global FX-list walk: `0x1439e5fd8` holds a pointer to the sentinel
  node, not the sentinel itself. The old code read the list count as a node and
  broke before scaling anything, which is why 0.2.6/0.2.7 changed no explosion
  pixels and reported zero flash bodies. The 1% particle RGB/alpha and flash
  light scale now reaches the effects created by each shelling impact.

# 0.2.7

- Log the first shelling impact's first FX owner and stage to diagnose why the
  flash body lookup returns zero bodies. No visual change from 0.2.6.

# 0.2.6

- Scale the shelling explosion particles' RGB and alpha to 1%, because additive
  sprites ignore alpha and stayed bright once the dark smoke became transparent.
  Stop scaling body opacity (which amplified the flash), keep the stage-0x29
  flash body's light power at 1%, and log the first impact's effect/body counts.
  Ordinary combat explosions keep stock values.

# 0.2.5

- Drop shelling burst opacity to 1% for the on-screen test, and include the
  effect colour alpha and the stage-0x29 flash body's light power in the same
  shelling-only scale. Ordinary combat explosions keep stock opacity.

# 0.2.4

- Match the tactical 180 mm shell's red-orange bloom: a deep red halo, an
  orange-red body and a small white-hot core on the same short motion body.
- Make the shelling replay's stock flash, smoke and flying debris more
  translucent (55% of stock alpha). The adjustment walks only the FX objects
  created by the synchronous shelling impact, so ordinary combat explosions
  keep full opacity.

# 0.2.3

- Zoom the spectator shelling camera out for small barrages. Single-ship
  Shipworks tests no longer fill the frame with one hull; the staged ship, its
  near misses and the surrounding terrain stay visible. Multi-ship campaign
  barrages still use their span-based framing.

# 0.2.2

- Stop filtering the shelling combat roster by the campaign compact flag.
  Shipworks ships keep a negative campaign load time while fully assembled, so
  the old check produced an empty raid roster: no hull hits, no ground bursts
  and an unresolved barrage. Campaign preparation still validates the stock
  compact-record path before staging.

# 0.2.1

- Do not reject Shipworks test fleets whose owners carry a negative campaign
  load time while already holding a full assembled design. The campaign
  compact-record expansion still runs for real strategic garrisons.
- This fixes the ACES SHELLING launch returning to the editor with
  `compact defender design missing` instead of loading the spectator raid.

# 0.2.0

- Export the versioned `hf_ccu_shelling_v1` API for ACES. It exposes the
  campaign range/hit model and a spectator-raid starter so the Shipworks
  SHELLING scenario uses the same balance data instead of a copy.
- Shelling can resolve against either creature side. Campaign barrages still
  target the hostile garrison; the Shipworks test can target the player team.
- Allow a zero-effective-hit test barrage so low-odds shots still play the
  miss-only replay.

# 0.1.25

- Match the vanilla 180 mm shell's glow instead of leaving a flat dot. The stock
  round is a 0.375-unit body with a very bright warm light (lightPower 10000,
  colour 1.0/0.9843/0.8235) and no particle trail. The spectator shell now uses
  a compact warm core with a soft halo and a short 14-unit motion body; still no
  wake and no wide white beam.

# 0.1.24

- Rework the spectator shell tracers to match the stock 180 mm projectile:
  a short warm body with a faint halo instead of the long bright streak, and
  remove the smoky wake entirely.

# 0.1.23

- Fix per-shell armour damage. 1.163 divides armour-blast damage by five only
  when the exploder's meta has 0x405 and its explosive power is below 100
  (proxy/fragment rounds); a plain 180 mm shell has meta 0x0d. The shelling
  model was dividing every armour hit by five, so a surface plate took 18
  instead of 90 and armoured ships looked far tougher than the visualization
  suggested.
- The 290 HP per-impact ceiling is unchanged for now; it is a deliberate
  non-stock limit and a separate balance decision.

# 0.1.22

- Remove the incoming shell whoosh cue from the spectator replay. Impact,
  ground and ambience sounds are unchanged.

# 0.1.21

- Push the cosmetic CEP out to real artillery scale. No burst may land within
  0.75 hull widths of a ship, the near band is 0.75 hull widths deep, and
  walking corrections continue to roughly 2.6 hull widths. The earlier 15%
  sliver was smaller than the blast flash and still read as a hit.
- Never place a ground burst under any hull, even when it clears the ship
  vertically; from the side view it still reads as an impact.
- Log the defender hull widths with the terrain so the CEP scale can be checked
  against real hull sizes.

# 0.1.20

- Rebuild the cosmetic CEP as drifting salvo clusters instead of a ring of
  evenly spaced spots. Each cluster lands three rounds at one range bracket,
  consecutive brackets alternate short and long, and a 15% hull-width
  silhouette gap keeps every miss visibly clear of the ship.
- Make real hits the heaviest thing on screen: cosmetic misses use smaller,
  dimmer impacts and quieter muffled samples, while hull hits keep the larger
  flash, secondary plume and louder metallic palette. New SFX can slot into
  the same hit/miss tiers.
- Pace the replay like a barrage: a few wide ranging rounds open it, real hits
  are held for the middle and grouped into short brackets, then the existing
  quiet aftermath closes it. The sky-to-ground camera ratio is unchanged.

# 0.1.19

- Spread the cosmetic near-miss cloud away from the hull so CEP landings read as
  misses instead of hits: bursts now start a visible gap beyond the visible
  flank, the tight bracket is deeper and less crowded, and slightly more rounds
  fall in the close ring and walking bands.

# 0.1.18

- Give the spectator replay heavier descending shells: a longer, wider tracer
  with a faint smoky wake, an ease-in so they accelerate into terminal impact,
  and a softer, longer descent.
- Keep a softened version of the stock camera shake during the replay instead
  of suppressing it.
- Enlarge the hull and ground flashes and add an offset secondary plume on
  heavy ground hits so identical silhouettes break up.
- Raise the replay budget to 180 ground bursts and up to eight sampled hull
  impacts per defender, with up to 48 shells airborne.
- Fire heavier overlapping salvos in a repeating 1-4-6-3-7-5-6 rhythm at
  tighter intervals, with a shorter wind-only opening and a slightly longer
  aftermath hold.

# 0.1.17

- Ease the tight landing bracket slightly so the near cloud is a bit sparser:
  about three in five rounds hug the flank, one in four fill the close ring and
  one in five walk.
- Fire salvo sizes in a repeating 1-3-2-3-2-2-3 rhythm with uneven pauses.

# 0.1.16

- Tighten the near shelling bands against the visible hull flank using the hull
  width instead of the bounding circle. Two thirds of cosmetic rounds now crowd
  a narrow bracket at the edge; the close ring and walking shots remain.

# 0.1.15

- Shape spectator shelling misses like a CEP plot: most rounds land in a tight
  bracket against each hull, then a closer ring and sparse walking shots.
- Raise the replay budget to 100 ground bursts and show up to four sampled hull
  impacts per defender. Mix rapid salvos with single rounds and uneven
  correction lulls.

# 0.1.14

- Aim replay misses directly beside each defender. Reuse nearby ground when
  needed so barrages keep falling around the ships.

# 0.1.13

- Favor near misses in the spectator replay. Ground bursts land beside ships,
  within one-third of their width beyond their bounding radius.

# 0.1.12

- Restore the original replay approach angle for all shells. Favor cosmetic
  impacts scattered over open ground near the ships.

# 0.1.11

- Limit the spectator replay to two sampled hull impacts per defender. Favor
  harmless close passes, using several incoming angles and more terrain.
  The barrage still applies all resolved damage after the replay.

# 0.1.10

- Show near misses as tracers passing beside a ship before hitting the ground.
  Spread cosmetic impacts across distinct landing spots.

# 0.1.9

- Show more incoming shells in the spectator replay, with tighter salvos
  and more harmless ground bursts near the ships.

# 0.1.8

- Exclude temporary antenna-chain bodies from shelling. Replay hits and blast
  damage now target parts that the game can carry into the next battle.

# 0.1.7

- Build a dedicated HGBB purchase panel with native shop artwork, controls,
  and slider dragging. Show only the HGBB offer, crates remaining, and total
  gold cost, without using a tactical ammo item to construct the window.

# 0.1.6

- Use the native stock-ammo purchase window and slider for HGBB. The window
  shows the selected crate count and gold cost and uses the game's normal
  purchase-window lifetime. HGBB transactions still use strategic inventory.

# 0.1.5

- Open a quantity slider on the HGBB offer. Buy confirms the selected number
  of 250-round crates for 1 gold each; Cancel buys nothing.
- Give every supplies shop 100 crates. The save tracks each city's remaining
  supply, which does not reset when revisiting the shop.

# 0.1.4

- Fix click routing for the HGBB crate and all four round controls by keeping
  their native GUI identifiers within the inline string limit.

# 0.1.3

- Create the HGBB offer directly when the game builds the supplies room so it
  no longer depends on finding the room in the input callback's GUI scan.

# 0.1.2

- Sell `HGBB x250` for 1 gold in every supplies shop using the placeholder
  crate. Store rounds in the campaign save, with no tactical ammo entry or
  Ammo Extended dependency.
- Require HGBB for shelling and spend rounds as they launch. Aborting leaves
  unlaunched rounds in stock.

# 0.1.1

- Add a non-purchasable `HGBB x250` crate preview alongside tactical ammo in the
  supplies room.
- Replace duration presets with −100, −10, +10, and +100 round controls. The
  prototype starts at 100 rounds, caps the order at 250, and uses the working
  battery to estimate the firing time. Purchases and stock tracking are pending.

# 0.1.0

- Extract the campaign shelling planner and tactical bombardment from Allies
  into `ccu.dll`, with a standalone `Modloader/config/ccu.json` enable switch.
