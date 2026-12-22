# Changelog

## 0.2.5

- Arcade zoom hook: fix off-by-one out-of-bounds panic when the zoom index equals `ZOOM_LEVELS.len()` (now bounds-checked `.get()` with `1.0` fallback), read the arcade flag byte as `u8 != 0` instead of dereferencing a Rust `bool` (UB on non-0/1 bytes), wrap both zoom callbacks in `catch_unwind`, and replace `static mut` zoom globals with `AtomicU32` / `OnceLock`.
- Replace `static mut` globals in `parts` (`CUSTOM_PARTS` -> `OnceLock<Vec<CustomPart>>`) and `sell_multiplier` (`SELL_MULTIPLIER` -> `AtomicU32` bits) to remove static-mut aliasing hazards.
- Add `catch_unwind` panic boundaries (with safe native-equivalent fallbacks and null guards on pointer helpers) to QoL's Rust hook callbacks: zoom, custom shop part injection, sell multiplier, refuel rate, speed curve, sector blocking, intro skip, elevation native tick and overlay window proc, KAZ/truss elevation rules, plane health and plane gun overrides (native gun configuration always runs first).

## 0.2.4

- Use patchy's built-in source validation and `ProcessModule` for the pre-fire
  warning patches, matching the upstream QoL review cleanup.
- No behavior change.

## 0.2.3

- Sync with [logdot/highfleet-qol `c07b521`](https://github.com/logdot/highfleet-qol/commit/c07b521): use shared native layouts for gun blocking and aircraft, and use the upstream skippable intro.
- Keep Allies-specific settings and behavior, including both sides' pre-fire line suppression, independent enemy sound suppression, manual editor elevation, `classic_kaz`, and the additional stock crash guards.

## 0.2.2

- Hide friendly and allied pre-fire gun warning lines as well as enemy lines
  when `enemy_laser_warning` is false. The sound option remains independent.

## 0.2.1

- Add an independent option to mute the enemy pre-fire sound warning on
  Steam 1.163.

## 0.2.0

- Integrate hf_intro 0.2.0: restore the native startup logos with keyboard or
  mouse skip on Steam 1.163.
- Add an option to hide enemy pre-fire gun warning lines on Steam 1.163.
