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
