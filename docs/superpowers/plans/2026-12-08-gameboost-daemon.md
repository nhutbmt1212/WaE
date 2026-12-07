# GameBoost Plan 2 — Daemon, Watchdog, Remaining Tiers

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Daemon tự phát hiện game, áp/duy trì/hoàn nguyên tối ưu tự động (kể cả khi daemon bị kill — watchdog), qua đó hoàn tất toàn bộ 21 tầng tối ưu của spec trừ GUI.

**Architecture:** Crate mới `crates/daemon` (bin `gameboost-daemon`) dùng `gameboost-core`: watcher poll 1s (tái dùng `sysinfo::System`), `Session::start/enforce/revert_all` với session file `gameboost-session.json` làm disk snapshot + boot restore. Watchdog là subcommand của cùng binary, giữ handle SYNCHRONIZE tới daemon; daemon chết → watchdog load session file, revert, xóa file. IPC named pipe `\\.\pipe\gameboost-daemon` cho kill-switch. Autostart qua `schtasks` RL HIGHEST.

**Tech Stack:** Rust, windows-rs 0.58 (thêm features Win32_System_Services, Win32_System_Pipes, Win32_Storage_FileSystem khi cần), sysinfo, ntdll externs (NtSuspendProcess, NtResumeProcess, NtSetSystemInformation), PowerWriteACValueIndex, SCM API, serde_json.

**Spec:** docs/superpowers/specs/2026-12-07-game-optimizer-design.md (Anti-goals + An toàn vận hành là ràng buộc tối thượng)

## Rulings kế thừa (builder quyết — người dùng có thể phản biện)

1. **`nvidia_drs` (tầng #10) KHÔNG làm trong Plan 2**: người dùng có 1 GPU (RTX 5060), `nvidia-smi -lgc` (đã có) đã phủ mục tiêu chống downclock; ghi profile DRS cần binding NvAPI bên thứ ba chưa ổn định. Id `nvidia_drs` không xuất hiện trong `all_optimizers()`. Chi phí nếu sai: thiếu "prefer maximum performance" cho máy multi-GPU tương lai — thêm sau không phá gì.
2. **Interrupt routing (tầng #7) dời sau Plan 2**: spec mặc định TẮT vì "cần test"; đụng `Interrupt Management\Affinity Policy` rủi ro cao, không có test được trên máy ảo. Chi phí nếu sai: một tầng tối ưu nhỏ bị lùi.
3. **Enforce = pid-dedupe**: `Session::enforce()` chỉ apply cho pid CHƯA có trong undo blob của tier đó rồi merge entry mới vào blob cũ — bắt buộc, nếu không re-apply sẽ ghi đè `old_priority`/`old_mask` bằng giá trị đã boost và revert sẽ khôi phục SAI trạng thái.
4. **Watchdog cơ chế**: watchdog mở handle SYNCHRONIZE tới pid daemon + `WaitForSingleObject` — không Job Object (đơn giản hơn, handle không bị PID-reuse). Daemon được revert sạch sẽ phải XÓA session file TRƯỚC khi kill watchdog (thứ tự này là hợp đồng).
5. **Tầng nền target**: `cpu_priority_bg` = BELOW_NORMAL_PRIORITY_CLASS; `cpu_ecoqos_bg` = ÉP EcoQoS BẬT (ControlMask+StateMask có EXECUTION_SPEED — ngược với override cho game).
6. **`ram_memcompress` shell ra `powershell.exe Get-MMAgent`/`Disable-MMAgent -mc`/`Enable-MMAgent -mc`** — không dùng WMI binding; dịch đổi trạng thái bằng system tool, nằm ngoài process, hoàn nguyên được.
7. **Tầng dừng dịch vụ có timeout 10s**: dịch vụ không dừng được → ghi lỗi, KHÔNG chặn các dịch vụ khác; revert thử `Start` lại bất kể.

## Global Constraints

- **Anti-goals spec (verbatim):** KHÔNG overclock/voltage/power-limit/fan; KHÔNG inject DLL/code, không đọc/ghi bộ nhớ game; KHÔNG registry tweak vĩnh viễn sống sót sau thoát game; KHÔNG driver bên thứ ba.
- **Blacklist cứng** (`crates/core/src/blacklist.rs::is_protected`): gate TRƯỚC mọi OpenProcess/động tác process; tầng nào đụng service thì từ chối tên trong `protected_names()` (khớp tên không phân biệt hoa thường, bỏ qua phân biệt `.exe`).
- Stale PID (ERROR_INVALID_PARAMETER=87) → bỏ qua êm; access-denied trên pid KHÔNG protected → error kèm pid (không skip câm).
- Snapshot TRƯỚC KHI sửa; revert idempotent; undo blob shape pin ở từng task (Plan 2 tiếp tục schema `{"profile_name","timestamp","applied":[{"tier","undo"}]}`).
- Zero compiler warning + zero clippy warning (`cargo clippy --all-targets` toàn workspace); file nào sửa/có mới phải có trailing newline.
- Test elevation-gated (HKLM/Power/SCM/MMAgent) dùng `#[test] #[ignore = "requires elevation (...)"]` — chạy unelevated phải FAIL TO.
- Toàn bộ suite pass ở runner SONG SONG mặc định (không `--test-threads=1`).
- Không thêm dependency mới ngoài: không gì (ntdll extern thủ công như Plan 1; SCM/Pipe/Power qua windows-rs features có sẵn).

## Review Focus

1. **Process bị suspend rồi tự thoát giữa chừng** — revert `sys_suspend_bg` gặp pid chết phải skip êm, không treo, không error. → Test trong Task 2.
2. **Enforce ghi đè undo cũ** — re-apply sau khi pid đã boost không được phép thay `old_priority` thành giá trị đã boost. → Test trong Task 7 (booster hai lần, revert vẫn về NORMAL).
3. **Daemon bị kill khi game đang chạy** — watchdog phải revert và xóa session file trong ≤5s; session file sạch sau đó. → Test trong Task 9 (chỉ phần load+revert từ file; kill thật là smoke thủ công).
4. **Dịch vụ không dừng được (timeout/phụ thuộc)** — không chặn dịch vụ khác trong cùng lần apply; revert vẫn cố start lại cả những cái đã stop. → Test trong Task 3.
5. **Core parking revert phải về giá trị CŨ, không phải blanket 100%** — snapshot trước, kể cả khi máy đang park 50%. → Test elevation-gated trong Task 5.

---

### Task 1: Tầng nền CPU — `cpu_priority_bg` + `cpu_ecoqos_bg`

**Files:**
- Create: `crates/core/src/optimizers/cpu_bg.rs`
- Modify: `crates/core/src/optimizers/mod.rs` (+`pub mod cpu_bg;`)
- Test: `crates/core/tests/cpu_bg.rs`

**Interfaces:**
- Consumes: `Optimizer`, `ApplyCtx` (`background_pids`), `blacklist::is_protected`, `exe_basename` — như `cpu.rs`/`ram.rs` đã dùng.
- Produces: id `"cpu_priority_bg"` — `SetPriorityClass(BELOW_NORMAL_PRIORITY_CLASS)` trên từng `background_pids`; undo `{"entries":[{"pid":N,"old_priority":N}]}`. Id `"cpu_ecoqos_bg"` — `SetProcessInformation(ProcessPowerThrottling)` với ControlMask=`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`, StateMask=`PROCESS_POWER_THROTTLING_EXECUTION_SPEED` (ÉP throttle BẬT); undo `{"entries":[{"pid":N,"had_override":bool,"old_control_mask":N,"old_state_mask":N}]}`. Cả hai: protected → skip (không error); stale pid → skip; access-denied pid thường → error kèm pid.

- [ ] **Step 1: Test fail** — `tests/cpu_bg.rs`: spawn `cmd` ChildGuard (mẫu `tests/cpu.rs`), pid vào `background_pids`; (a) apply `cpu_priority_bg` → priority == BELOW_NORMAL; revert → về NORMAL; (b) apply `cpu_ecoqos_bg` → GetProcessInformation thấy ControlMask+StateMask đều có EXECUTION_SPEED; revert với old-style blob (chỉ `had_override:false`) vẫn clear override; (c) pid 4 (System) → error kèm "4", KHÔNG skip.
- [ ] **Step 2:** `cargo test -p gameboost-core --test cpu_bg` → FAIL (module chưa có).
- [ ] **Step 3: Implement** — clone pattern `cpu.rs` (ensure_not_protected, is_stale_pid_error, verify post-set).
- [ ] **Step 4:** PASS + suite toàn workspace pass song song.
- [ ] **Step 5:** `git commit -m "feat(core): background CPU priority + forced EcoQoS tiers"`

### Task 2: Suspend process nền — `sys_suspend_bg`

**Files:**
- Create: `crates/core/src/optimizers/suspend.rs`
- Modify: `crates/core/src/optimizers/mod.rs`
- Test: `crates/core/tests/suspend.rs`

**Interfaces:**
- Consumes: như Task 1; ntdll extern `NtSuspendProcess`/`NtResumeProcess` (extern "system", HANDLE, NTSTATUS — thủ công như `NtSetTimerResolution` ở `system.rs`).
- Produces: id `"sys_suspend_bg"` — suspend từng pid trong `background_pids`; undo `{"entries":[{"pid":N}]}` (một pid bị suspend ĐÚNG MỘT LẦN — nếu process đã tự suspended trước đó, không ghi entry); revert = `NtResumeProcess` từng pid, pid chết → skip êm (Review Focus #1). Protected → skip; access-denied thường → error.

- [ ] **Step 1: Test fail** — spawn 2 `cmd`; (a) apply → cả hai không tự chạy được (kiểm tra qua `NtQuerySystemInformation`? KHÔNG — kiểm tra gián tiếp: process vẫn tồn tại trong sysinfo nhưng CPU time không đổi sau 300ms; assert đủ: apply Ok + entries có pid + revert Ok); (b) pid 4 → error; (c) revert với entry pid đã chết → Ok (skip êm). Với cmd bị suspend, ping vẫn hoàn tất sau resume — assert process còn sống sau revert.
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(core): background process suspend/resume tier"`

### Task 3: Dừng dịch vụ — `sys_services`

**Files:**
- Create: `crates/core/src/optimizers/services.rs`
- Modify: `crates/core/src/optimizers/mod.rs`
- Test: `crates/core/tests/services.rs`

**Interfaces:**
- Consumes: windows-rs `Win32_System_Services` (OpenSCManagerW, OpenServiceW, QueryServiceStatus, ControlService SERVICE_CONTROL_STOP, StartServiceW, CloseServiceHandle); `Settings.stopped_services` (tên dịch vụ, không có `.exe`).
- Produces: id `"sys_services"` — với MỖI tên: từ chối nếu khớp protected (không phân biệt hoa thường, `.exe` optional); `QueryServiceStatus` snapshot `dwCurrentState` TRƯỚC; chỉ ghi entry nếu state là SERVICE_RUNNING; `ControlService(STOP)`; đợi ≤10s tới SERVICE_STOPPED — timeout → ghi lỗi vào danh sách lỗi (tiếp tục dịch vụ kế — Review Focus #4). Undo `{"entries":[{"service":"SysMain","was_running":true}]}`. Revert: `StartServiceW` từng cái `was_running`, lỗi start → trả về trong failures (không panic).

- [ ] **Step 1: Test fail** — (a) tên dịch vụ rỗng trong settings → undo `{"entries":[]}`, Ok; (b) tên khớp protected (vd `"services"`) → BỊ BỎ (không entry, không error); (c) dịch vụ không tồn tại (`"GameBoostNoSvc"`) → error kèm tên, không panic; (d) elevation-gated `#[ignore]`: stop+start `"SysMain"` round-trip — snapshot was_running, apply, query = STOPPED, revert, query = RUNNING.
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS (a–c song song được; chỉ (d) ignore). **Step 5:** `git commit -m "feat(core): background service stop/start tier"`

### Task 4: RAM sâu — `ram_standby` + `ram_memcompress`

**Files:**
- Create: `crates/core/src/optimizers/ram_deep.rs`
- Modify: `crates/core/src/optimizers/mod.rs`
- Test: `crates/core/tests/ram_deep.rs`

**Interfaces:**
- Consumes: ntdll extern `NtSetSystemInformation` (SystemMemoryListInformation=80; command `MemoryPurgeStandbyList` = 4 — DWORD buffer, cần privilege `SeProfileSingleProcessPrivilege`: enable qua OpenProcessToken/AdjustTokenPrivileges).
- Produces: id `"ram_standby"` — apply = purge standby list; undo `{"purged":true}`; revert = no-op trả Ok (dữ liệu standby tự hồi — ghi doc comment); `is_supported()` = privilege cấp được (cache bool once). Id `"ram_memcompress"` — apply = snapshot `Get-MMAgent -mc` (shell `powershell -NoProfile -Command (Get-MMAgent).MemoryCompression`, parse `True/False`); nếu đã False → undo `{"was_enabled":false}` không đổi; nếu True → `Disable-MMAgent -mc`, undo `{"was_enabled":true}`; revert: `Enable-MMAgent -mc` chỉ khi `was_enabled:true`. `is_supported()` = `powershell` tìm thấy trong PATH.

- [ ] **Step 1: Test fail** — (a) `ram_standby` apply/revert Ok (không crash kể cả unelevated: privilege enable fail → error rõ ràng có chữ "privilege"; elevation-gated test `#[ignore]`: unelevated chạy phải FAIL TO bằng assert `is_elevated()` như `tests/system.rs`); (b) `ram_memcompress` revert với undo `{"was_enabled":false}` → Ok và KHÔNG shell ra powershell (không thể assert không shell — assert Ok + idempotent); (c) undo blob shape khớp đúng các key trên.
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(core): standby list purge + memory compression toggle tiers"`

### Task 5: Core parking — `cpu_core_parking`

**Files:**
- Create: `crates/core/src/optimizers/parking.rs`
- Modify: `crates/core/src/optimizers/mod.rs`
- Test: `crates/core/tests/parking.rs`

**Interfaces:**
- Consumes: windows-rs `Win32_System_Power` (`PowerReadACValueIndex`/`PowerWriteACValueIndex`, GUID by-name structs đã có ở `system.rs`); GUID nhóm SUB_PROCESSOR `54533251-82be-4824-96c1-47b60b740d00`, GUID giá trị "core parking min cores" `0cc5b647-c1df-4637-891a-dec35c318583` (định nghĩa `GUID` thủ công từ chuỗi như PowerPlanOptimizer đã làm).
- Produces: id `"cpu_core_parking"` — apply: đọc giá trị hiện hành (index %) cho scheme ACTIVE hiện tại, snapshot; ghi 100 (unpark toàn bộ); refresh scheme (`PowerSetActiveScheme` về chính nó nếu API không tự refresh). Undo `{"old_min_cores":N}`. Revert: ghi lại ĐÚNG `old_min_cores` (Review Focus #5 — không blanket 100). `is_supported()` = đọc được giá trị.

- [ ] **Step 1: Test fail** — elevation-gated `#[ignore = "requires elevation (Power scheme mutation)"]` (mẫu `tests/system.rs`): apply → đọc lại = 100; revert → về giá trị cũ (đọc trước test); apply khi undo có `old_min_cores` = 50 → revert đọc lại = 50. Unelevated: `is_supported()` vẫn Ok, apply error có chữ "elevat".
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS (1 ignored + các test unelevated). **Step 5:** `git commit -m "feat(core): core parking unpark tier"`

### Task 6: GameDVR + MMCSS — `sys_gamedvr` + `sys_mmcss`

**Files:**
- Create: `crates/core/src/optimizers/gaming_os.rs`
- Modify: `crates/core/src/optimizers/mod.rs`
- Test: `crates/core/tests/gaming_os.rs`

**Interfaces:**
- Consumes: `reg` helpers (`read_dword`/`write_dword`/`delete_value` — HKCU dùng được unelevated; HKLM elevation-gated).
- Produces: id `"sys_gamedvr"` — HKCU `System\GameConfigStore` value `GameDVR_Enabled` → 0, và HKCU `SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR` value `AppCaptureEnabled` → 0; undo `{"values":{"<full path>::<name>": old-or-null}}` (schema Plan 1 — null → revert xóa); revert khôi phục/xóa. Id `"sys_mmcss"` — HKLM `SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games`: `GPU Priority`→8, `Priority`→6, `SFIO Priority`→"High" (REG_SZ, dùng `write_sz`); undo cùng schema trên; elevation-gated test cho HKLM.

- [ ] **Step 1: Test fail** — (a) `sys_gamedvr` unelevated round-trip trên giá trị thật HKCU (giá trị cũ snapshot; test cuối revert về đúng; nếu value chưa tồn tại → null → revert xóa sạch); (b) `sys_mmcss` elevation-gated `#[ignore]` round-trip `SFIO Priority` REG_SZ + `GPU Priority` DWORD; unelevated apply → error có chữ "elevat" (không panic).
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(core): GameDVR off + MMCSS games task priority tiers"`

### Task 7: `Session::enforce()` — pid-dedupe merge

**Files:**
- Modify: `crates/core/src/session.rs`
- Test: `crates/core/tests/session.rs` (thêm test, không đụng test cũ)

**Interfaces:**
- Consumes: mọi optimizer qua `registry_map::all_optimizers()`, `find_game_pids`, `descendant_pids`.
- Produces: `pub fn enforce(&mut self, profile: &GameProfile, settings: &Settings) -> Result<Vec<String>>` — resolve lại game/background pids; CHỈ tier có game-spawn hoặc bg-spawn pid mới (priority/ecoqos/affinity cả 2 phía, `cpu_priority_bg`, `cpu_ecoqos_bg`, `sys_suspend_bg`); với mỗi tier đã `applied`: apply fresh, giữ CHỈ entries có pid CHƯA tồn tại trong undo cũ, merge vào blob (schema per-entry giữ nguyên), trả về danh sách tier có entry mới. Tier chưa applied mà được bật sau này: ngoài scope (không thêm).
- **Ràng buộc Review Focus #2:** entry cũ KHÔNG BAO GIỜ bị ghi đè.

- [ ] **Step 1: Test fail** — (a) session chạy `cpu_priority` với 1 pid; enforce → tier KHÔNG có entry mới (pid đã có) → `enforce` trả `[]`, undo blob KHÔNG ĐỔI (assert theo byte: `to_json` trước/sau bằng nhau); (b) spawn pid thứ 2, enforce → `["cpu_priority"]`, blob có 2 entries, entry cũ giữ nguyên `old_priority` gốc; revert_all → CẢ HAI về NORMAL (entry cũ không bị boost-đè).
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(core): session enforce with pid-dedupe undo merge"`

### Task 8: Daemon — watcher, boot restore, session persistence

**Files:**
- Create: `crates/daemon/` crate (Cargo.toml, `src/main.rs`, `src/watcher.rs`, `src/coordinator.rs`)
- Modify: root `Cargo.toml` (+member), `crates/core/src/lib.rs` nếu cần export mới
- Test: `crates/daemon/tests/coordinator.rs`

**Interfaces:**
- Consumes: `Config::load`, `Session::{start, enforce, revert_all, to_json, from_json, applied_tiers}`, `find_game_pids`, `all_optimizers`.
- Produces: `pub struct Coordinator { config_path: PathBuf, session_path: PathBuf }`; `Coordinator::new(config_path, session_path)`; `fn boot_restore(&self) -> Result<usize>` — session file tồn tại → `from_json` + `revert_all` + xóa file, trả số tier đã revert (Review Focus #3 nửa "boot"); `fn poll_once(&mut self) -> Result<PollOutcome>` — enum `PollOutcome { Idle, Started(String), Enforced(Vec<String>), Reverted(Vec<(String,String)>) }`: đọc config mỗi poll (mtime đổi → reload), tìm game enabled profile đầu tiên có pid, trạng thái không-game → có-game: `Session::start` + ghi session file (to_json pretty); đang-game: `enforce`; có-game → mất-game: `revert_all` + xóa file. Watcher: `run_poll_loop(coordinator, interval=Duration::from_secs(1), shutdown: impl Fn() -> bool)` — tái dùng 1 `sysinfo::System` qua các poll (không `new_all` mỗi lần), return khi shutdown() true.

- [ ] **Step 1: Test fail** — `tests/coordinator.rs` dùng tempdir cho config+session: (a) boot_restore không có file → Ok(0); (b) ghi session file giả (applied cpu_priority với pid không tồn tại) → boot_restore Ok(N>0), file bị xóa; (c) `run_poll_loop` với shutdown cứng sau 2 vòng + profile trỏ vào exe không chạy → không panic, session file không được tạo.
- [ ] **Step 2:** FAIL. **Step 3: Implement** — main.rs: `gameboost-daemon [--config <path>] [--session <path>] [--interval <secs>]` parse arg thủ công (không thêm clap vào daemon? — dùng clap như ctl cho nhất quán: clap đã là dependency của ctl, daemon thêm clap path dep là phụ thuộc workspace có sẵn), Ctrl-C = shutdown. **Step 4:** PASS. **Step 5:** `git commit -m "feat(daemon): game watcher coordinator + boot restore + poll loop"`

### Task 9: Watchdog — tự khôi phục khi daemon chết

**Files:**
- Create: `crates/daemon/src/watchdog.rs`
- Modify: `crates/daemon/src/main.rs` (subcommand `watchdog`)
- Test: `crates/daemon/tests/watchdog.rs`

**Interfaces:**
- Consumes: `Session::from_json/revert_all`, session file path.
- Produces: `pub fn run_watchdog(session_path: &Path, parent_pid: u32) -> Result<()>` — `OpenProcess(SYNCHRONIZE, parent_pid)` → `WaitForSingleObject(INFINITE)` → handle signaled (daemon chết): session file còn → `from_json` + `revert_all` + xóa file (Review Focus #3); không file → thoát sạch. Main.rs: subcommand `gameboost-daemon watchdog --session <path> --parent <pid>`; coordinator khởi động session thành công → spawn chính mình `std::process::Command::new(current_exe)` subcommand watchdog (giữ child handle); game thoát: revert + XÓA FILE TRƯỚC + `child.kill()` (thứ tự hợp đồng Ruling 4); watchdog chết giữa chừng → coordinator respawn 1 lần mỗi 30s nếu chưa có.

- [ ] **Step 1: Test fail** — (a) `run_watchdog` với parent pid = pid đang sống (chính test process qua `std::process::id()`) trong thread, timeout 1s → thread vẫn chạy (không thoát sớm); (b) integration: spawn `cmd` giữ sống, ghi session file giả, spawn binary watchdog qua `current_exe` subcommand trỏ pid của `cmd` → watchdog thoát NHANH (cmd chết → signaled) KHÔNG revert gì; (c) smoke thủ công (không test tự động): daemon thật bị kill → watchdog revert — ghi vào report để controller smoke.
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(daemon): watchdog auto-revert on daemon death"`

### Task 10: IPC named pipe + kill-switch

**Files:**
- Create: `crates/daemon/src/ipc.rs`
- Modify: `crates/daemon/src/main.rs`, `crates/daemon/src/coordinator.rs`
- Test: `crates/daemon/tests/ipc.rs`

**Interfaces:**
- Consumes: windows-rs `Win32_System_Pipes` (CreateNamedPipeW, ConnectNamedPipe), `Win32_Security` (SECURITY_ATTRIBUTES với SD chỉCurrentUser), `Win32_Storage_FileSystem` (GetNamedPipeClientProcessId), `crates/core` process fn (đọc exe path của caller pid để verify — quyền Plan 1).
- Produces: pipe `\\.\pipe\gameboost-daemon`, byte-mode, JSON-lines: request `{"cmd":"status"|"killswitch"}` → response `{"ok":true,"applied_tiers":[...]}` / `{"ok":true,"action":"reverted","failures":[...]}`. `pub fn spawn_server(coordinator: Arc<Mutex<Coordinator>>, shutdown: impl Fn() -> bool) -> std::thread::JoinHandle<()>` — vòng lặp chấp nhận connection, verify caller: cùng user (pipe SD) + exe của client pid nằm trong cùng thư mục `current_exe()` (builder ruling 6); fail verify → đóng ngay. Client: `pub fn send_command(cmd: &str) -> Result<serde_json::Value>` (CreateFileW + ReadFile/WriteFile, timeout 3s). `killswitch` → `revert_all` + xóa session file + kill watchdog.

- [ ] **Step 1: Test fail** — (a) client tới pipe không tồn tại → error rõ; (b) spawn server với coordinator không có session → client `status` → `{"ok":true,"applied_tiers":[]}`; (c) `killswitch` khi không session → `{"ok":true,"action":"reverted","failures":[]}`; (d) server shutdown() → thread kết thúc trong 2s.
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(daemon): named pipe IPC with caller verification + kill-switch"`

### Task 11: Autostart scheduled task + tổng hợp CLI

**Files:**
- Create: `crates/daemon/src/autostart.rs`
- Modify: `crates/daemon/src/main.rs` (subcommands `install-autostart`/`uninstall-autostart`)
- Test: `crates/daemon/tests/autostart.rs`

**Interfaces:**
- Consumes: `std::process::Command` gọi `schtasks.exe` (không thêm crate).
- Produces: `pub fn install() -> Result<()>` — `schtasks /Create /TN "GameBoostDaemon" /TR "\"<current_exe>\"" /SC ONLOGON /RL HIGHEST /F` (silent elevation theo quyết định user trong spec); `pub fn uninstall() -> Result<()>` — `/Delete /TN "GameBoostDaemon" /F`; `pub fn is_installed() -> bool` — `/Query /TN "GameBoostDaemon"` exit 0. Mọi lệnh kèm `--config` path tuyệt đối nếu config ở vị trí mặc định.

- [ ] **Step 1: Test fail** — (a) `is_installed()` trên máy sạch = false (hoặc true — test chỉ assert không panic + bool); (b) uninstall trên máy không cài → Ok (schtasks exit 0 khi /F? — nếu error "does not exist", map thành Ok, ghi note); elevation-gated `#[ignore]` install → is_installed true → uninstall → false.
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(daemon): scheduled-task autostart install/uninstall"`

## Self-review notes

- Spec coverage 21 tầng: 1,3,4,5 (Plan 1) · 2,4-bg,6,8 (T1+Plan1 reg) · 9,11 (Plan 1) · 10 (Ruling 1 — không làm) · 12 (T6 mmcss + Plan1 reg) · 13,14,15 (T4 + Plan 1) · 16,17,18 (Plan 1) · 19 (T2) · 20 (T3) · 21 (T6) · 7 (Ruling 2 — dời). Daemon/watchdog/IPC/kill-switch/autostart/boot-restore: T8–T11. GUI = Plan 3.
- Enforce (builder ruling 4) = T7; multi-exe profiles + descendants đã có từ Plan 1.
- Nếu Task 9 smoke kill-thật không thể tự động hóa, controller smoke thủ công và ghi kết quả vào report — không tính là finding.
