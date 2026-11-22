# Đợt 4 · MIDI REC

Nhánh `fix/wave4-midi-rec` được tạo từ `fix/wave3-data-safety` tại `917fb76`. Đợt 3 chưa có trong `main` tại thời điểm tạo nhánh. Mỗi lỗi có một commit theo đúng thứ tự.

| Lỗi | Trạng thái | Commit | Test hồi quy |
|---|---|---|---|
| B12 | Đã sửa | `d2c62b9` | `b12_distinct_note_ons_one_frame_apart_do_not_overlap` đưa NoteOn và NoteOff qua MIDI decoder và recorder ở 30 fps. Bản cũ chỉ có một block. Bản sửa có hai block dài 1 và 30 frame. `b12_program_changes_use_the_same_trigger_trim` kiểm hai ProgramChange cách 5 frame, với độ dài lần lượt là 5 và 30 frame. `one_press_reported_twice_leaves_one_block` kiểm báo cáo OSC sử dụng lại đúng ID block đã capture, dù đến ở frame kế. |
| B13 | Đã sửa | `368fac5` | `b13_two_controls_can_learn_the_same_clip` ghi hai phím, học chung clip và kiểm hai lane. `b13_rebind_updates_every_song_and_new_recordings_inherit_it` kiểm đổi ánh xạ ở một bài, cập nhật bài kia, giữ ánh xạ của phím còn lại và kế thừa khi ghi bài mới. `b13_v7_migration_unifies_conflicting_addresses_by_song_order` đọc fixture v7 có xung đột, rồi mở lại dạng v8 có địa chỉ cue lệch khỏi bảng ánh xạ. |
| B14 | Đã sửa | `5e80612` | `b14_envelope_udp_starts_with_the_curve_at_exact_and_missed_boundaries` nhận chuỗi OSC qua UDP loopback ở đúng biên và khi tick vượt qua biên. Trước sửa, gói đầu ở cả hai trường hợp là 0,5. `b14_envelope_udp_reanchors_after_seek` kiểm seek vào giữa cue, về trước cue, đúng biên và đúng cuối cue. `b14_static_float_and_trigger_keep_their_payloads` kiểm hồi quy Float tĩnh và Trigger. |

## Quyết định

- **Độ dài Trigger.** Một lần nhấn bắt đầu với số frame danh nghĩa tương ứng một giây, ví dụ 30 frame ở 30 fps. Khi lần nhấn kế tiếp nằm trong block, độ dài còn lại bằng khoảng cách giữa hai lần nhấn, tối thiểu 1 frame. Hai lần nhấn có cùng frame lượng tử hóa vẫn được ghi riêng. Mốc 1 frame khiến chúng có thể trùng nhau ngay tại frame đó.
- **Nhận diện echo.** App giữ ID block bắt nguồn từ MIDI và ghép tối đa một báo cáo OSC theo thứ tự chờ trên cùng địa chỉ. Hạn 100 ms chỉ dùng để bỏ kỳ vọng chưa khớp. Resolume gửi `connect` không kèm ID chung, nên click trực tiếp cùng địa chỉ trong lúc một echo còn chờ có thể bị nhận là echo. Đường ghi độc lập không dùng khoảng cách frame để quyết định trùng.
- **Migration v7 → v8.** Bảng ánh xạ có phạm vi toàn project và dùng khóa MIDI gồm port, channel, loại control và số. Khi địa chỉ cũ xung đột, ưu tiên cue có địa chỉ ở bài đứng trước trong thứ tự lưu. Nếu cùng bài, chọn ID cue nhỏ nhất theo thứ tự từ điển. Migration áp địa chỉ đã chọn cho mọi cue của phím đó, giữ cue, lane và block đã có. Project cũ mở được trong bản mới. Sau khi lưu thành v8, bản app cũ chỉ hỗ trợ v7 sẽ từ chối mở.
- **Float envelope.** Khi tick đi qua điểm bắt đầu, gói đầu tiên dùng giá trị tại offset 0. Tick đến muộn có thể gửi thêm giá trị bắt kịp playhead ngay sau đó. Seek thẳng vào giữa cue dùng giá trị nội suy tại đích. Cue hết hiệu lực tại cuối block như trước.

## Xác minh

Đã chạy `bash tools/check.sh`, `cargo test --manifest-path crates/showcore/Cargo.toml`, `cargo test --manifest-path app/src-tauri/Cargo.toml` và `npx tsc --noEmit` trong `app` sau từng lỗi. Test các đợt trước trong bộ kiểm tra mặc định vẫn đạt. Ba test converter tài liệu cần fixture hoặc công cụ ngoài vẫn ở trạng thái ignored.

## Cần thử trên thiết bị thật

1. Dùng bàn phím MIDI thật ở 30 fps, gõ nhanh cùng một phím và xen kẽ nhiều phím. Kiểm số block, độ dài sau khi rút ngắn và từng lane R. Lặp với thiết bị gửi ProgramChange. Thử thêm khi Resolume phản hồi echo.
2. Trên project bản sao, học hai phím vào cùng clip rồi ghi một phím ở hai bài. Đổi ánh xạ phím đó ở một bài. Bắt gói qua loopback hoặc ngay tại Resolume, kiểm cả hai bài dùng đích mới và phím còn lại vẫn dùng đích cũ.
3. Phát Float có args tĩnh 0,5 và envelope từ 0 đến 0,25. Bắt gói ở đầu cue, sau seek vào giữa và tại cuối cue.

## Phát hiện thêm

- Lệnh dọn bản trùng thủ công cũ vẫn dùng khoảng cách frame để suy đoán bản trùng trong dữ liệu đã lưu. Lệnh này có thể xóa một lần bấm nhanh hợp lệ nếu được chạy tường minh.
- Desktop lấy một frame playhead cho cả lượt drain MIDI. Nếu tick thread bị trễ và nhiều event tích lại, thời điểm từng event có thể bị lượng tử hóa về cùng frame. Cần đo với bàn phím và lịch tick thực.
