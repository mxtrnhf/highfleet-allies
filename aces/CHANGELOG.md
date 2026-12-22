# 0.6.3

- Rename the visible Shipworks toolbar mode button label from `A.C.E.` to `CUSTOM` (the menu opened by the `SW_ACE` toggle). Only user-facing button text changes: internal control names (`SW_ACE`), click handling, behavior, config keys, logs, exports and docs referring to the ACES mod are unchanged. The button keeps its existing width and position (`CUSTOM` is the same 6-character length as `A.C.E.`).

# 0.6.2

- Consume CCU's shared headered `hf_ccu_shelling_v2` table from `hf_mod_support::shelling` (`ShellingApi`/`ShellingPreview` with `abi_version`/`struct_size` and layout assertions): validate header readability, `abi_version`, `struct_size` and full table readability via raw scalar reads before reading any function pointer, copy the table by value, and initialize `ShellingPreview` header fields so CCU validates them before writing. Requires CCU v0.5.62+ for Shipworks shelling (older CCU is cleanly refused rather than misread).
- Wrap ACES GUI dispatcher callbacks (`tick`/`click`) in `catch_unwind` with safe `()`/`false` fallbacks; `shared/gui_hooks.rs` now also guards `on_input_frame`/`on_click`/`swap_mask` (including null `previous` check) so a panicking participant callback cannot unwind into ClickFunc or SomethingInputTask.

# 0.6.1

- Reuse the generated `SETTINGS_CONFIG_PATH`; rebuild against the hardened
  `HfSettingsManifest` macro.

# 0.6.0

- Replace the handwritten ACES manifest with the `HfSettingsManifest` derive
  schema and typed `crash_button` handler; export `hf_settings_provider_v5`.

# 0.5.1

- Use the shared toggle parser and report a manifest/default parity mismatch at
  startup; apply callback uses the panic-safe unwind ABI.

# 0.5.0

- Switch ACES to the declarative `hf_settings_provider_v4` manifest ABI; config I/O stays in
  `mod_settings`, while ACES only keeps the live `crash_button` apply hook.

# 0.4.10

- Add the restart-required **ENABLED** toggle to the ACES settings manifest,
  backed by the root `enable` flag in `aces.json`.

# 0.4.9

- Move the ACES provider to the `hf_settings_provider_v3` entry ABI (adds restart-required flags).

# 0.4.8

- Export the `hf_settings_provider_v2` provider ABI with recursive subdirectories; ACES keeps its
  top-level **CRASH BUTTON** control.

# 0.4.7

- Export the ACES `hf_settings_provider_v1` settings provider with its own display name and the
  **CRASH BUTTON** control; MOD SETTINGS now discovers it instead of hardcoding ACES.

# 0.4.6

- Move the native **MOD SETTINGS** entry, page, and crash-button toggle into the standalone
  `hf_mod_settings` handler mod.
- Export `hf_aces_set_crash_button_v1` so MOD SETTINGS can apply `crash_button` changes live.

# 0.4.5

- Add a **CRASH BUTTON: ON / OFF** toggle to the **MOD SETTINGS** page. It flips
  `crash_button` in `Modloader/config/aces.json` and applies the change immediately.

# 0.4.4

- Move **MOD SETTINGS** and **УПРАВЛЕНИЕ** up so all Settings rows use equal vertical spacing.
- Remove every stock Settings control when opening the empty **MOD SETTINGS** page, including
  rows with long heap-stored native identifiers.

# 0.4.3

- Add a native **MOD SETTINGS** button to the stock **Settings** screen, directly above
  **УПРАВЛЕНИЕ**; the controls button moves down one stock row. Clicking **MOD SETTINGS**
  opens an empty placeholder page and its back arrow returns to Settings.

# 0.4.2

- Label the weather button **RAIN ON / RAIN OFF** instead of **CLEAR / RAIN**.

# 0.4.1

- Add a **CLEAR / RAIN** weather button to the Shipworks toolbar. It selects clear or rainy
  weather for every testing scenario: the editor FIGHT and the A.C.E. Airstrike, Missile Defense,
  Silent Strike and Shelling scenarios, for the whole battle including its pre-combat screen.
  Campaign battles are untouched.

# 0.4.0

- Replace the **DAY / NIGHT** button with a **time-of-day slider** from 0 to 24 hours in the
  Shipworks toolbar. It defaults to 12 (noon) and applies to every testing scenario: the editor
  FIGHT and the A.C.E. Airstrike, Missile Defense, Silent Strike and Shelling scenarios, for the
  whole battle including its pre-combat screen. Campaign battles are untouched.
- The darkest slider position is applied just above 0.0, because the sky ramp returns an
  all-zero colour at exactly 0.0; the result there is the pure night colour.

# 0.3.1

- Fix the **DAY / NIGHT** toggle never reaching a battle. The toggle now follows the level the
  native loader was asked for instead of the editor-session flag, which stays set for the whole
  Shipworks session and blocked every write.
- Use 23.0 as the night hour, the darkest value the game itself writes; the ramps reach their
  pure night stop at 24.0 and the game's own night battles run at 22.0.
- Log the applied hour when a test battle starts, and warn if the game resets it mid-battle.

# 0.3.0

- Add a **DAY / NIGHT** toggle to the Shipworks toolbar. It selects the time of day for
  every testing scenario: the editor FIGHT and the A.C.E. Airstrike, Missile Defense,
  Silent Strike and Shelling scenarios. The button shows the selected mode and applies it
  for the whole battle, pre-combat screen included; campaign battles are untouched.

# 0.2.3

- Add **PRESERVE DAMAGE** to the Shipworks SHELLING panel. Surviving ships and
  their module damage carry into the next barrage, destroyed ships stay out,
  and adding or clearing roster entries invalidates the saved run. This uses
  the same staging and DMG VIEW path as Missile Defense and Airstrike.

# 0.2.2

- Select the unwarped `ps_mainNoFishEye` battle technique during the Shipworks
  shelling raid, matching the Missile Defense nuke fix. SCR_MISSILE arms the
  strategic-map post-processing pass in this scene, which otherwise pulls the
  whole battle frame through the map CRT fish-eye.
- Allow shelling to resolve against assembled Shipworks ships that carry a
  negative campaign load time. The combat roster no longer reuses that
  campaign-only compact flag, so shells now find the target and the replay
  shows hull and ground impacts.

# 0.2.1

- Use the campaign's `-100 / -10 / +10 / +100` shell-amount buttons in the
  Shipworks SHELLING panel instead of a slider, while keeping the distance
  slider and the live range/hit estimate.
- Add the existing ACES **DMG VIEW** after a shelling raid, with **PREV** and
  **NEXT** over the staged ships. The raid's native module panels and damage
  are captured like Missile Defense results.
- Fix the Shipworks raid refusing to start with `compact defender design
  missing`: test fleets already own assembled designs, so CCU no longer runs
  the campaign compact-record expansion on them.

# 0.2.0

- Add **A.C.E. → SHELLING** when CCU is loaded and enabled. The panel shells
  the current roster: the editor design and added allies by default, or the
  enemy roster when only enemies are added. Shell count and firing distance are
  adjustable, and CCU's range, ETA, expected hits and any-hit chance are shown
  before launch.
- Launching reuses CCU's spectator barrage with the staged roster and returns
  to `Editor.seria`. The A.C.E. entry stays hidden when CCU is absent or
  disabled.

# 0.1.0

- Extract Shipworks custom rosters, Airstrike, Missile Defense, Silent Strike,
  and the optional crash button from Allies into `aces.dll`.
- Add `Modloader/config/aces.json` with `enable` and `crash_button`.
- Use the stock friendly reserve when Allies is absent. When Allies is loaded,
  keep automatic test wingman selection and restore the prior selection on exit.
