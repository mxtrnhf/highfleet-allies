# 0.8.3

- Validate provider manifests via raw `abi_version`/`struct_size` pointer reads before forming `&ProviderV5`: check header and full struct page readability (`readable_span`) and bounds-check the `entries` table span before borrowing entries.
- Wrap MOD SETTINGS GUI callbacks (`tick`/`click`) in `catch_unwind` and rebuild against the hardened `shared/gui_hooks.rs` dispatcher (`catch_unwind` on `on_input_frame`/`on_click`/`swap_mask` and null `previous` guard).

# 0.8.2

- Word-wrap item-button text onto multiple lines (18-character budget per line) so long labels and enum choices stay inside the button instead of overflowing.

# 0.8.1

- Fix `CONTROL_ENUM` runtime parsing in `parse_entry_value` and keep enum
  default/choice validation during discovery.
- Use unique per-write temporary filenames and guard provider-export discovery
  calls against panics.

# 0.8.0

- Move to the `hf_settings_provider_v5` manifest ABI and derive macro-driven
  single-schema manifests.
- Add `CONTROL_ENUM` choice controls and paginated provider/group pages with
  `< PREV` / `NEXT >` buttons for more than 8 rows.
- Add `hf_dev_tools/settings_manifest_check.py` and update the authoring guide for
  the declarative schema and typed live handlers.

# 0.7.1

- Harden manifest handling: skip invalid legacy values until a parseable path is
  found, write configs atomically with original-byte rollback, catch apply panics
  through the `C-unwind` callback ABI, and reject non-restart controls that have
  no provider apply hook.
- Share parsing/formatting helpers with providers, read config once per page
  render, and log clearer diagnostics for malformed configs and invalid entries.
- Add `docs/mod-settings-authoring.md`.

# 0.7.0

- Move JSON config loading/writing, path lookup, validation, formatting, key/text input and
  rollback into `mod_settings` (`manifest.rs`).
- Switch to the declarative `hf_settings_provider_v4` manifest ABI: mods declare their config
  path, controls, defaults, validation and restart flags; the optional `apply` hook is only
  used for live runtime updates.

# 0.6.12

- Add `CONTROL_KEY` to the settings manifest ABI: a key-binding row that enters capture
  mode on click, waits for the next pressed key (Escape cancels), and stores the decimal
  Windows virtual-key code through the provider.

# 0.6.11

- Grow the Settings panel only vertically so its right edge stays at the stock position and no
  longer overlaps the title corner, and shift the options-screen quote/version block down to clear
  the taller panel.

# 0.6.10

- Anchor the enlarged Settings panel to its stock top-left corner so the `TITLE_BACK` X button stays
  flush with the panel border instead of looking offset.

# 0.6.9

- Move the MOD SETTINGS two-column grid down so it clears the back/cancel button, and enlarge the
  grid font slightly (`0.92`, width `186`).
- Track the original value of each restart-required setting; restoring all of them clears the
  restart warning instead of forcing a restart.

# 0.6.8

- Grow the stock Settings panel slightly downward so the bottom **УПРАВЛЕНИЕ** button has more room.
- Lay out MOD SETTINGS buttons as a two-column grid using vanilla-like button proportions
  (`180x52`), with the ACES/Shipworks label font scaled to fit.

# 0.6.7

- Flash only the red border by toggling the button's `mediaHandle`; the **RESTART THE GAME** text
  and clickable control remain active and static at all times.
- Keep the automatic menu beep on each visible border phase.

# 0.6.6

- Use the main-title menu button font `dinpro_20_black`.
- Replace the overlapping border layers (which blocked clicks) with the thicker native
  `diplomacy_reaction` border texture, so the button stays clickable and exits on click.

# 0.6.5

- Use Shipworks/ACES button font `dinpro_18_black_shadow`, enlarge the **RESTART THE GAME**
  button to `1000x132`, thicken its red border with layered frames, and make it flash quickly
  (`160 ms`) with an automatic `beep_01` on every visible phase.

# 0.6.4

- Make the title-screen **RESTART THE GAME** button much larger (`720x96`), use ACES's
  `flash_large_shadow` button font at scale `2.2`, move it slightly lower, and remove the
  on/off flashing so it stays visible.

# 0.6.3

- Create the red **TITLE_RESTART / RESTART THE GAME** button during native `Title_BuildMainMenu`
  construction (like the Extended Editor title button), so it is part of the title screen's normal
  draw lists and teardown. Clicking it exits through native `ExitGame`.

# 0.6.2

- Raise the **RESTART THE GAME** title-screen button above the animated logo panels (`stage 0x45`) so
  it is actually visible, make it clickable, and exit the game through native `ExitGame` when clicked.

# 0.6.1

- Fix the main-title **RESTART THE GAME** banner: locate the title screen through the native GUI
  lookup instead of a full scan, and reuse the cached banner element without the root-membership
  check that recreated it every frame.

# 0.6.0

- After changing a setting marked `[RESTART]`, show a red-bordered **RESTART THE GAME** caption at
  the top of the main title screen, flashing on/off once per second.

# 0.5.0

- Use `hf_settings_provider_v3` and display a **`[RESTART]`** warning on settings whose provider
  declares `ENTRY_RESTART_REQUIRED`.

# 0.4.0

- Support nested settings subdirectories via the `hf_settings_provider_v2` entry tree.
- ALLIES now opens to its top-level settings with **DEBUG OVERLAY** and **LOGGING** subdirectories.

# 0.3.0

- Discover compatible mods dynamically through the new `hf_settings_provider_v1` export; the first
  page lists each provider's own display name and the next page renders the control names and keys
  declared by that mod. No per-mod names or settings are hardcoded in the handler.
- Move both MOD SETTINGS list and control rows down inside the stock panel.

# 0.2.0

- Add **DEBUG OVERLAY** controls for `ally.json`: enable, AI waypoint, prediction marker,
  circles and pointer length.
- `circles` and `pointer_length` are editable text fields: click to focus, type, Enter or
  another control to save, and click the field again to edit.
- Apply changes live through hf_ally's `hf_ally_set_debug_overlay_v1` export, with JSON
  rollback if the live update is rejected.

# 0.1.1

- Make the **CRASH BUTTON** toggle transactional: save `aces.json` first and leave live state
  untouched if the save fails; if ACES rejects the live update, roll the config back.

# 0.1.0

- Extract the native **MOD SETTINGS** entry and page from ACES into a standalone handler mod.
- Keep the **CRASH BUTTON: ON / OFF** toggle for `Modloader/config/aces.json` and apply changes
  live through ACES's `hf_aces_set_crash_button_v1` export.
- Use the stock menu click sound (`beep_01`) for MOD SETTINGS controls.
