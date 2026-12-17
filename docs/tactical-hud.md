# Tactical HUD additions (CCU)

Drawn by `ccu/src/tactical_hud.rs` from CCU's existing `combatEvents` call wrapper
(`0x1403093fa`, `shelling/encounter.rs::draw_tracer`) so it uses the native battle
render pass and native HGE font renderer with no new hook owner. The panel ALT uses `vcr_30` scale 0.5; FCR guide primary readouts use `vcr_14` scale 1.0; tactical/flavour guide lines use the allies `flash_large_shadow` recipe (`scale 1.0`). Guide text has a thick down-right drop shadow and sits on a dark translucent backing plate (`Gfx_DrawSolidRect`). The FCR guide uses two faces: `vcr_14` scale 1.0 for the primary `SHIPNAME`/`ALT`/`DST` readouts (with a thick black outline for readability) and `flash_large_shadow` scale 1.0 for the tactical/flavour lines (`AIM`, weapon events, `VEL`).

- **ALT readout:** on the own-ship panel (350 x 300 target at `(0, H - 300)`),
  `ALT <metres>M` at panel `(30, 48)` in `vcr_30` scale 0.5, white (the vanilla `DrawBattleShipPanel` face). Altitude is `Landscape_GroundHeightAt(x) - bounds_center_y` (world y
  points down; positive above ground), 1 world unit ≈ 1 m.
- **FCR off-screen guide:** when the flown ship (`order_role +0xd70 == 1`) has a
  live, enabled, powered part whose `Stats+0x110` (`m_mdl_tracking`) is positive,
  every hostile ship (`side +0xad4 < 0`) outside the 1920 x 1080 battle viewport
  gets a deep red (`0xffa00000`) edge label (primary readouts in `vcr_14` with a thick black outline; tactical/flavour lines in `flash_large_shadow`):
  - ship name (`Creature+0xa90`, the design name shown by the HUD panel),
  - `ALT <metres>M`,
  - `DST <metres>M` (world distance between hull centres),
  - optional `AIM ~<seconds>S`, computed by the ported allies debug-overlay
    ballistics solver (`ccu/src/aim_math.rs`) from a player gun with supported
    ballistics, its loaded ammo, hull velocity and enemy velocity. The world aim
    point is the barrel-ray endpoint `gun origin + direction * distance`, so
    projection stays aligned with the target at every camera zoom. Separately,
    the player's current ship target (`Creature+0xb00`) gets a large yellow
    native `sign_aim` square at the projected lead point (alpha-blended with a
    dark drop shadow), clamped to the screen edge when off-screen — point there
    to hit the target.
  - occasional deep-red flavour lines from enemy state: `MAIN BATTERY FIRING` (gun group 1 `+0x13c0`),
    `SECONDARY BATTERY ENGAGED` (group 0 `+0x13a8`) from loaded-round decrements,
    `ASM LAUNCHED` (anti-ship cooldown `+0xd60`), `AAM LAUNCHED` (anti-air counter
    `+0xc98` / cooldown `+0xd64`).
  - periodically `VEL <km/h> KM/H MOVING` with a circle-and-arrow velocity
    indicator showing the enemy's current movement direction, only while no
    weapon flavour event is active.
  - Text is revealed character by character (32 chars/s, base lines sequentially,
    no random decode glyphs); state is keyed per enemy pointer and reset after a
    visibility gap.
- Font scale/colour/blend are saved and restored around each draw. Gates:
  `IN_COMBAT` (`0x147fc6fb7`), HUD enabled (`0x143a11961`), not city/shop screens;
  FCR guide also hidden when the right panel is hidden (`0x147fc6fca`).
