# GameBoost — BÁO CÁO KIỂM TRA VẬN HÀNH THẬT (2026-12-08)

**Kết luận: TOOL ĐÃ DÙNG ĐƯỢC qua dòng lệnh.** Đã chạy 4 vòng test vận hành thật với
quyền admin trên chính máy này (process "game" giả lập = bản sao ping.exe, vô hại),
đã sửa 4 bug thật phát hiện ra trong quá trình test, mọi test cuối cùng đều PASS.

---

## 1. Những gì đã kiểm chứng hoạt động thật (không phải unit test)

| Hành vi | Kết quả đo được |
|---|---|
| Daemon phát hiện game mở | Áp **Priority High + tiers** trong ≤3 giây từ lúc game xuất hiện |
| Session file (write-ahead) | Ghi đầy đủ undo data vào `%TEMP%\gb-smoke\session.json` trước khi áp |
| `gameboostctl status` (qua named pipe IPC) | `daemon: connected` + danh sách tier đang áp (`cpu_priority`, `cpu_affinity`) |
| Game thoát | Hoàn nguyên + xóa session file trong ≤3 giây |
| **`gameboostctl killswitch`** | Revert thật (High → **Normal**), **daemon tự tắt**, session file xóa, pipe đóng |
| **Watchdog** | Kill cứng daemon (giả lập crash) → watchdog con hoàn nguyên trong ≤4 giây rồi tự thoát — **0 tiến trình sót** |
| Boot restore | Session file cũ (giả lập máy khởi động lại sau crash) → reverted + xóa lúc daemon khởi động |
| Autostart | install → schtasks query thấy task → uninstall → query thất bại. **Để nguyên trạng thái chưa cài** (không đăng ký gì lâu dài trên máy bạn nếu bạn không yêu cầu) |
| Dọn dẹp cuối | 0 daemon, 0 game, 0 session file — máy sạch hoàn toàn |

## 2. Bug thật đã tìm ra và sửa trong quá trình test (4 bug, đều đã review riêng)

1. **`gameboostctl` không có lệnh killswitch/status-qua-IPC** — plan Task 10 làm IPC client
   trong thư viện daemon nhưng không task nào nối vào CLI. → Đã thêm subcommand
   `killswitch` + `status` (status tự fallback về local khi daemon không chạy). (commit 644a0f2)
2. **`exe_path()` trong core luôn trả None** — dùng sai pattern API
   (`GetProcessImageFileNameW` không có chế độ hỏi size) → mọi client IPC bị từ chối xác thực
   âm thầm. → Sửa + test chặn. (commit 2aa176b)
3. **Pipe server 1 instance** — client gọi sát nhau bị chặn "All pipe instances are busy"
   (killswitch rơi đúng trường hợp này!). → PIPE_UNLIMITED_INSTANCES + worker thread mỗi
   connection + client tự retry đúng chuẩn Windows; sửa luôn nhầm lẫn mã lỗi 231/535. (2aa176b)
4. **Killswitch không tắt daemon** — revert xong thì poll loop 1 giây sau phát hiện game còn
   sống và **tối ưu lại** (killswitch thành vô dụng với game đang chạy). → Coordinator flag
   + poll_once chặn re-apply + main tắt daemon đúng contract. (cc4301a)

Mỗi fix đều qua reviewer độc lập + test chống tái phát. Workspace: **144 test pass /
12 ignored** (12 test cần elevation đặc biệt, chạy riêng khi có quyền admin), 0 clippy
warning. Toàn bộ đã **merge vào `main`** (không push lên GitHub — chờ bạn quyết).

## 3. Cách dùng lúc này (chưa có GUI)

```powershell
# PowerShell Run as Administrator
# 1. Tạo file config (TOML) khai báo game, ví dụ gameboost.toml:
#    [[games]]
#    name = "MyGame"
#    exes = ["mygame.exe"]                      # tên file exe của game
#    enabled_tiers = ["cpu_priority", "cpu_ecoqos", "cpu_affinity", "sys_gamedvr", "sys_mmcss", "ram_standby"]
#
# 2. Chạy daemon (nó tự tối ưu khi game mở, tự hoàn nguyên khi game thoát):
D:\WaE\target\release\gameboost-daemon.exe --config D:\path\gameboost.toml
#
# 3. Xem trạng thái / tắt khẩn:
D:\WaE\target\release\gameboostctl.exe status
D:\WaE\target\release\gameboostctl.exe killswitch
```

Lưu ý tier:
- `cpu_affinity` chỉ có tác dụng khi khai báo `tier_settings` với `reserved_cores`
  (ví dụ giữ P-cores cho game: `[0,1,2,3,4,5,6,7,8,9,10,11]`); không khai báo = no-op.
- `power_plan` báo **unsupported** trên máy này (cần kiểm tra thêm — có thể do cấu hình
  powercfg/PowerShell hiện tại); các tier khác đều `supported`.
- Daemon đọc lại config mỗi giây khi file thay đổi (mtime) — sửa config khi đang chạy được.

## 4. Các quyết định tôi đã tự đưa ra trong phiên (Rulings — đầy đủ trong ledger)

1. Killswitch/autostart shape theo spec; `--config` absolute nhúng vào scheduled task.
2. Enforce list = 6 tier liên tục; services/gamedvr/mmcss one-shot mỗi session.
3. Boot restore giữ session file nếu revert lỗi một phần (an toàn > tiện).
4. Watchdog NotFound session file khi revert = coi như thành công.
5. Hotfix 3 wave sau smoke test (4 bug trên) — mỗi wave 1 review scoped riêng.
6. Merge mọi thứ vào `main` local; **KHÔNG push** (push cần bạn đồng ý).

## 5. Chờ bạn quyết

- **Push lên GitHub?** (nhánh main local đang vượt origin/main 30 commits)
- **GUI (Plan 3 — Tauri)**: bắt đầu khi bạn OK
- `docs/pending-machine-optimizations.md`: vẫn chờ duyệt từng dòng nếu bạn muốn tối ưu
  sâu hơn cấp máy (ngoài phạm vi tool)
- 3 thư mục rỗng `D:\WaE*` — xóa hay giữ?

---
*Files bằng chứng: `.superpowers/sdd/2026-12-08-gameboost-daemon/` — smoke logs
(smoke-log.txt, smoke-rerun3/4-log.txt), final-review.md, hotfix*-rereview.md, progress.md (ledger).*
