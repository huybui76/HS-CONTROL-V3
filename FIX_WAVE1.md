# Đợt 1 · OSC và transport

Nhánh `fix/wave1-output-transport`, tạo từ `main` tại `5f5d845`. Năm lỗi được xử lý theo thứ tự trong yêu cầu, mỗi lỗi một commit. Mỗi test dưới đây đã thất bại trên hành vi cũ và đạt sau khi sửa.

| Lỗi | Trạng thái | Commit | Test hồi quy |
|---|---|---|---|
| B01 | Đã sửa | `2074a84` | `b01_routes_each_datagram_to_its_selected_receiver` dùng hai UDP receiver loopback. Trước sửa, B nhận gói dù cue chỉ chọn A. Sau sửa, chọn A chỉ gửi một gói đến A và chọn A+B gửi đúng một gói mỗi bên. Bộ đếm xác nhận ba gói. |
| B02 | Đã sửa | `9d86c95` | `b02_pause_and_stop_release_the_original_hold_over_udp` nhận HoldStart giá trị 1, đổi địa chỉ và cổng, rồi kiểm tra Pause và Stop. Trước sửa thiếu gói nhả. Sau sửa cả hai nhận giá trị 0 tại đích và địa chỉ cũ trong lượt xả khi transport đã ngừng chạy. |
| B05 | Đã sửa | `94872e5` | `b05_remote_play_toggle_and_ltc_start_schedule_the_selected_song` so sánh cue được lên lịch qua nút Play với OSC Play/Toggle và LTC Start sau Stop. Trước sửa OSC Play để trống bài đang phát. Sau sửa cả ba đường chạy cùng bài và cùng cue. |
| B06 | Đã sửa | `c0b87d2` | `b06_stale_ltc_stops_scheduling_and_releases_hold_once` cấp tín hiệu LTC tổng hợp rồi ngừng cấp quá 500 ms. Trước sửa thiếu hành động Stop. Sau sửa clock dừng, chỉ có một chuyển trạng thái mất tín hiệu và hàng đợi chỉ chứa gói nhả Hold. |
| B11 | Đã sửa | `7a7caaf` | `b11_ltc_position_decodes_drop_frame_and_preserves_non_drop` kiểm tra trước và sau biên phút đầu, phút 9, phút 10, mốc một giờ và nhãn DF không hợp lệ. Kiểm tra thêm non-drop tại 25/30 fps. Bản cũ trả 1802 cho `00:01:00;02`. Bản sửa trả 1800 tại biên đó và 107892 cho `01:00:00;00` ở 29.97 DF. |

## Kiểm tra sau từng lỗi

Cả năm lượt đều chạy thành công `bash tools/check.sh`, `cargo test` ở `crates/showcore` và `app/src-tauri`, cùng `npx tsc --noEmit` ở `app`. Ba test tài liệu cần fixture hoặc công cụ ngoài vẫn ở trạng thái ignored mặc định.

Desktop gửi UDP và phân giải đích sau khi đã thả khóa trạng thái. Diagnostics lưu lỗi mã hóa hoặc gửi, và bộ đếm gửi của engine chỉ tăng sau khi socket báo thành công. Thành công tại socket chưa xác nhận máy nhận đã xử lý gói UDP. Khi chaser mất tín hiệu, desktop phát event `ltc-lost` và App hiển thị `LTC lost`.

## Cần thử trên phần cứng

- **Hai máy Resolume** — Chạy cue chỉ chọn A và cue chọn A+B. So log nhận với bộ đếm từng đích, kiểm tra cả địa chỉ hostname và cổng thật. Lặp tình huống Hold → đổi địa chỉ → Pause hoặc Stop, xác nhận tham số tại đích ban đầu được nhả.
- **Nguồn LTC vật lý** — Chạy 29.97 DF và 25/30 non-drop, qua biên phút và mốc giờ. Ngắt đầu vào trên 500 ms giữa Hold, xác nhận transport dừng, gói nhả đến và thông báo `LTC lost` hiện trong app. Nối lại để kiểm lúc bắt tín hiệu và bắt đầu tại vị trí mới.
- **Audio interface** — So nút Play, OSC Play/Toggle và LTC Start sau Stop, nhất là khi chuyển bài. Test core kiểm chọn bài và cue, còn voice đầu tiên và thời điểm audio nghe được cần thiết bị.

## Phát hiện thêm

- Tick desktop vẫn có thể đọc lại cùng một frame LTC trong cửa sổ 500 ms vì nhánh chase kiểm freshness theo thời gian, chưa lọc frame theo thay đổi sequence. Chưa đo tác động lên trim khi dùng nguồn thật.
- Autosave đồng bộ đang giữ khóa trạng thái trong đường cũ, đã được ghi ở B07. Năm sửa đổi này không thêm thao tác ghi file dưới khóa. Việc tách autosave vẫn thuộc đợt realtime riêng.
