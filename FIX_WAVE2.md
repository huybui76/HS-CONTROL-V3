# Đợt 2 · Audio

Nhánh `fix/wave2-audio` tạo từ `fix/wave1-output-transport` tại `2ae27b5` vì Đợt 1 chưa merge vào `main` lúc bắt đầu. Các sửa đổi theo thứ tự yêu cầu. B07(b) dừng ở số đo và thiết kế để duyệt.

| Lỗi | Trạng thái | Commit | Test đã thêm hoặc sửa |
|---|---|---|---|
| B03 | Đã sửa | `c6373cf` | `b03_idle_worker_survives_check_interval_until_stop_or_disconnect` tái hiện worker thoát sau 5 ms dù chưa có tín hiệu dừng. Bản sửa trụ qua nhiều lần kiểm tra, rồi kết thúc khi Stop hoặc ngắt kênh. `b03_finished_device_thread_does_not_block_restart` tái hiện handle chết chặn Start, rồi kiểm đường thu hồi cả handle lẫn sender. Health stream được đọc qua `audio_level` và hiển thị trên panel ngõ ra. |
| B04 | Đã sửa | `84eb344` | `b04_shared_mixer_reanchors_with_the_published_rational_rate` chạy qua callback Bridge/Mixer thật với nguồn offline. Sau khi re-anchor, 25 frame ở 25 fps từ sample 48.000, thay vì 40.000. Kiểm thêm 24 fps, 29.97 và 30 fps. Ở 29.97, 30 frame tương ứng sample 48.048. Rate và vị trí được đọc cùng snapshot từ clock. |
| B26 | Đã sửa | `de8037e` | `b26_inspector_trim_rejects_past_end_and_same_lane_overlap` dùng fixture media 5 s. Command từ chối 10 s, từ chối 5 s khi chồng clip kế bên và chấp nhận 5 s khi bỏ clip kế bên. Form dùng thời lượng media từ DTO và báo lỗi ngay. Kéo mép và command dùng chung giới hạn nguồn và hàm kiểm tra overlap. |
| B23 | Đã sửa | `5531b16` | `b23_discontinuous_edges_and_seek_have_small_sample_steps` render ramp offline, trước sửa thấy bước nhảy 0,1600 ở đầu clip, sau sửa đầu/cuối đều dưới 0,01 và điểm re-anchor lên dần. `b23_a_contiguous_split_keeps_the_signal_at_the_join` so ±200 mẫu quanh chỗ nối với bản chưa chia. Fade 3 ms áp cho cạnh rời và re-anchor thực sự, bỏ fade hai cạnh chung nếu cùng media, bài, lane và vị trí nguồn liền nhau trong sai số một sample. |
| B22 | Đã sửa | `f6d4d24` | Sửa test cũ thành `b22_preview_speed_changes_sample_cursor_and_duration`. Ramp ở nguồn 48 kHz và 24 kHz, đầu ra 48 kHz, kiểm vị trí thực, mẫu đã render và thời lượng ở 0.5×/1×/2×. Bản cũ tiêu thụ 256 mẫu sau bốn block dù ở 0.5× và lẽ ra là 128. UI chỉ ghi hệ số tốc độ nên chọn varispeed, cao độ đi theo tốc độ. Bảng sinc cho preview được chuẩn bị trên đường điều khiển. |
| B07(a) | Đã sửa | `f44c8be` | `b07_autosave_writer_does_not_hold_the_project_mutex` chặn writer giả và kiểm project vẫn chỉnh được. `b07_a_late_older_snapshot_cannot_overwrite_the_latest_autosave` kiểm một lần autosave định kỳ đang chờ, thứ tự snapshot và nội dung phục hồi trên đĩa. Worker ghi file tạm cùng thư mục, sync rồi rename. |
| B07(b) | Hoãn, chờ duyệt | — | Đã đo đường audio trước mọi thay đổi ở B07. Dời decode/resample và các thao tác edit khỏi callback cần thay đổi quyền sở hữu mixer và buffer, nên để riêng phần triển khai. |

## Kiểm tra sau từng lỗi

Sau mỗi sửa đổi đã chạy `bash tools/check.sh`, `cargo test` trong `crates/showcore`, `cargo test` trong `app/src-tauri` và `npx tsc --noEmit` trong `app`. Các test Đợt 1 vẫn qua. Ba test converter tài liệu cần fixture/công cụ ngoài vẫn ignored trong lượt chạy mặc định.

Nhánh mới giữ phần gửi UDP và phân giải hostname ngoài khóa từ Đợt 1. Autosave định kỳ và bản mirror của thao tác Save dùng chung một worker. Giá trị snapshot được copy dưới khóa, phần serialize và ghi mirror chạy ngoài khóa. Phần ghi manifest của thao tác **Save** tường minh vẫn dùng quy trình đồng bộ hiện hành.

## B07(b) · Phép đo trước khi thay đường callback

MacBookPro18,2, macOS 15.8.1, build release tối ưu hóa. Harness tạm gọi đúng `AudioBridge::sink(SharedMixer)`, dùng `FileSource` WAV stereo 44.1 kHz và resampler Balanced. Đầu ra mô phỏng 48 kHz, 128 frame mỗi callback, budget **2,667 ms**. Project có 500 clip, 8 clip hoạt động cùng lúc. Mỗi kịch bản có 3.000 callback. Kịch bản seek + trim thay source-in qua `schedule::plan/apply` và nhảy qua hai vị trí để ép re-anchor.

| Kịch bản | p99 callback | p99.9 callback | Max | Lock miss | Work quá budget | Khoảng gọi trễ hơn 1,5 period |
|---|---:|---:|---:|---:|---:|---:|
| Phát đều | 4,600 ms | 6,844 ms | 13,952 ms | 0 | 151 | 233 |
| 521 trim và 47 seek | 3,978 ms | 6,859 ms | 8,017 ms | 203 | 89 | 193 |

Percentile đo wall time bao quanh lời gọi render. Hai cột cuối lấy từ bộ đếm của AudioBridge sau giai đoạn làm ấm. Đây là deadline miss và khoảng gọi trễ ở harness có pacing của hệ điều hành. **Xrun do driver CoreAudio báo chưa được đo.** 203 lock miss tương ứng 203 block im lặng do nhánh fallback khi mutex bận. p99 thấp hơn ở phép đo có edit không chứng minh dựng audio nhanh hơn, vì phép đo gồm các block fallback kết thúc sớm và nhiễu lập lịch của harness.

## B07(b) · Kế hoạch chờ duyệt

1. Đưa quyền sở hữu decoder, resampler và voice state sang một worker render. Điều khiển UI gửi lệnh nhỏ hoặc snapshot cửa sổ qua hàng đợi hữu hạn, gộp các cập nhật drag/trim mới nhất. Mở file, seek, dựng bảng sinc và thu hồi tài nguyên ở worker.
2. Đặt một ring SPSC có sẵn buffer PCM giữa worker và callback. Bắt đầu thử với 4 block của cấu hình thiết bị và hiệu chỉnh theo số đo. Đánh dấu block theo epoch, rate và vị trí tuyệt đối. Seek, Stop, đổi project hay đổi thiết bị làm block cũ mất hiệu lực. Callback đọc số mẫu device yêu cầu, xử lý thiếu mẫu bằng khoảng im ngắn có vuốt biên, và chỉ cập nhật counter atomic.
3. Giữ clock show làm nguồn thời gian. Worker render trước theo clock và quản lý lại vị trí khi rate đổi. Preview varispeed dùng cursor riêng, gate bài đang phát vẫn đi cùng transport. Kiểm thử offset nghe được và chính sách lead khi seek bằng tone có marker.
4. Làm phép đo có thể lặp lại với cùng fixture 500 clip, tách baseline, seek và trim. Tách ba số liệu lock miss, buffer underrun và xrun do driver. Mục tiêu trên thiết bị chuẩn là callback không chờ khóa, không I/O, không cấp phát, p99.9 dưới một nửa budget block và không có underrun trong soak test ổn định. Đo thêm thời gian hồi phục sau seek thay vì gộp khoảng seek với phát đều.
5. Triển khai theo hai bước có thể review độc lập. Trước hết thêm ring, epoch và test với sink offline. Sau đó chuyển đường desktop, đo lại trước khi bỏ đường cũ. Dừng ở đây để người dùng duyệt thiết kế.

## Cần thử trên phần cứng

- **B03** — Soak trên audio interface hơn một giờ. Rút/cắm thiết bị, xác nhận báo lỗi, rồi Start và kiểm chỉ có một stream mới.
- **B04** — Dùng file có marker tại 1 s, đổi rate hoặc mở project 24/25/29.97/30 fps. Seek và so vị trí sample ghi từ loopback thiết bị.
- **B23** — Nghe qua tai nghe với nhiều điểm trim có biên độ khác 0 ở đầu/cuối, seek trong clip, rồi nghe điểm nối hai đoạn từ cùng file. Kiểm không có hụt mức tại điểm nối.
- **B22** — Nghe và ghi một tone ở 0.5×/1×/2×, đổi speed khi đang preview, kiểm cao độ và thời lượng. Lặp với nguồn 44.1 kHz trên thiết bị 48 kHz.
- **B07** — Ghi xrun thực, callback p99/p99.9 và thời gian phục hồi sau seek/trim với interface đang dùng cho show.

## Phát hiện thêm

- Đường dựng kernel timeline hiện chỉ tạo resampler nếu danh sách đang rỗng. Khi chuyển thiết bị sang sample rate khác, các voice timeline đã tồn tại có thể giữ kernel cũ. Thay đổi B22 dựng lại kernel của preview, còn hành vi timeline này cần test thiết bị riêng.
- Thử build harness chỉ với feature `decode` phát hiện `ltc_capture` và `ltc_input` vẫn tham chiếu CPAL khi tắt feature backend. Phép đo dùng bản release với feature mặc định. Không thay đổi cấu hình feature của crate.
