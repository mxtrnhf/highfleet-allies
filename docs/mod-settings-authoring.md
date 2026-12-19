# Adding a MOD SETTINGS manifest

Compatible mods export a declarative `hf_settings_provider_v4` manifest from
`src/settings_provider.rs`. The `mod_settings` DLL owns the native Settings page,
input capture, JSON config reads/writes, validation, formatting, restart tracking
and config rollback. A provider only declares its config file and controls, plus a
small live-apply callback if any control is not restart-required.

## Minimal modifier checklist

1. Add `hf-mod-support` (path `../shared` in this repository) to the mod.
2. Create `src/settings_provider.rs` with a `ProviderV4` and `EntryV4` table.
3. Call `hf_mod_support::export_settings_provider!(PROVIDER);`.
4. Add `mod settings_provider;` to `lib.rs`.
5. For every non-restart control, provide the `apply` callback; discovery rejects
   non-restart controls when the provider has no apply hook.
6. Add a startup parity check (`verify_defaults`) comparing manifest defaults with
   the mod's config defaults, and log any mismatch.

## Example manifest

```rust
use std::ffi::{c_char, CStr};
use hf_mod_support::settings::{
    self, parse_toggle, EntryV4, ProviderV4, StaticEntries, StaticProvider, ABI_VERSION,
};

const KEY_ENABLED: &CStr = c"enabled";
const KEY_BUTTON: &CStr = c"crash_button";

static ENTRIES: StaticEntries<2> = StaticEntries([
    EntryV4::toggle(KEY_ENABLED.as_ptr(), c"ENABLED".as_ptr(), true, true),
    EntryV4::toggle(KEY_BUTTON.as_ptr(), c"CRASH BUTTON".as_ptr(), false, false),
]);

static PROVIDER: StaticProvider = StaticProvider::new(ProviderV4 {
    abi_version: ABI_VERSION,
    struct_size: std::mem::size_of::<ProviderV4>() as u32,
    id: c"my_mod".as_ptr(),
    name: c"MY MOD".as_ptr(),
    config_path: c"Modloader/config/my_mod.json".as_ptr(),
    entries: ENTRIES.0.as_ptr(),
    entry_count: ENTRIES.0.len(),
    apply: Some(apply_live),
});

hf_mod_support::export_settings_provider!(PROVIDER);

unsafe extern "C-unwind" fn apply_live(key: *const c_char, value: *const c_char) -> i32 {
    if key.is_null() || value.is_null() {
        return 0;
    }
    if CStr::from_ptr(key) == KEY_BUTTON
        && parse_toggle(CStr::from_ptr(value).to_str().unwrap_or(""))
            == Some(true)
    {
        crate::apply_button(true);
        return 1;
    }
    1
}
```

## Declaring controls

- `EntryV4::toggle(key, label, default_on, restart)`
  - JSON `bool`; displays `ON` / `OFF`.
- `EntryV4::keybind(key, label, default_decimal, restart)`
  - JSON `u32` Windows virtual-key code; click the row, then press a key. `ESC`
    cancels capture. `0` displays `NONE` and disables the binding.
- `EntryV4::text_number(key, label, default_text, max_len, allowed, min, max, restart)`
  - JSON number; comma decimal input is accepted (`300,5` -> `300.5`).
- `EntryV4::text_number_list(key, label, default_text, max_len, max_items, allowed, min, max, restart)`
  - JSON array of numbers; UI text is comma-separated (`250, 500, 1000`).
- `EntryV4::group(label, children, child_count)`
  - Nested menu page; controls inside groups declare full dot paths.

`key` is also the dot-separated JSON path in the provider config. Use
`EntryV4::legacy(c"old.path;another.path".as_ptr())` for old JSON locations read
when the primary path is missing or invalid. Writes go to the primary path.

`restart = true` marks the control `[RESTART]`; after changing one, returning it
to its startup value clears the restart warning. `restart = false` calls the
provider `apply` callback after writing the config. If `apply` returns `<= 0` or
panics (the callback uses the unwind ABI and is caught by the handler), the
original config bytes are restored atomically.

## Current limits and diagnostics

- Up to 32 providers, 32 top-level entries per provider, 8 nested depths and 128
  total entries per provider.
- The settings page shows 8 rows; extra rows log a truncation warning.
- Invalid manifests are skipped with `MOD SETTINGS: <provider>:` diagnostics naming
  the label, key and reason (invalid default, duplicate key, missing apply hook,
  bad path/range, etc.).
- Links in config writes use a temporary file + fsync + rename in the same folder.
- The generic parser/validator/formatter in `shared/settings.rs` is shared by the
  handler and apply callbacks so accepted text stays in sync.
