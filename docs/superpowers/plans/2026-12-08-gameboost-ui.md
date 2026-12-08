# GameBoost UI (Plan 3) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tauri 2 GUI (crate `gameboost-ui`) quản lý game + tiers, hiển thị trạng thái daemon, kill-switch (+ hotkey toàn cục), autostart, tray.

**Architecture:** Tauri 2 app WITHOUT npm/bundler — static HTML/CSS/JS frontend (`crates/ui/public`), Rust commands trong `crates/ui/src`. GUI ghi config TOML trực tiếp qua `gameboost_core::Config` (daemon reload theo mtime); điều khiển daemon qua named-pipe IPC hiện có (`gameboost_daemon::send_command` — caller verification thỏa vì GUI và daemon cùng thư mục exe khi build release). Autostart chạy trong daemon (elevated) qua lệnh IPC mới.

**Tech Stack:** Tauri 2 (cargo-only, `tauri`, `tauri-build`, `tauri-plugin-global-shortcut`, `tauri-plugin-dialog`), workspace crates hiện có, serde_json IPC.

**Spec:** docs/superpowers/specs/2026-12-07-game-optimizer-design.md (mục "GUI (Tauri)", "An toàn vận hành", quyết định builder #1: đóng cửa sổ ≠ thoát tool).

## Global Constraints

- Rust workspace `D:\WaE`, edition 2021, toolchain x86_64-pc-windows-msvc; KHÔNG thêm Node/npm — frontend là static files.
- Không được hỏng CPU/GPU (anti-goals spec); mọi thay đổi hệ thống phải qua daemon hiện có, GUI không tự đụng hệ thống.
- Kill-switch phải luôn hoạt động cả khi GUI không mở (daemon độc lập) — GUI chỉ là điều khiển.
- Zero compiler+clippy warnings; test pass trong runner mặc định; trailing newline EOF.
- IPC caller verification hiện có KHÔNG được hạ cấp.

## Review Focus

1. **Config ghi từ GUI phải giữ nguyên các field không hiện trên UI** (settings.background_processes, suspended_processes, stopped_services, tier_settings) — round-trip qua `Config` struct, không ghi đè TOML bằng text.
2. **IPC ok:false phải nổi lên UI** (đừng lặp bug "connected" giả của ctl) — mọi response có ok!=true → error cho user.
3. **Daemon không chạy** → mọi trang vẫn render, hành động báo lỗi rõ ("daemon not running — start it"), không panic.
4. **Đóng cửa sổ ≠ thoát** (builder #1): close → ẩn về tray; chỉ menu "Thoát hẳn" mới thoát app (daemon vẫn sống độc lập).
5. **Hotkey toàn cục phải unregister khi app thoát** (không leak hook).

## Deliberate scope cuts (ruling, người dùng có thể phản biện)

- KHÔNG đồ thị CPU/GPU/RAM real-time trên v1 (spec liệt kê nhưng IPC chưa mang metrics; thêm NVML là phụ thuộc nặng). Trang "Đang chơi" v1 hiển thị: daemon connected?, profile đang chạy, tiers đã áp. GPU/CPU charts = plan sau nếu user muốn.
- KHÔNG per-tier settings editor nâng cao trong v1 — chỉ `cpu_affinity.reserved_cores` (CSV) vì không có nó tier là no-op.

---

### Task 1: IPC protocol v2 — status mở rộng + autostart commands

**Files:**
- Modify: `crates/daemon/src/ipc.rs` (handle_status, dispatch), `crates/daemon/src/coordinator.rs` (expose profile_name)
- Test: `crates/daemon/tests/ipc.rs`

**Interfaces:**
- Consumes: `handle_status`/`handle_killswitch` hiện có; `gameboost_daemon::autostart::{install, uninstall, is_installed}`; `sysinfo::System` (watcher đã dùng — tính cpu/ram % toàn hệ thống trong poll và cache vào Coordinator).
- Produces: status response `{"ok":true,"applied_tiers":[...],"profile":string|null,"cpu_percent":f32,"ram_percent":f32}`; commands mới `{"cmd":"autostart_status"}` → `{"ok":true,"installed":bool}`; `{"cmd":"autostart_on"}` / `{"cmd":"autostart_off"}` → `{"ok":true,"installed":bool}` (gọi install/uninstall của autostart module; install cần exe hiện tại + không cần config path arg — dùng default). Coordinator: `pub fn profile_name(&self) -> Option<&str>`, `pub fn system_usage(&self) -> (f32, f32)` (cpu %, ram %; watcher cập nhật mỗi poll qua sysinfo global_cpu_usage + used/total memory).

- [ ] **Step 1: Test fail** — (a) status response có đủ field mới (profile=None khi không session, cpu/ram là số); (b) autostart_status trả ok+installed (không đòi elevation để query); (c) unknown command vẫn error.
- [ ] **Step 2:** FAIL. **Step 3: Implement** — watcher poll truyền usage vào coordinator (setter hoặc qua poll_once param mới — giữ signature ổn: thêm `pub fn update_system_usage(&mut self, cpu: f32, ram: f32)` gọi từ run_poll_loop bằng 1 sysinfo System dùng chung). **Step 4:** PASS. **Step 5:** `git commit -m "feat(daemon): IPC v2 — status profile/usage + autostart commands"`

### Task 2: UI crate scaffold — Tauri 2, tray, close-to-tray

**Files:**
- Create: `crates/ui/Cargo.toml`, `crates/ui/build.rs`, `crates/ui/tauri.conf.json`, `crates/ui/src/main.rs`, `crates/ui/public/index.html`, `crates/ui/icons/icon.png` (icon placeholder sinh bằng script nhỏ hoặc dùng icon Tauri mặc định nếu embed được)
- Modify: root `Cargo.toml` (+member)

**Interfaces:**
- Consumes: tauri 2 (features: tray-icon), tauri-build 2, tauri-plugin-dialog (file picker).
- Produces: app window 900x640, system tray với menu {Show, Kill-switch, Exit}, đóng cửa sổ → ẩn (builder #1), menu Exit → thoát hẳn. `tauri.conf.json` frontendDist = "public". KHÔNG dùng devUrl/npm.

- [ ] **Step 1:** Scaffold + `cargo build -p gameboost-ui` thành công (window mở khi `cargo run`, không tự động mở trong CI/test — build-only check đủ).
- [ ] **Step 2:** `git commit -m "feat(ui): tauri 2 scaffold with tray + close-to-tray"`

### Task 3: Config commands — đọc/ghi TOML, CRUD game

**Files:**
- Create: `crates/ui/src/config_cmd.rs`, `crates/ui/tests/config_cmd.rs`
- Modify: `crates/ui/src/main.rs` (register commands)

**Interfaces:**
- Consumes: `gameboost_core::Config::{load, save}`, `GameProfile`.
- Produces (tauri commands, tất cả trả `Result<T, String>`):
  - `get_config(path: String) -> Result<ConfigDto, String>` (ConfigDto = serialize của Config + games có thêm exe paths)
  - `save_config(path: String, config: ConfigDto) -> Result<(), String>` (round-trip qua Config, giữ field ngoài UI — Review Focus #1)
  - `add_game(path: String, exe_path: String) -> Result<ConfigDto, String>` — tên game = exe basename không đuôi; exes=[basename lowercase]; từ chối trùng
  - `remove_game(path: String, name: String) -> Result<ConfigDto, String>`
  - `set_game_tiers(path: String, name: String, tiers: Vec<String>, reserved_cores: Option<Vec<usize>>) -> Result<ConfigDto, String>` — validate tier id tồn tại trong all_optimizers; reserved_cores → tier_settings["cpu_affinity"]["reserved_cores"]; rỗng → xóa key.
- Pure logic tách hàm test được (không cần chạy Tauri): `add_game_in_config(config: &mut Config, exe_path: &str) -> Result<String>`, `set_game_tiers_in_config(...)`.

- [ ] **Step 1: Test fail** — round-trip giữ settings nền; add_game trùng → Err; set_game_tiers tier lạ → Err; reserved_cores rỗng xóa tier_settings cpu_affinity.
- [ ] **Step 2:** FAIL. **Step 3: Implement.** **Step 4:** PASS. **Step 5:** `git commit -m "feat(ui): config CRUD commands preserving unseen fields"`

### Task 4: Daemon-control commands — status/killswitch/start/autostart

**Files:**
- Create: `crates/ui/src/daemon_cmd.rs`, `crates/ui/tests/daemon_cmd.rs`
- Modify: `crates/ui/src/main.rs`

**Interfaces:**
- Consumes: `gameboost_daemon::send_command`; `std::process::Command` + ShellExecuteW "runas" để spawn daemon elevated (UAC máy này = silent).
- Produces:
  - `daemon_status() -> Result<StatusDto, String>` — StatusDto {connected, applied_tiers, profile, cpu_percent, ram_percent}; ok:false → Err với error payload (Review Focus #2); pipe lỗi → connected:false kèm message (KHÔNG Err — UI render được).
  - `killswitch() -> Result<(), String>` — ok!=true → Err.
  - `start_daemon(config_path: String) -> Result<(), String>` — nếu daemon đã chạy (probe status) → Ok; không → spawn elevated `gameboost-daemon.exe --config <path>` (exe cùng thư mục current_exe; dùng `CREATE_NO_WINDOW`, ShellExecute runas; lỗi spawn → Err rõ).
  - `autostart_set(on: bool) -> Result<(), String>` qua IPC `autostart_on/off` (daemon elevated); daemon không chạy → Err "start daemon first".
  - `get_default_config_path() -> String` — `<exe_dir>\gameboost.toml` nếu tồn tại, else `<exe_dir>\config.toml`... quyết định: luôn `gameboost.toml` cạnh exe; tạo file rỗng `Config::default()` nếu chưa có khi start_daemon/add_game lần đầu.

- [ ] **Step 1: Test fail** — daemon không chạy: daemon_status → connected:false; killswitch → Err chứa "daemon not running"; pure helper parse StatusDto từ JSON mẫu (ok true/false).
- [ ] **Step 2:** FAIL. **Step 3: Implement** (parse helpers pure + test; spawn path chỉ build-check). **Step 4:** PASS. **Step 5:** `git commit -m "feat(ui): daemon control commands — status, killswitch, elevated start, autostart"`

### Task 5: Frontend — 3 trang + killswitch + hotkey toàn cục

**Files:**
- Modify: `crates/ui/public/index.html` (+ `app.js`, `style.css` trong public)
- Modify: `crates/ui/src/main.rs` (global shortcut Ctrl+Alt+K → invoke killswitch; register/unregister đúng lifecycle — Review Focus #5)

**Interfaces:**
- Consumes: tất cả commands Task 3-4 qua `window.__TAURI__.core.invoke`.
- Produces: 3 tab — **Games** (list + Add .exe qua dialog plugin + xóa + checkbox 18 tier từ `list_tiers`… quyết định: thêm command `list_tiers() -> Vec<{id, supported}>` trong task này, pure từ all_optimizers; reserved_cores CSV input khi tick cpu_affinity), **Dashboard** (poll daemon_status 1s: connected badge, profile, tiers, nút Kill-switch đỏ confirm 1 lần), **Settings** (autostart toggle qua daemon_status probe + autostart_set; config path hiển thị). Thêm `list_tiers` vào daemon_cmd.rs/config_cmd.rs (đặt config_cmd.rs, pure + test).

- [ ] **Step 1:** `cargo build -p gameboost-ui` pass; (manual smoke ở Task 6). **Step 2:** `git commit -m "feat(ui): three pages — games manager, dashboard, settings + global killswitch hotkey"`

### Task 6: Build release + smoke thủ công có ghi chứng cứ

**Files:**
- Create: `.superpowers/sdd/2026-12-08-gameboost-ui/ui-smoke-report.md`

- [ ] **Step 1:** `cargo build --release -p gameboost-ui -p gameboost-daemon -p gameboostctl`.
- [ ] **Step 2:** Chạy GUI (spawn bình thường — GUI không cần elevation), verify: 3 trang render; add game qua file picker (chọn gamesmoke.exe trong SDD workspace); tick tiers; save; `gameboostctl status` local + daemon start qua GUI button; game mở → daemon áp; Dashboard hiện tiers; killswitch từ GUI + hotkey Ctrl+Alt+K; đóng cửa sổ → tray; Exit hẳn. Ghi toàn bộ output/chụp trạng thái vào ui-smoke-report.md. Không để lại autostart cài đặt cũng như session file.
- [ ] **Step 3:** `git commit -m "docs(ui): manual smoke report"` (report file nằm ngoài git-ignored .superpowers — copy bản final vào `docs/` nếu controller thấy cần; quyết định lúc đó).

## Self-review notes

- Spec coverage GUI: Trang Games (T5), Đang chơi (T5 Dashboard — cắt metrics real-time, ghi ở scope cuts), Settings (T5), kill-switch + hotkey (T4/T5), tray + close ≠ exit (T2), GUI ghi file daemon theo dõi (T3 + cơ chế mtime có sẵn).
- IPC verification không hạ cấp; GUI cùng thư mục exe với daemon khi build (target/release) — đúng contract caller verification.
- Tauri không cần network lúc runtime; build cần fetch crates (mạng máy đang có).
- rủi ro: Tauri 2 cargo-only build lần đầu có thể phiền (icon bắt buộc). Nếu tauri.conf.json đòi icon: sinh icon PNG 32x32 đơn giản bằng PowerShell System.Drawing trong Task 2, commit file.
