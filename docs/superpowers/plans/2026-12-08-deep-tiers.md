# Deep Optimization Tiers (Plan 4) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add 5 new optimizer tiers + upgrade 2 existing ones so the optimization set reaches the remaining OS-level headroom (power scheme, power throttling, Game Mode, toasts, VRAM clocks, background I/O priority, fullscreen optimizations).

**Architecture:** All work is `Optimizer`-trait implementations in `gameboost-core` following the existing apply→undo-JSON→revert contract. `registry_map::all_optimizers()` is the single registration point; the daemon and the UI tier list pick new ids up automatically. No daemon/UI structural changes.

**Tech Stack:** Rust 2021, windows-rs 0.58, existing `gameboost_core::reg` helpers, `nvidia-smi` subprocess.

**Spec:** docs/superpowers/specs/2026-12-08-deep-optimization-design.md

## Global Constraints

- NEVER overclock or change voltage/power limits; clocks use factory-max values only (spec hard constraint "đừng hỏng CPU và GPU").
- Every tier implements `crate::optimizer::Optimizer` (`id/is_supported/apply/revert`); apply returns `serde_json::Value` undo blob; revert must restore the exact prior state including delete-when-absent.
- Registry access via existing `crate::reg::{read_dword, write_dword, delete_value, read_sz, write_sz}` — no new registry code paths.
- Protected-PID blacklist: background tiers reuse `super::cpu::is_protected_pid(pid)` and stale-PID silent skip, exactly as `cpu_bg.rs` does.
- New tier IDs (exact strings): `sys_power_throttling`, `sys_gamemode`, `sys_notifications`, `cpu_background_mode`, `fso_disable`.
- Registration order in `all_optimizers()`: new system tiers after `sys_suspend_bg`; `cpu_background_mode` after `cpu_ecoqos_bg`; `fso_disable` after `sys_gamemode`-group. Total becomes 23 optimizers.
- No preset mechanism exists in config (`enabled_tiers` is a per-game BTreeSet the user ticks in the UI) — do not invent one.
- Tests must not touch live HKLM/HKCU game-related values: use the established override-injection pattern (constructor-with-paths like `GameDVROptimizer::with_paths`) or test pure helpers only; daemon-dependent flaky tests are forbidden.
- Clippy clean, zero warnings, all workspace tests pass at every task end.

## Review Focus

1. **Locale-dependent `powercfg -duplicatescheme` parsing** — a non-English Windows prints localized text; expect: GUID extracted by regex (first 36-char GUID-shaped match), not line position. Test: `parse_created_scheme_guid` unit test with a localized-looking sample string.
2. **Compat-flags string merging for `fso_disable`** — an exe that already has other compat flags must keep them; expect: existing data parsed, `DISABLEDXMAXIMIZEDWINDOWEDMODE` added, `~` prefix preserved exactly once. Test: `merge_compat_flags_*` pure-helper tests (add-when-absent, idempotent-when-present, preserves other flags).
3. **Revert-with-absent-prior-value** — every new registry tier must delete the value on revert when it was absent before (not write 0, which changes behavior permanently). Test: each tier's undo round-trip test asserts delete-on-null.
4. **Partial-apply atomicity in `nvidia_lock_clocks`** — `-lgc` succeeds but `-lmc` fails: expect apply returns Err and undo blob records the graphics lock so revert still resets it; test the undo-blob shape decision in code review.
5. **`cpu_background_mode` on a dead PID / protected PID** — expect: protected skipped silently before OpenProcess, stale-PID errors skipped silently (same pattern as `cpu_bg.rs:24-40`); no error for background-set churn. Test: blacklist helper reuse asserted; revert on stale PID is a no-op.

---

### Task 1: `power_plan` self-healing scheme creation

**Files:**
- Modify: `crates/core/src/optimizers/system.rs` (PowerPlanOptimizer + free fns)
- Test: `crates/core/tests/system.rs`

**Interfaces:**
- Consumes: existing `ultimate_performance_exists()`, `get_active_scheme()`, `set_active_scheme()` in system.rs.
- Produces: `pub fn parse_created_scheme_guid(stdout: &str) -> Option<String>` — free function, extracts first GUID-shaped 36-char match from `powercfg -duplicatescheme` stdout; used by apply and unit-tested.

- [ ] **Step 1: Write failing tests** in `crates/core/tests/system.rs`:
  - `parse_created_scheme_guid_extracts_guid_from_output`: input `"Power Scheme GUID: 11111111-2222-3333-4444-555555555555 (Ultimate Performance)"` (plus a localized-text variant line) → `Some("11111111-2222-3333-4444-555555555555")`.
  - `parse_created_scheme_guid_returns_none_on_garbage`: `"không có gì ở đây"` → None.
  - `power_plan_apply_creates_scheme_when_missing`: integration test marked `#[ignore]` (elevated, machine-modifying) — set UP scheme absent is untestable safely; instead test the documented behavior that apply succeeds on the dev machine and revert restores the prior GUID (existing pattern of the machine-dependent tests in this file, also `#[ignore]`).
- [ ] **Step 2: Run** `cargo test -p gameboost-core --test system` → new parse tests FAIL (function missing), existing pass.
- [ ] **Step 3: Implement** in system.rs: rewrite `PowerPlanOptimizer::apply` — if `!ultimate_performance_exists()`, run `powercfg -duplicatescheme e9a42b02-d5df-448d-aa00-03f14749eb61` (CREATE_NO_WINDOW), parse GUID via the new helper; undo blob `{"old_scheme_guid": ..., "created_scheme": bool, "created_guid": Option<String>}`; set active. `revert`: restore old GUID; if `created_scheme` true, run `powercfg -delete <created_guid>` AFTER restoring. `is_supported()` → true.
- [ ] **Step 4: Run** full core test suite → PASS (ignored tests documented in report).
- [ ] **Step 5: Commit** `feat(core): power_plan self-heals missing Ultimate Performance scheme`.

### Task 2: Registry toggle tiers — `sys_power_throttling`, `sys_gamemode`, `sys_notifications`

**Files:**
- Modify: `crates/core/src/optimizers/gaming_os.rs` (add three structs + factories with injectable paths)
- Test: `crates/core/tests/gaming_os.rs`

**Interfaces:**
- Consumes: `crate::reg::{read_dword, write_dword, delete_value}`, existing `GameDVROptimizer::with_paths` injection pattern.
- Produces: three `Optimizer` impls with exact ids (Global Constraints); each struct gets `with_path(path: &'static str, value: &'static str)`-style factory for tests (exact factory shape: `fn with_paths(...) -> Self` mirroring GameDVROptimizer).

- [ ] **Step 1: Write failing tests** in `crates/core/tests/gaming_os.rs`, one apply/revert round-trip per tier using injected paths + a scratch HKCU key:
  - `power_throttling_round_trip`: apply writes 1, undo captures old (or null), revert restores old value; when value absent before, revert deletes it (assert read → None).
  - `gamemode_round_trip`: both values `AllowAutoGameMode`, `AutoGameModeEnabled` written 1 on apply, restored on revert (test with one injected path covering the shared mechanism, assert both ids written in apply by reading both).
  - `notifications_round_trip`: `NOC_GLOBAL_SETTING_TOASTS_ENABLED` written 0 on apply, restored/deleted on revert.
  - `new_tier_ids_registered`: assert `all_optimizers()` contains the three exact id strings (integration test in same file or registry_map test).
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement**:
  - `PowerThrottlingOptimizer`: HKLM `SYSTEM\CurrentControlSet\Control\Power` → `PowerThrottlingOff` = 1.
  - `GameModeOptimizer`: HKCU `Software\Microsoft\GameBar` → `AllowAutoGameMode` = 1 AND `AutoGameModeEnabled` = 1 (one undo blob, both values).
  - `NotificationsOptimizer`: HKCU `SOFTWARE\Microsoft\Windows\CurrentVersion\Notifications\Settings` → `NOC_GLOBAL_SETTING_TOASTS_ENABLED` = 0.
  - All: null-if-absent undo semantics, delete-on-null revert (Review Focus 3).
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(core): add sys_power_throttling, sys_gamemode, sys_notifications tiers`.

### Task 3: `nvidia_lock_clocks` — add VRAM clock lock

**Files:**
- Modify: `crates/core/src/optimizers/gpu.rs`
- Test: `crates/core/tests/gpu.rs` (if exists; else `crates/core/tests/` module the file's tests already use)

**Interfaces:**
- Consumes: existing `NvidiaOptimizer::run_smi`, `with_smi_path`, `query_max_graphics_clock`.
- Produces: `fn query_max_memory_clock(&self) -> Result<u32>` (same parse shape, field `clocks.max.memory`); apply undo blob gains `"locked_mem": u32`.

- [ ] **Step 1: Write failing tests** (pure-parse level, no GPU in CI): with a fake smi path the machine tests are `#[ignore]`; add a test that the apply undo blob of a mocked run records both `locked_max` and `locked_mem` — follow however the existing gpu tests mock `run_smi`; if there is no mocking seam, add `#[cfg(test)] fn run_smi_for_test` seam or test only `query_max_memory_clock` parsing via a injected-output helper `parse_max_clock(output: &str) -> Result<u32>` extracted from `query_max_graphics_clock` (DRY: both clock queries share it).
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement**: extract shared `parse_max_clock`; add `query_max_memory_clock` (`--query-gpu=clocks.max.memory`); apply runs `-lgc` then `-lmc`; if `-lmc` fails AFTER `-lgc` succeeded, undo blob still carries the graphics-lock info and apply returns Err (Review Focus 4 — revert will `-rgc`); revert runs `-rgc` then `-rmc` (each best-effort, errors surfaced).
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(core): nvidia_lock_clocks also locks memory clocks to factory max`.

### Task 4: `cpu_background_mode` — background I/O + memory priority

**Files:**
- Modify: `crates/core/src/optimizers/cpu_bg.rs` (add third optimizer), `crates/core/src/session.rs` (ENFORCE_TIERS), `crates/core/src/registry_map.rs` (register)
- Test: `crates/core/tests/cpu_bg.rs` (extend existing cpu_bg tests file if present; else tests module pattern of that crate)

**Interfaces:**
- Consumes: `super::cpu::is_protected_pid`, stale-PID skip pattern, `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, ...)`; `ctx.background_pids`.
- Produces: `BackgroundModeOptimizer` id `"cpu_background_mode"`; registered in `all_optimizers()` right after `cpu_ecoqos_bg`; added to `ENFORCE_TIERS` in session.rs (background-side semantics: enforce errors log-and-continue).

- [ ] **Step 1: Write failing tests**: `background_mode_undo_shape`: apply over an empty pid list → `{"entries": []}`; revert of that blob → Ok. Plus `background_mode_registered_and_enforced`: id in `all_optimizers()` and in `ENFORCE_TIERS` (expose `ENFORCE_TIERS` via `pub(crate) const` if needed for the test — implementer's call, keep test in-crate if it stays private).
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement**: apply — per background PID: blacklist check → OpenProcess → `SetPriorityClass(handle, PROCESS_MODE_BACKGROUND_BEGIN)` → verify via `GetPriorityClass` → entry `{"pid", "old_priority"}`. revert — per entry: reopen, `SetPriorityClass(PROCESS_CREATION_FLAGS(old_priority))` (note: leaving BACKGROUND mode requires `PROCESS_MODE_BACKGROUND_END` first then restore old class — implement as: `SetPriorityClass(PROCESS_MODE_BACKGROUND_END)` then restore old priority; stale PIDs skipped silently).
- [ ] **Step 4: Run** workspace tests → PASS.
- [ ] **Step 5: Commit** `feat(core): cpu_background_mode drops background I/O+memory priority during games`.

### Task 5: `fso_disable` — per-exe fullscreen optimizations off

**Files:**
- Modify: `crates/core/src/optimizers/gaming_os.rs`
- Test: `crates/core/tests/gaming_os.rs`

**Interfaces:**
- Consumes: `reg::{read_sz, write_sz, delete_value}`, HKCU, `ctx.profile.exes`.
- Produces: `FsoDisableOptimizer` id `"fso_disable"`; free pure fns (unit-test surface):
  - `pub fn merge_compat_flags(existing: Option<&str>) -> String` — returns flags string with `~ DISABLEDXMAXIMIZEDWINDOWEDMODE` appended, preserving existing flags; `~` appears exactly once at the front.
  - `pub fn strip_fso_flag(flags: &str) -> String` — inverse, for analysis (used in tests; apply stores raw undo so revert needs no parsing).

- [ ] **Step 1: Write failing tests**:
  - `merge_flags_when_absent`: `merge_compat_flags(None)` == `"~ DISABLEDXMAXIMIZEDWINDOWEDMODE"`.
  - `merge_flags_preserves_existing`: `merge_compat_flags(Some("~ HIGHDPIAWARE"))` == `"~ HIGHDPIAWARE DISABLEDXMAXIMIZEDWINDOWEDMODE"`; `merge_compat_flags(Some("RUNASADMIN"))` == `"~ RUNASADMIN DISABLEDXMAXIMIZEDWINDOWEDMODE"`.
  - `merge_flags_idempotent`: input already containing the flag → unchanged.
  - `fso_round_trip`: injected-path scratch test — apply writes merged string per exe, undo stores prior raw value (null-if-absent), revert restores/deletes raw value.
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement**: apply — for each exe in profile: read existing `HKCU\Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers\<exe>`, store in undo, write `merge_compat_flags(existing)`. revert — restore prior raw value / delete when null.
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(core): fso_disable disables fullscreen optimizations per game exe`.

### Task 6: Registration, UI tier list, docs verification

**Files:**
- Modify: `crates/core/src/registry_map.rs` (final order + doc comment count)
- Test: `crates/core/tests/registry_map.rs` (or wherever existing all_optimizers tests live)

**Interfaces:**
- Consumes: everything from Tasks 1-5.
- Produces: `all_optimizers()` with 23 entries; doc comment updated; UI needs NO change (verify only).

- [ ] **Step 1: Write failing test**: `all_optimizers_has_23_unique_ids` — length 23, ids unique, contains all five new ids plus `power_plan`.
- [ ] **Step 2: Run** → FAIL (or PASS partially if earlier tasks already registered — in that case the test documents the invariant; fix count/ordering drift it reveals).
- [ ] **Step 3: Fix registry_map order/comments per Global Constraints.**
- [ ] **Step 4: Run full workspace** `cargo test --workspace` + `cargo clippy --workspace -- -D warnings` → PASS; rebuild UI `list_tiers` path unaffected (no code change; note in report).
- [ ] **Step 5: Commit** `chore(core): register deep-tier optimizers in canonical order (23 tiers)`.

### Task 7: End-to-end smoke on the real machine

**Files:** none committed — evidence report only.

- [ ] **Step 1:** Build release, kill any running gameboost processes first (locked-exe gotcha).
- [ ] **Step 2:** Elevated: run the new tiers against a scratch config with a smoke exe; verify: power scheme switches to Ultimate Performance (created if needed) and reverts; `PowerThrottlingOff` written/deleted; GameBar values restored; toasts value restored; `nvidia-smi -q -d CLOCK` shows locked clocks then reset (`-rgc -rmc`); background smoke process gets `PROCESS_MODE_BACKGROUND_BEGIN` and reverts; compat flag written for smoke exe then deleted.
- [ ] **Step 3:** Verify machine left clean (no leftover registry values, original power scheme active, clocks reset, 0 gameboost* processes) — write evidence to the SDD workspace report file; no commit.
