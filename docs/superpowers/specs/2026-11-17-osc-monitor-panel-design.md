# Giám sát OSC — panel trong app + cửa sổ mini

Ngày: 2026-11-17 · Trạng thái: chờ duyệt

## Ý định

Màn hình giám sát tín hiệu (MIDI vào, OSC vào/ra) hiện nằm ở tab MONITOR của
sidebar phải. Nó khuất khi sidebar bị ẩn và không đặt được sang màn hình thứ hai.
Chuyển nội dung đó vào panel công cụ **Giám sát OSC** (đang là panel trống), và
thêm một **cửa sổ mini** giống cửa sổ Mini của show để liếc mắt trên màn hình 2.

Đối tượng: người vận hành đang chạy show, cần thấy "tin gì vừa tới" mà không rời
timeline.

## Mục tiêu

- Panel `Giám sát OSC` là nơi duy nhất hiển thị feed MIDI/OSC đầy đủ: bộ lọc
  MIDI/OSC, tạm dừng/khoá cuộn, xoá, bộ đếm, danh sách mới nhất ở trên.
- Cửa sổ mini riêng (`monitor.html`) đọc cùng `AppState`: ghim always-on-top,
  kéo sang màn hình 2, cùng feed nhưng gọn (không có AUDIO/HỆ THỐNG).
- Tab MONITOR của sidebar bị bỏ; sidebar chỉ còn OSC và MIDI.
- AUDIO và HỆ THỐNG ở lại sidebar, dời xuống cuối tab OSC.

## Không làm

- Không thêm backend log mới: dùng `monitor_log` / `clear_monitor` sẵn có.
- Không lọc theo địa chỉ, không xuất file, không replay sự kiện.
- Không cho cửa sổ mini sở hữu đồng hồ hay engine riêng — nó chỉ là view thứ hai.

## Ràng buộc

- Một `PlaybackEngine`, một clock; cửa sổ thứ hai chỉ đọc.
- Không thêm I/O trong engine; tick thread không đổi.
- Mọi command mới phải qua audit `tools/check.sh` (đăng ký + api.ts + có .tsx gọi).
- `localStorage['side.tab']` có thể còn `monitor`; đọc lên phải quy về `osc`.

## Phương án đã cân nhắc

1. **Dời nguyên `MonitorTab` vào panel.** Nhanh, nhưng component đó gắn với
   sidebar (card, audio, system) và không dùng lại được cho cửa sổ mini.
2. **Tách `MonitorFeed` dùng chung.** Một component thuần (đầu vào: lines,
   totals, filters, callbacks) render bởi cả panel và mini; hook
   `useMonitorFeed` giữ polling/pause/clear. Chọn phương án này.
3. **Chỉ làm cửa sổ mini, giữ sidebar.** Không giải quyết yêu cầu "đưa vào panel"
   và vẫn có hai nơi hiển thị.

## Thiết kế

- `app/src/monitorFeed.ts`: hook `useMonitorFeed({midi, osc, paused, limit})` →
  `{lines, totals, clear, refresh}`; polling 500 ms khi cửa sổ hiện (giống
  SidePanel hiện tại), dừng khi `paused`.
- `app/src/MonitorFeed.tsx`: phần đầu (checkbox MIDI/OSC, Tạm dừng, Xoá, bộ đếm)
  + danh sách dòng sự kiện; nhận `compact` để cửa sổ mini ẩn bớt nhãn.
- Panel `toolPanel === 'osc'` trong `App.tsx`: header giữ tabs "Giám sát OSC" /
  "Convert nhạc"; body là `<MonitorFeed />` + nút **Mở cửa sổ mini**.
- Cửa sổ mini: `app/monitor.html` + `app/src/monitor-entry.tsx` →
  `<MonitorMini/>`; Tauri window label `watch`, 560×520, min 380×260, resizable,
  `always_on_top(false)`; command `monitor_toggle(show?)` và
  `monitor_set_pinned(pinned)` (bản sao hành vi của `mini_toggle`).
- Sidebar: `SideTab` còn `osc | midi`; bỏ `MonitorTab`; AUDIO + HỆ THỐNG dời
  xuống cuối tab OSC; thêm nút "Mở Giám sát OSC ↗" trong tab OSC gọi
  `onOpenPanel('osc')` (đã có sẵn prop).
- Mini đóng/mở bằng nút trong panel; nút ghim nằm trong header cửa sổ mini.

## Việc còn để người xây dựng quyết

- Kích thước/typography chính xác của panel (bám theo mockup, cao ~330 px).
- Có giữ phím tắt mở panel hay không (hiện chưa có phím tắt cho tool panel).
- Có đồng bộ bộ lọc giữa panel và mini hay mỗi cửa sổ tự nhớ (đề xuất: mỗi cửa
  sổ tự nhớ trong localStorage riêng).
