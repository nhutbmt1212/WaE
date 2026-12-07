# GameBoost Core Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `gameboost-core`, the Rust library holding every optimization tier (snapshot → apply → revert), plus a `gameboostctl` CLI to apply/revert a game profile by hand — the foundation the daemon (Plan 2) and Tauri UI (Plan 3) build on.

**Architecture:** Cargo workspace with `crates/core` (lib: config model, process discovery, `Optimizer` trait, one module per tier) and `crates/ctl` (thin CLI wrapping core). Every tier implements `Optimizer::apply()` returning an undo JSON blob and `revert(undo)` restoring exactly what was snapshotted. System-touching tests run against throwaway processes and a scratch registry key, always reverting in the test.

**Tech Stack:** Rust stable, `windows` crate (windows-rs), `sysinfo`, `serde`/`toml`, `anyhow`, `clap`.

**Spec:** `docs/superpowers/specs/2026-12-07-game-optimizer-design.md`

## Global Constraints

- Windows 11 primary; nothing may assume a specific build (Win10/24H2 degradation via `is_supported()`).
- Anti-goals from spec (verbatim): no overclock/voltage/power-limit changes; no DLL injection or game memory access; no permanent registry edits surviving game exit; no third-party drivers.
- Every `apply()` must return an undo JSON complete enough for `revert()` to restore prior state; `revert()` must be idempotent (reverting twice is not an error).
- Blacklist (`blacklist::is_protected`) must be checked before ANY operation on a process the user configured; protected processes are refused, never touched.
- All registry writes during tests go to `HKCU\Software\GameBoostTest` only, and each test cleans up.
- Edition 2021, toolchain stable-x86_64-pc-windows-msvc, target only `x86_64-pc-windows-msvc` for v1.

## Review Focus

- **Stale PID:** game process exits between discovery and apply → tier must skip that PID and succeed overall, never fail the session. Test in Task 6.
- **Corrupt/missing undo JSON in session log:** `revert_all` must keep reverting remaining tiers and report which failed, never abort on first error. Test in Task 10.
- **Exe path with spaces / non-ASCII:** profile exe matching and GPU-preference registry value names must handle `"C:\Games\My Game\game.exe"`. Test in Task 4 and Task 9.
- **Unknown tier id in profile `enabled_tiers`:** config load ignores it (warn), never errors. Test in Task 2.
- **nvidia-smi missing or failing:** GPU tier reports unsupported / apply error surfaces as tier failure, no panic. Test in Task 9.

---

### Task 1: Workspace scaffold

**Files:**
- Create: `Cargo.toml` (workspace root)
- Create: `crates/core/Cargo.toml`, `crates/core/src/lib.rs`
- Create: `crates/ctl/Cargo.toml`, `crates/ctl/src/main.rs`
- Create: `.gitignore`

**Interfaces:**
- Produces: workspace building with crates `gameboost-core` (lib) and `gameboostctl` (bin); `gameboostctl --help` exits 0.

- [ ] **Step 1: Init git and scaffold workspace**

Root `Cargo.toml`:
```toml
[workspace]
resolver = "2"
members = ["crates/core", "crates/ctl"]
```
`crates/core/Cargo.toml` deps: `windows` (features `Win32_Foundation`, `Win32_System_Threading`, `Win32_System_Registry`, `Win32_System_Power`, `Win32_System_ProcessStatus`, `Win32_Security`), `sysinfo = "0.31"`, `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`, `toml = "0.8"`, `anyhow = "1"`. `crates/ctl` deps: `gameboost-core` (path), `clap = { version = "4", features = ["derive"] }`, `anyhow`.

`crates/core/src/lib.rs` starts as empty module tree placeholder: `pub mod config;` etc. added as tasks land. `crates/ctl/src/main.rs`: clap `Cli` struct with subcommands `apply`, `revert`, `status` that all `todo!()`.

- [ ] **Step 2: Verify build**

Run: `cargo build && cargo run -p gameboostctl -- --help`
Expected: build succeeds, help text prints three subcommands.

- [ ] **Step 3: Commit**

```bash
git init
git add -A
git commit -m "chore: scaffold gameboost workspace (core + ctl)"
```

---

### Task 2: Config model

**Files:**
- Create: `crates/core/src/config.rs`
- Test: `crates/core/tests/config.rs`

**Interfaces:**
- Produces:
```rust
pub struct Config { pub games: Vec<GameProfile>, pub settings: Settings }
pub struct GameProfile { pub name: String, pub exes: Vec<String>, pub enabled_tiers: BTreeSet<String>, pub tier_settings: BTreeMap<String, serde_json::Value> }
pub struct Settings { pub background_processes: Vec<String>, pub suspended_processes: Vec<String>, pub stopped_services: Vec<String> }
impl Config { pub fn load(path: &Path) -> anyhow::Result<Config>; pub fn save(&self, path: &Path) -> anyhow::Result<()>; }
```
- Defaults: `enabled_tiers` empty means all supported tiers enabled.

- [ ] **Step 1: Write failing tests** — `crates/core/tests/config.rs`: (a) TOML round-trip: build `Config` with one profile whose `exes` contains `"C:\\Games\\My Game\\game.exe"`, save to temp file, load, assert equal; (b) unknown tier id: load TOML whose `enabled_tiers = ["cpu_priority", "nonexistent_tier"]` succeeds and keeps both entries; (c) empty `enabled_tiers` field parses to empty set.

- [ ] **Step 2: Run** `cargo test -p gameboost-core --test config` — Expected: FAIL (module missing).

- [ ] **Step 3: Implement** `config.rs` with the structs above, serde `Deserialize`/`Serialize`, `#[serde(default)]` everywhere, `load` via `std::fs::read_to_string` + `toml::from_str`.

- [ ] **Step 4: Run** — Expected: PASS.

- [ ] **Step 5: Commit** — `git add -A && git commit -m "feat(core): TOML config model for game profiles"`

---

### Task 3: Process blacklist

**Files:**
- Create: `crates/core/src/blacklist.rs`
- Test: `crates/core/tests/blacklist.rs`

**Interfaces:**
- Produces: `pub fn is_protected(exe_name: &str) -> bool` and `pub fn protected_names() -> &'static [&'static str]`.
- List (initial, case-insensitive, basename only): `csrss.exe`, `wininit.exe`, `winlogon.exe`, `services.exe`, `lsass.exe`, `smss.exe`, `svchost.exe`, `dwm.exe`, `audiodg.exe`, `system`, `registry`, `memory compression`, `explorer.exe`, `taskhostw.exe`, `fontdrvhost.exe`, `sihost.exe`, `securityhealthservice.exe`, `msmpeng.exe`, `memory`, `idle`.

- [ ] **Step 1: Failing tests** — assert `is_protected("csrss.exe")`, `is_protected("CSRSS.EXE")`, `is_protected("C:\\Windows\\System32\\lsass.exe")` (full path input — match on basename) are true; `is_protected("chrome.exe")`, `is_protected("mygame.exe")` false.

- [ ] **Step 2: Run** — FAIL. **Step 3: Implement** (compare lowercase basename). **Step 4: Run** — PASS.

- [ ] **Step 5: Commit** — `git commit -m "feat(core): protected-process blacklist"`

---

### Task 4: Process discovery

**Files:**
- Create: `crates/core/src/process.rs`
- Test: `crates/core/tests/process.rs`

**Interfaces:**
- Consumes: nothing from core yet.
- Produces:
```rust
pub fn find_game_pids(exes: &[String]) -> Vec<u32>              // match by full path OR basename, case-insensitive
pub fn descendant_pids(roots: &[u32]) -> Vec<u32>               // all descendants via sysinfo parent chains, excludes roots
pub fn exe_basename(pid: u32) -> Option<String>
```

- [ ] **Step 1: Failing tests** — spawn `cmd /c "timeout /t 15"` via `std::process::Command`, get its pid; assert `find_game_pids(&["cmd.exe".into()])` contains it (basename match); `exe_basename(pid) == Some("cmd.exe")`; `descendant_pids` of a pid whose children are none returns empty. Cleanup with `.kill()`.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement** on `sysinfo::System::new_all()` refreshed per call. **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(core): game process discovery by exe path/name"`

---

### Task 5: Optimizer trait + registry helper

**Files:**
- Create: `crates/core/src/optimizer.rs`, `crates/core/src/reg.rs`
- Test: `crates/core/tests/reg.rs`

**Interfaces:**
- Produces:
```rust
pub struct ApplyCtx<'a> { pub game_pids: Vec<u32>, pub background_pids: Vec<u32>, pub profile: &'a GameProfile, pub settings: &'a Settings }
pub trait Optimizer {
    fn id(&self) -> &'static str;
    fn is_supported(&self) -> bool { true }
    fn apply(&self, ctx: &ApplyCtx) -> anyhow::Result<serde_json::Value>;   // returns undo blob
    fn revert(&self, undo: &serde_json::Value) -> anyhow::Result<()>;
}
// reg.rs
pub fn read_dword(hkey: HKEY, path: &str, value: &str) -> anyhow::Result<Option<u32>>;
pub fn write_dword(hkey: HKEY, path: &str, value: &str, data: u32) -> anyhow::Result<()>;
pub fn delete_value(hkey: HKEY, path: &str, value: &str) -> anyhow::Result<()>;   // Ok if absent
pub fn read_sz / write_sz / delete_key  // same shape
```

- [ ] **Step 1: Failing tests** — under `HKCU\Software\GameBoostTest`: write_dword then read_dword round-trips; read of missing value → `Ok(None)`; delete_value of absent value → `Ok(())`; write_sz/read_sz round-trip with value name containing a space (`"test value"`).
- [ ] **Step 2: Run** `cargo test -p gameboost-core --test reg` — FAIL. **Step 3: Implement** via `windows::Win32::System::Registry` (`RegCreateKeyExW`, `RegGetValueW`, `RegSetValueExW`, `RegDeleteValueW`). **Step 4: Run** — PASS. Tests clean up the key.
- [ ] **Step 5: Commit** — `git commit -m "feat(core): Optimizer trait + registry helpers"`

---

### Task 6: CPU optimizers

**Files:**
- Create: `crates/core/src/optimizers/cpu.rs` (one struct per tier: `PriorityOptimizer`, `EcoQosOptimizer`, `AffinityOptimizer`)
- Test: `crates/core/tests/cpu.rs`

**Interfaces:**
- Consumes: `Optimizer`, `ApplyCtx`, `blacklist`.
- Produces: three `Optimizer` impls with ids `"cpu_priority"`, `"cpu_ecoqos"`, `"cpu_affinity"`.
- Undo blobs: `{"entries":[{"pid":123,"old_priority":32}]}`, `{"entries":[{"pid":123,"had_override":false}]}`, `{"entries":[{"pid":123,"old_mask":1048575}]}`.
- `cpu_priority`: apply reads profile `tier_settings["cpu_priority"]["level"]` (`"high"` default, `"realtime"` allowed) → `SetPriorityClass`; blacklist-checked targets only game PIDs. Stale PIDs (process gone) are skipped silently in the entries list.
- `cpu_ecoqos`: `SetProcessInformation` with `ProcessPowerThrottling`, `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` override to *disable* throttling for game PIDs.
- `cpu_affinity`: profile setting `reserved_cores` (list of core indices); game mask = all cores minus reserved… (spec: reserve cores for game means game mask includes only the reserved high cores — set game mask to the listed cores; default `[]` = no change).

- [ ] **Step 1: Failing tests** — spawn long-lived dummy (`cmd /c "ping -n 30 127.0.0.1"`): (a) apply `cpu_priority` with pid → assert `GetPriorityClass` == `HIGH_PRIORITY_CLASS`; revert → `NORMAL_PRIORITY_CLASS`; (b) apply again after killing the dummy → `Ok`, empty entries (stale-PID rule from Review Focus); (c) `apply` with a blacklisted pid in `game_pids` (inject `csrss` pid 0 sentinel — test uses `is_protected` gate directly if real pid unavailable) → error containing "protected". (d) `cpu_ecoqos` apply/revert → `GetProcessInformation` reflects override off/on. (e) affinity: apply with `reserved_cores=[0,1]` → `GetProcessAffinityMask` shows only bits 0-1; revert restores.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(core): CPU priority/EcoQoS/affinity optimizers"`

---

### Task 7: System optimizers

**Files:**
- Create: `crates/core/src/optimizers/system.rs` (`PowerPlanOptimizer`, `TimerResolutionOptimizer`, `RegistryTweakOptimizer`)
- Test: `crates/core/tests/system.rs`

**Interfaces:**
- Consumes: `Optimizer`, `reg`.
- Produces: ids `"power_plan"`, `"timer_resolution"`, `"registry_tweaks"`.
- `power_plan`: enumerate schemes via `PowerEnumerate`/`PowerReadFriendlyName`, snapshot active scheme GUID (`PowerGetActiveScheme`), activate the scheme whose GUID matches `ULTIMATE_PERFORMANCE` (`e9a42b02-d5df-448d-aa00-03f14749eb61`) via `PowerSetActiveScheme`; undo = old GUID; revert re-activates it. If Ultimate plan absent → `is_supported() == false`.
- `timer_resolution`: `NtSetTimerResolution(5000 /*0.5ms*/, TRUE, &mut old)` via `windows` `Win32_System_Threading`; undo = previous `current_resolution`; revert sets it back (with `FALSE` to release, idempotent).
- `registry_tweaks`: one apply covers `HKLM\SYSTEM\CurrentControlSet\Control\PriorityControl\Win32PrioritySeparation = 0x26` and `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\NetworkThrottlingIndex = 0xFFFFFFFF` and `SystemProfile\SystemResponsiveness = 10`; undo = `{name: old_value_or_null}` per value; revert restores old or deletes if it was absent.

- [ ] **Step 1: Failing tests** — (a) `registry_tweaks`: read `Win32PrioritySeparation` before, apply, assert value == 0x26, revert, assert equal to before (tests must run elevated; if not elevated, test asserts `is_supported()` gate and `#[ignore]`s the mutation part — check with `IsUserAnAdmin`). (b) `power_plan`: apply → active scheme GUID == Ultimate; revert → original GUID restored. (c) `timer_resolution` apply/revert twice → no error both times (idempotency rule).
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: Run** — PASS (elevated) / mutation parts `#[ignore]`d with reason printed.
- [ ] **Step 5: Commit** — `git commit -m "feat(core): power plan, timer resolution, registry system tweaks"`

---

### Task 8: RAM optimizers

**Files:**
- Create: `crates/core/src/optimizers/ram.rs` (`WorkingSetTrimmer`)
- Test: `crates/core/tests/ram.rs`

**Interfaces:**
- Consumes: `Optimizer`, `blacklist`.
- Produces: id `"ram_trim"`: `EmptyWorkingSet` on every `background_pids` pid that is not protected. Undo blob `{"trimmed_pids":[...]}` (working sets restore naturally; revert is a no-op returning Ok — documented in the module).

- [ ] **Step 1: Failing tests** — spawn dummy cmd, put its pid in `background_pids`, apply → Ok and `trimmed_pids` contains it; a protected pid in the list is excluded from result. Apply twice → Ok (idempotent).
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(core): background working-set trimmer"`

---

### Task 9: GPU optimizers

**Files:**
- Create: `crates/core/src/optimizers/gpu.rs` (`GpuPreferenceOptimizer`, `NvidiaOptimizer`)
- Test: `crates/core/tests/gpu.rs`

**Interfaces:**
- Consumes: `Optimizer`, `reg`.
- Produces: ids `"gpu_preference"`, `"nvidia_drs"`, `"nvidia_lock_clocks"`.
- `gpu_preference`: for each profile exe path, `HKCU\SOFTWARE\Microsoft\DirectX\UserGpuPreferences`, value name = full exe path string, set data `"GpuPreference=2;"`; undo = old value or absent-flag; revert restores/deletes.
- `nvidia_drs` and `nvidia_lock_clocks`: locate `nvidia-smi.exe` at `C:\Windows\System32\nvidia-smi.exe` then `C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe`; if absent → `is_supported() == false`. DRS: `nvidia-smi --dry-run` not available → implement as invoking `nvidia-smi -gpus=1` presence check for v1 apply = run `nvidia-smi -lgc <max>,<max>` capped by `nvidia-smi --query-gpu=clocks.max.graphics --format=csv,noheader,nounits` (factory spec cap, per anti-goal); revert = `nvidia-smi -rgc`. `nvidia_drs` in v1 is a stub that returns unsupported (real DRS profile writing deferred to Plan 2).

- [ ] **Step 1: Failing tests** — (a) `gpu_preference` with exe `"C:\\Games\\My Game\\game.exe"`: apply → read_dword-equivalent read_sz shows `"GpuPreference=2;"` under that name; revert → value absent again. (b) `NvidiaOptimizer` on a machine without nvidia-smi (force path list empty via test constructor taking explicit path: `NvidiaOptimizer::with_smi_path(Option<PathBuf>)`) → `is_supported() == false` and apply returns tier-unsupported error, no panic (Review Focus rule).
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(core): GPU preference + NVIDIA clock-lock optimizers"`

---

### Task 10: Session orchestrator + CLI

**Files:**
- Create: `crates/core/src/session.rs`, `crates/core/src/registry_map.rs` (id → Optimizer instance list)
- Modify: `crates/ctl/src/main.rs`
- Test: `crates/core/tests/session.rs`

**Interfaces:**
- Consumes: everything above.
- Produces:
```rust
pub fn all_optimizers() -> Vec<Box<dyn Optimizer>>;   // ordered: cpu → gpu → ram → system
pub struct Session { /* applied tiers + undo blobs + profile name + timestamp */ }
impl Session {
    pub fn start(profile: &GameProfile, settings: &Settings) -> anyhow::Result<Session>;
    pub fn revert_all(&mut self) -> Vec<(String, String)>;   // (tier_id, error) for failed reverts only
    pub fn applied_tiers(&self) -> &[String];
    pub fn to_json(&self) -> serde_json::Value;              // for daemon persistence in Plan 2
    pub fn from_json(v: &serde_json::Value) -> anyhow::Result<Session>;
}
```
- `Session::start`: resolve game pids (`process::find_game_pids` + `descendant_pids`), enumerate `all_optimizers()`, skip ids not in `enabled_tiers` (empty set = all supported), skip `is_supported() == false`, call `apply` in order, collect undo blobs. Unsupported/missing tier ids: warn, continue.
- CLI: `gameboostctl apply --config <path.toml> --game <name>` runs `Session::start`, prints applied tier ids, writes session JSON to `gameboost-session.json` in cwd; `revert` reads that file, calls `revert_all`, prints failures; `status` lists optimizers with `is_supported()`.

- [ ] **Step 1: Failing tests** — spawn dummy cmd; profile `exes=["cmd.exe"]`, `enabled_tiers={"cpu_priority"}`; (a) `Session::start` → `applied_tiers() == ["cpu_priority"]`, dummy has High priority; (b) corrupt the undo JSON of one entry, insert a second tier in the session JSON, `revert_all` returns the corrupt tier in failures but still reverts the good one (Review Focus rule); (c) `to_json`/`from_json` round-trip preserves `applied_tiers`.
- [ ] **Step 2: Run** `cargo test -p gameboost-core --test session` — FAIL.
- [ ] **Step 3: Implement** `session.rs` + `registry_map.rs`; wire CLI subcommands (replace `todo!()`s).
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Manual smoke test** — `cargo run -p gameboostctl -- status` lists tiers; create `examples/demo-profile.toml` targeting `notepad.exe`, open notepad, `apply`, confirm priority in Task Manager, `revert`, confirm normal.
- [ ] **Step 6: Commit** — `git commit -m "feat(core): session orchestrator + gameboostctl CLI"`

---

## Self-review notes

- Spec coverage: this plan intentionally covers **core foundation only** (Tasks 1–10). Remaining spec tiers (`core parking`, background `EcoQoS`/`suspend`, service stop, MMCSS, GameDVR, memory compression, real `nvidia_drs`) are same-pattern `Optimizer` impls scheduled as the first tasks of Plan 2; daemon/watchdog/UI are Plans 2–3 per the agreed breakdown.
- No gaps found against Plan-1 scope; undo-blob shapes are pinned in task Interfaces so daemon persistence (Task 10 `to_json`) stays type-stable.
