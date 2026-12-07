# Design: GameBoost — Tool tối ưu Windows 11 khi chơi game

Ngày: 2026-12-07
Trạng thái: Chờ duyệt cuối (builder check)

## Ý định & lý do

Người dùng chơi game trên Windows 11 và gặp drop FPS, FPS thấp hơn khả năng phần cứng.
Muốn một tool viết bằng Rust: khi game trong danh sách khởi động, tool **tự động áp bộ
tối ưu sâu nhất có thể làm từ bên ngoài process** (không inject code vào game, an toàn
anti-cheat); khi game thoát, tool **hoàn nguyên toàn bộ** hệ thống về trạng thái ban đầu.
Có **GUI đầy đủ** (Tauri).

## Mục tiêu (Goals)

- Tự phát hiện game trong danh sách (do người dùng tự thêm, chọn file .exe) khi nó chạy.
- Áp tối ưu theo profile từng game: mỗi tầng tối ưu có thể bật/tắt riêng.
- Hoàn nguyên 100% khi game thoát — kể cả khi tool bị crash (watchdog).
- GUI: quản lý danh sách game + profile, trang "đang chơi" real-time, kill-switch.
- An toàn tuyệt đối cho phần cứng (xem Anti-goals).

## Anti-goals (sẽ không làm — ranh giới an toàn)

- **KHÔNG** overclock, chỉnh voltage, unlock power limit, chỉnh fan curve — tool chỉ thay
  đổi cách Windows phân bổ tài nguyên, không đụng thông số điện/xung của phần cứng.
- **KHÔNG** inject DLL/code vào process game, không đọc/ghi bộ nhớ game.
- **KHÔNG** sửa file hệ thống, không registry tweak "vĩnh viễn" sống sót sau khi thoát game.
- **KHÔNG** cài driver bên thứ ba (kể cả khuyến khích người dùng cài).

## Constraints

- Windows 11 (hỗ trợ Windows 10 nếu không tốn thêm công đáng kể).
- Cần quyền Administrator cho phần lớn tối ưu (UAC elevation khi khởi động tool).
- Ngôn ngữ: Rust (backend), Tauri (GUI + webview frontend).
- An toàn anti-cheat: chỉ thao tác ngoài process (handle mở với quyền SET_INFORMATION —
  mức mà RTSS/Process Lasso vẫn dùng). Có option tắt từng tầng nếu nghi ngờ.
- Không phụ thuộc driver ngoài; Empty Standby List dùng `NtSetSystemInformation` native.

## Các tầng tối ưu (theo profile game, bật/tắt riêng từng mục)

### Tầng CPU
1. Tắt Power Throttling / EcoQoS cho process game
   (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED` — override, cho phép game không bị đẩy
   xuống E-core/tốc độ thấp).
2. Ép EcoQoS lên các process nền được chọn (nhường P-core cho game).
3. Priority process game: `High` (mặc định; option `Realtime` kèm cảnh báo lag input).
4. Priority process nền (danh sách chọn được: Chrome, Discord...): `Below Normal`.
5. CPU affinity: dành riêng N core P-core cho game; đẩy process nền sang E-cores.
6. Core parking: unpark toàn bộ core khi vào game (power setting `Processor performance
   core parking min cores`), hoàn nguyên khi thoát.
7. Định tuyến interrupt GPU/NIC ra core không dùng cho game (registry
   `Interrupt Management\Affinity Policy`, chỉ khi user bật — mặc định tắt vì cần test).
8. `Win32PrioritySeparation` = quantum ngắn + foreground boost (chỉ trong lúc chơi).

### Tầng GPU
9. Windows Hardware GPU Preference (registry, cùng cơ chế Graphics Settings): ép game
   chạy GPU rời, ưu tiên hiệu năng.
10. NVIDIA DRS profile: "Prefer maximum performance" cho game exe.
11. Khóa xung GPU trong ngưỡng factory spec (`nvidia-smi -lgc`, chỉ card NVIDIA, chỉ khi
    bật — chống downclock bất thường).
12. MMCSS: tăng GPU priority + SystemResponsiveness = 10 trong lúc chơi.

### Tầng RAM
13. Empty Standby List + nén memory combination qua `NtSetSystemInformation`
    (SeProfileSingleProcessPrivilege, native Rust).
14. Trim working set các process nền (`EmptyWorkingSet`).
15. Tạm tắt memory compression (Get/Set-MMAgent -mc), hoàn nguyên sau.

### Tầng hệ thống
16. Power plan → Ultimate Performance (snapshot plan cũ, khôi phục).
17. Timer resolution 0.5ms (`NtSetTimerResolution`).
18. `NetworkThrottlingIndex` = 0xFFFFFFFF (tắt network throttling).
19. Tạm **suspend** (không kill) các process nền người dùng chọn (`NtSuspendProcess`);
    resume khi thoát game.
20. Dừng dịch vụ nền (danh sách chọn: SysMain, WSearch, DiagTrack...), start lại sau.
21. Tắt Game Bar / GameDVR overlay trong lúc chơi.

## Kiến trúc

- **gameboost-core** (Rust lib): mọi thao tác hệ thống, mỗi tối ưu là 1 `Optimizer` trait
  với `apply()`, `revert()`, `snapshot()`, `is_supported()`.
- **gameboost-daemon**: process nền có UAC elevation, chạy watcher (poll danh sách game
  mỗi 1s qua WMI/ETW hoặc toolhelp snapshot), giữ snapshot state, thực hiện apply/revert.
- **Watchdog**: process con tách rời; nếu daemon chết bất thường (kể cả killed), watchdog
  khôi phục snapshot. Ngược lại daemon cũng khôi phục nếu watchdog chết.
- **gameboost-ui** (Tauri): giao tiếp với daemon qua named pipe (IPC, có kiểm tra quyền).
- Cấu hình: TOML + danh sách game/profile; GUI ghi file, daemon theo dõi thay đổi.

## GUI (Tauri)

- **Trang Games**: danh sách game, thêm qua chọn file .exe, cấu hình profile từng tầng.
- **Trang Đang chơi**: game đang chạy, các tối ưu đã áp, CPU/GPU/RAM usage real-time.
- **Trang Settings**: toggle mặc định, danh sách process/dịch vụ nền, autostart.
- **Kill-switch**: nút + phím tắt toàn cục → hoàn nguyên mọi thứ ngay lập tức.

## An toàn vận hành

- Snapshot đầy đủ trước khi áp; revert idempotent.
- Watchdog tự khôi phục khi daemon crash/kill (kể cả qua Task Manager).
- Kill-switch + hotkey khẩn.
- Log mọi thay đổi; trang UI hiển thị đúng những gì đã đổi để user kiểm chứng.
- Khóa xung GPU chỉ trong spec nhà sản xuất; không có bất kỳ thao tác nào đụng
  voltage/power limit/thermal.

## Non-goals (cho bản đầu)

- Không tối ưu per-game sâu về cài đặt trong game (graphics settings của game).
- Không telemetry/geo stats đám mây.
- Không hỗ trợ Windows trước 10.

## Đã quyết cùng người dùng

- Tự thêm game vào danh sách (chọn .exe trong GUI).
- Muốn tối ưu sâu nhất có thể từ bên ngoài process.
- Muốn GUI đầy đủ → Tauri.
- Điều kiện bắt buộc: **không làm hỏng CPU/GPU** → anti-goals + watchdog + kill-switch ở trên.
- GPU của người dùng là **NVIDIA** → các tầng NVIDIA (DRS, khóa xung) là ưu tiên v1;
  tầng GPU preference của Windows vẫn làm cho tính tổng quát.
- Autostart: **scheduled task chạy với quyền cao nhất** (silent elevation, không UAC
  mỗi lần bật máy) — người dùng đã chọn phương án này.

## Quyết định của builder (người dùng có thể phản biện)

1. Đóng cửa sổ GUI ≠ thoát tool: daemon tiếp tục chạy trong tray. Chỉ "Thoát hẳn" mới
   hoàn nguyên mọi thứ — game không bao giờ ở trạng thái tối ưu mà không có chủ.
2. Snapshot ghi ra đĩa; nếu cả daemon lẫn watchdog chết / mất điện, lần boot sau tool
   phát hiện dirty flag và tự khôi phục trạng thái.
3. Profile game hỗ trợ **nhiều exe**; watcher match theo đường dẫn hoặc tên exe, và
   các process con của game được coi là game.
4. Tầng nền được **enforce liên tục** (re-apply mỗi vài giây) kèm **blacklist cứng**
   các process hệ thống trọng yếu (csrss, audiodg, driver input, anti-cheat...) —
   tool từ chối đụng tới kể cả khi người dùng chủ động thêm vào danh sách.
5. Không tầng nào là bắt buộc tuyệt đối; tầng không khả dụng trên máy → UI hiển thị
   "không hỗ trợ", degrade êm. Nhóm CPU cốt lõi (priority, EcoQoS override, affinity)
   là bắt buộc phải hoạt động.
6. IPC: named pipe chỉ chấp nhận caller cùng user + verify đường dẫn UI exe.
7. nvidia-smi được tìm ở đường dẫn cài driver chuẩn (không bundle).

## Còn lại cho builder (mặc định là call của builder)

- Chọn cơ chế watcher cụ thể (poll toolhelp mỗi 1s là đủ; ETW là nâng cấp sau).
- Thư viện Rust cụ thể (windows-rs, sysinfo...).
- Chi tiết UI/UX, style.
- Cấu trúc workspace Cargo (đề xuất: workspace 3 crate như trên).
