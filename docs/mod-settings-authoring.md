# Adding a MOD SETTINGS manifest

Compatible mods derive a `HfSettingsManifest` schema in `src/settings_provider.rs`.
`mod_settings` owns the native Settings page, pagination, input capture, JSON
config reads/writes, validation, formatting, restart tracking and rollback. A mod
declares its config file and controls, provides typed live handlers for non-restart
controls, and keeps its normal startup config loader. Mods still work without
`mod_settings`; manual JSON edits remain valid.

## Example

```rust
use hf_mod_support::settings::HfSettingsManifest;

#[derive(HfSettingsManifest)]
#[settings(
    id = "my_mod",
    name = "MY MOD",
    config = "Modloader/config/my_mod.json",
    root = crate::Config
)]
struct MySettings {
    #[setting(toggle, key = "enabled", label = "ENABLED", restart, default = true, probe = enabled)]
    enabled: (),
    #[setting(toggle, key = "button", label = "CRASH BUTTON", default = false, probe = crash_button, apply = apply_button)]
    button: (),
    #[setting(keybind, key = "retreat_key", label = "RETREAT KEY", default = "119", probe = retreat_key, apply = apply_retreat)]
    retreat_key: (),
    #[setting(number, key = "range", label = "RANGE", default = "300", max_len = 24, digits, dot, comma, min = 0.0, max = 100000.0, probe = range, apply = apply_range)]
    range: (),
    #[setting(number_list, key = "circles", label = "CIRCLES", default = "250, 500, 1000", max_len = 64, max_items = 8, digits, dot, comma, min = f32::MIN_POSITIVE, max = f32::MAX, probe = circles, apply = apply_circles)]
    circles: (),
    #[setting(choice, key = "mode", label = "MODE", choices = "OFF;LOW;HIGH", default = "LOW", probe = mode, apply = apply_mode)]
    mode: (),
}

fn apply_button(enabled: bool) -> bool { /* update runtime */ true }
fn apply_retreat(code: u32) -> bool { /* update runtime */ true }
fn apply_range(value: f32) -> bool { /* update runtime */ true }
fn apply_circles(values: &[f32]) -> bool { /* update runtime */ true }
fn apply_mode(choice: &str) -> bool { /* update runtime */ true }
```

Required steps (schema strings are checked for interior NUL at compile time):

1. Add `hf-mod-support` to the crate.
2. Add `mod settings_provider;` to `lib.rs`.
3. Derive `HfSettingsManifest` on the provider schema (and on group schemas),
   exporting `hf_settings_provider_v5` automatically.
4. Call `settings_provider::verify_settings_defaults()` at startup and log any
   error; this checks manifest defaults against `<root as Default>::default()` via
   each `probe = path.to.field`.
5. Non-restart controls require `apply = typed_handler`. Restart controls use
   `restart`. The two are mutually exclusive. `mod_settings` rejects manifests
   that break this rule.

The generated provider also exposes `SETTINGS_CONFIG_PATH`, which startup loaders
should reuse instead of duplicating the config path string. Generated code refers
to the support crate as `::hf_mod_support`, so keep the `hf-mod-support` dependency
name. `hf_settings_provider_v5` is exact-version: rebuild and install `mod_settings`
with matching provider DLLs when updating the ABI.

## Attribute reference

Provider/group schema attributes:

- `#[settings(id = "...", name = "...", config = "Modloader/config/mod.json", root = crate::Config)]`
  declares the provider manifest and default-verification root.
- `#[settings(entries = GROUP_ENTRIES, root = crate::Config)]` declares a nested
  group schema; its generated static is `GROUP_ENTRIES`.

Control kind flags in `#[setting(...)]` (exactly one):

- `toggle` — JSON `bool`, displays `ON` / `OFF`.
- `keybind` — JSON `u32` Windows virtual-key code; click the row, then press a
  key (`ESC` cancels). `0` displays `NONE`.
- `number` — JSON number; comma decimal input accepted (`300,5`).
- `number_list` — JSON array of numbers; UI text is comma-separated.
- `choice` — JSON string from a fixed `;`-separated `choices` list; clicking
  cycles through the choices.
- `group` — nested page using `table = DEBUG_ENTRIES`. Group controls declare full
  dot-path `key`s and `probe`s rooted at the root config.

Common key/value fields:

- `key = "json.path"` — dot path written in the config; also the dispatch key.
- `label = "DISPLAY LABEL"` — button text.
- `default = ...` — canonical default (`true`/`false` for toggles, decimal for
  keybind/number, comma list for number_list, string for choice).
- `probe = field.path` — path from the root config used for startup default parity.
- `restart` — marks `[RESTART]` and omits live dispatch.
- `apply = handler` — typed live handler (`bool`, `u32`, `f32`, `&[f32]`, or
  `&str`). The macro generates the `C-unwind` dispatcher; handler calls are wrapped
  in `catch_unwind` and return rejection on panic. `restart` and `apply` are
  mutually exclusive.
- `legacy = "old.path;another.path"` — read fallbacks when the primary path is
  missing or invalid; writes always target `key`.
- `min`, `max` are required for `number` / `number_list`, with at least one text
  character flag (`digits`, `dot`, `comma`, `minus`). Label/key/default/legacy
  strings must not contain NUL.
- `max_len`, `max_items`, `min`, `max` — number/list constraints.
- Character flags for text fields: `digits`, `dot`, `comma`, `minus`.

## Tooling and limits

Run the source-level manifest checker after editing a schema:

```
python3 hf_dev_tools/settings_manifest_check.py highfleet-allies
```

It validates schema syntax, unique provider IDs/key paths, config paths, defaults,
ranges, choice lists, character flags and restart/apply rules without launching
the game.

Current limits:

- Up to 32 providers, 32 top-level entries per provider, nesting depth 8 and 128
  total entries per provider.
- The page displays 8 rows at a time with `< PREV` / `NEXT >` buttons when a
  provider or group has more entries.
- Config writes are atomic (temp file + flush + fsync + rename), and rollback
  restores the original raw bytes if a live handler rejects/panics.
