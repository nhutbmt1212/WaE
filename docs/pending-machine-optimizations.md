# Đề xuất tối ưu trực tiếp máy (chờ duyệt từng thao tác khi bạn dậy)

Ngày: 2026-12-07 (bạn đã giao tự động tổng quát, nhưng hệ thống yêu cầu duyệt từng thao tác
trên máy thật — mọi mục dưới đây đều có giá trị gốc + lệnh hoàn nguyên).

Máy: i5-13400F (6 P-core = logical 0–11, 4 E-core = logical 12–19), RTX 5060, Win11.

## Nhóm 1 — An toàn cao, hoàn nguyên tức thì

| # | Tối ưu | Lệnh áp | Hoàn nguyên |
|---|--------|---------|-------------|
| 1 | Power plan Ultimate Performance | `powercfg /duplicatescheme e9a42b02-d5df-448d-aa00-03f14749eb61` → `powercfg /setactive <GUID-mới>` | `powercfg /setactive <GUID-cũ>` (ghi lại bằng `powercfg /getactivescheme` trước) |
| 2 | `Win32PrioritySeparation` = 0x26 (quantum ngắn + foreground boost) | `reg add "HKLM\SYSTEM\CurrentControlSet\Control\PriorityControl" /v Win32PrioritySeparation /t REG_DWORD /d 38 /f` | reg add lại giá trị cũ (đọc trước bằng `reg query`) |
| 3 | `NetworkThrottlingIndex` = 0xFFFFFFFF | `reg add "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile" /v NetworkThrottlingIndex /t REG_DWORD /d 4294967295 /f` | reg add lại giá trị cũ |
| 4 | `SystemResponsiveness` = 10 | `reg add "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile" /v SystemResponsiveness /t REG_DWORD /d 10 /f` | reg add lại giá trị cũ |

## Nhóm 2 — Cần quyết định thêm của bạn

- **Khóa xung GPU** (`nvidia-smi -lgc <max>,<max>`): chống downclock, trong ngưỡng factory
  spec của RTX 5060. Tác dụng phụ: card luôn chạy xung cao → tốn điện/nhiệt nhỉnh hơn khi
  idle. Hoàn nguyên: `nvidia-smi -rgc` hoặc khởi động lại máy.
- **Core unpark** + **timer resolution 0.5ms**: tool tự làm khi vào game (Task 7), không nên
  bật vĩnh viễn bằng tay.
- **GPU preference per-game**: cần danh sách game (.exe) của bạn — khi dậy hãy cho mình biết
  game nào bạn hay chơi để thêm profile.

## Nhật ký áp dụng

(điền khi được duyệt: lệnh đã chạy, giá trị gốc, kết quả)
