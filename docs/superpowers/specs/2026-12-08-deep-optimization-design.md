# Deep Optimization Tiers — Design (Plan 4)

Date: 2026-12-08
Status: approved-as-written (standing autonomy grant: "bạn tự quyết mọi thứ" / "không cần hỏi")
Spec input: user request "tôi cần bạn vạch thêm tối ưu chuyên sâu hơn nữa để cải thiện nhiều hơn vượt trội hơn, mọi thứ đang work khá ổn"
Hard constraint (binding, from original request): **đừng hỏng CPU và GPU** — no overclocking, no voltage changes, no power-limit raises. Every change below is reversible, uses factory-spec values only, and the existing session/undo + kill-switch machinery applies unchanged.

## Intent & Why

Plans 1-3 shipped 18 tiers. Machine-level wins from scheduling (priority, affinity, EcoQoS) are in. The remaining measurable headroom on this machine (i5-13400F + RTX 5060, Win 11 Pro) is in power/OS behavior that suppresses clocks and steals frame time: Windows Power Throttling downclocking threads, a missing Ultimate Performance power scheme (the current `power_plan` tier is dead on this machine), VRAM clocks left unpinned, background processes competing on disk I/O, toasts stealing DWM attention, and Fullscreen Optimizations changing presentation latency.

## Goals

- Make `power_plan` actually work on this machine (self-healing scheme creation).
- Add 5 new tiers (below) + upgrade 1 existing tier, all following the existing `Optimizer` trait contract (apply → undo JSON → revert), session persistence, and config `enabled_tiers` gating.
- Zero risk class increase: no new elevation beyond what daemon already has (it already runs elevated).

## Non-goals / Anti-goals

- No overclocking, undervolting, power-limit changes (anti-goal: hardware damage).
- No Windows Defender exclusions (security-sensitive; requires explicit user request — recorded here so it is visibly NOT done autonomously).
- No reboot-required toggles (HAGS `HwSchMode`, `DisablePagingExecutive`): considered and rejected — benefit is small and they need a restart to matter, which breaks the "auto-apply when game launches" model.
- No NVAPI/DRS binary editing (undocumented format; corruption risk).

## Approaches Considered

1. **Selected: new Optimizer tiers in gameboost-core + daemon reuses everything.** Follows the established pattern (Plan 2); GUI tier list picks up new ids automatically via `list_tiers`.
2. Rejected: a single "deep_tweaks" mega-tier — kills per-tier opt-in/out granularity the UI already ships.
3. Rejected: NVAPI-based driver settings (low-latency mode, prefer-max-performance DRS) — undocumented registry/binary surface, corruption risk, violates safety posture.

## The Tiers

### 1. `power_plan` — self-healing (upgrade, system.rs)
- `apply()`: if Ultimate Performance scheme GUID absent → create it via `powercfg -duplicatescheme e9a42b02-d5df-448d-aa00-03f14749eb61`, parse the returned new GUID, then `PowerSetActiveScheme` to it. Undo blob stores: old active GUID + whether we created the scheme + created GUID.
- `revert()`: restore old active scheme; if we created the scheme, delete it (`powercfg -delete <created-guid>`) so the machine is left exactly as found.
- `is_supported()`: true (apply self-heals; unelevated/failed creation → error surfaced like other tiers).
- Note: daemon already runs elevated (UAC silent), so powercfg succeeds.

### 2. `sys_power_throttling` (new, system.rs or new module)
- `apply()`: HKLM `SYSTEM\CurrentControlSet\Control\Power` → `PowerThrottlingOff` (DWORD) = 1. Undo stores old value (or null-if-absent).
- `revert()`: restore old value / delete if absent.
- Effect: stops the kernel from EcoQoS-throttling background threads system-wide while a game runs (complements per-PID `cpu_ecoqos_bg` which deliberately targets only listed background processes).

### 3. `sys_gamemode` (new, gaming_os.rs)
- `apply()`: HKCU `Software\Microsoft\GameBar` → `AllowAutoGameMode`=1 and `AutoGameModeEnabled`=1. Undo stores prior values (null-if-absent).
- `revert()`: restore. Forces Game Mode scheduling behavior even if the user's global toggle is off, for the duration of the session only.

### 4. `sys_notifications` (new, gaming_os.rs)
- `apply()`: HKCU `SOFTWARE\Microsoft\Windows\CurrentVersion\Notifications\Settings` → `NOC_GLOBAL_SETTING_TOASTS_ENABLED` (DWORD) = 0. Undo prior value.
- `revert()`: restore. Toasts during a fullscreen game cause DWM/compositor churn and alt-tab accidents; suppressed only while a session is active.

### 5. `nvidia_lock_clocks` upgrade (gpu.rs)
- Apply additionally locks memory clocks to factory max via `nvidia-smi -lmc <max>,<max>` (query `clocks.max.memory`). Revert runs `-rgc` then `-rmc`.
- Still factory-spec only; revert restores driver defaults. Keep the existing graphics-clock path and error handling; if `-lmc` unsupported by the driver, apply fails loudly (tier surfaces warning, other tiers unaffected).

### 6. `cpu_background_mode` (new, cpu_bg.rs)
- `apply()`: for each PID in the background set (same discovery as `cpu_priority_bg`), `SetPriorityClass(PROCESS_MODE_BACKGROUND_BEGIN)` → I/O priority → very low, memory priority → very low, CPU priority idle. Skips protected PIDs (reuse existing blacklist).
- `revert()`: `SetPriorityClass(PROCESS_MODE_NORMAL)` on the tracked PIDs (only those still alive).
- Enforce participation: register the id in `ENFORCE_TIERS` (game-agnostic background set, background-side error semantics).

### 7. `fso_disable` (new, gaming_os.rs)
- `apply()`: for each exe in profile, HKCU `Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers`, value name = exe path, data = `~ DISABLEDXMAXIMIZEDWINDOWEDMODE` (merge with existing flags string if present: strip existing `~` prefix, re-prefix combined set). Undo stores prior data (null-if-absent).
- `revert()`: restore prior data / delete value.
- Note: takes effect on next game launch (Windows reads compat flags at process start) — documented in tier description surfaced to the UI.

## What's Left to the Builder (plan decisions)

- Exact module placement (system.rs vs new file) is the implementer's call within `crates/core/src/optimizers/`.
- All tiers need: unit tests with the established override-injection pattern (registry paths injectable where the existing tests do so), clippy-clean, and `valid_tier_ids`/UI tier-list integration via the central optimizer list.
- `config.default.toml` / docs list of tier ids updated; new tiers default to ON in the "High"/"Ultra" presets consistent with their risk class (registry toggles are High-safe).
- Daemon needs no structural change: it iterates the optimizer list and gates on `enabled_tiers`.

## Risks

- `powercfg -duplicatescheme` output parsing is locale-sensitive → parse the returned GUID by regex from stdout (first 36-char GUID match), not by line position.
- Compat-flags string merging is the trickiest bit (preserve user's existing flags) → dedicated tests.
- Everything else mirrors existing proven patterns (reg.rs read/write/delete with undo).
