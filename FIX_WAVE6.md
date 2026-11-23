# Đợt 6 · Convert, core và dọn dẹp

Nhánh `fix/wave6-final` bắt đầu từ `fix/wave5-ui` tại `37400c7`. Commit đó chưa có trong `main` khi tạo nhánh. Các fixture mới dùng thư mục tạm.

| Mục | Trạng thái | Commit | Kiểm thử |
| --- | --- | --- | --- |
| 1 · Kiểm toán SMPTE | Đã sửa 1(a–b). Chỉ đề xuất 1(c). | `7662bbf` | CLI chạy trên v7 và v8, so byte manifest trước/sau. Browser mock mở project, kiểm số anchor và mở danh sách. |
| 2 · Sao lưu v7 | Đã sửa | `6a4ccf3` | Lưu package v7 thành v8, đối chiếu manifest, media, tệp phụ và giữ nguyên backup có sẵn. Lần lưu tiếp theo không tạo thêm backup. |
| 3 · Dán clip | Đã sửa | `597ca8e` | Browser mock khi A phát ở 900 và B được xem ở 87, cùng hồi quy bài duy nhất ở 135. Backend kiểm dán audio và cue đúng bài, giữ khoảng cách và trạng thái block. |
| 4 · Import/Relink khi đổi project | Đã sửa | `d8b5a72` | Giả lập New/Open thắng sau bước chuẩn bị tệp cho cả Import và Relink, gồm media trùng ID. Không đổi project mới, staging được dọn. |
| 5 · Dọn trùng | Đã sửa | `5e6bafd` | Fixture browser dùng hai lần bấm cách đúng 1 frame. Đường ghi live tiếp tục có test nhận diện echo B12. |
| 6 · B18 WAV/OGG | Đã sửa | `4fde886` | ffprobe JSON giả có giá trị số, chuỗi và 0; PCM 16/24/32-bit integer và 32-bit float. Từ chối OGG khi đưa trực tiếp hoặc quét thư mục. Browser mock mở tùy chọn OGG cũ và chuyển về WAV. |
| 7 · B20 FFmpeg/FFprobe | Đã sửa | `c1d3104` | Binary fixture trả stdout nhưng exit lỗi, ffprobe đọc phiên bản được nhưng probe lỗi và cặp hợp lệ phía sau. Test riêng chạy FFmpeg/FFprobe thật với PATH tối thiểu. |
| 8 · B25 ảnh bìa | Đã sửa | `5be53c6` | Dùng FFmpeg tạo nguồn FLAC có ảnh bìa và tag. Kiểm MP3, FLAC, M4A, WAV và MP3 với tùy chọn ảnh bìa tắt. |
| 9 · B21 import WAV dài | Đã sửa | `3850e5a` | Đo qua IPC mock Tauri trên WAV 2 giờ, kiểm marker cuối. Test hash stream so với hash slice và peak có số bin hữu hạn khi chưa biết độ dài. |
| 10 · Tiến trình Save As | Đã sửa | `ad907f6` | Browser mock kiểm số tệp, byte và yêu cầu hủy theo ID. Test Rust hủy giữa tệp, xác nhận staging sạch và nguồn nguyên vẹn. |
| 11 · B24 Clippy và decode-only | Đã sửa | `0ea2933` | Trước sửa, Clippy lỗi so sánh unsigned luôn đúng và build decode-only lỗi tham chiếu CPAL. Sau sửa, hai lệnh trở thành gate trong `tools/check.sh`. |
| 12 · Thời điểm MIDI | Đã sửa sau đo | `8273275` | Fixture dồn hai NoteOn vào tick trễ 210 ms. Kiểm frame ghi, bài đứng yên và giới hạn sau seek. |
| 13 · LTC lặp sequence | Đã sửa sau đo | `369328e` | Tín hiệu tổng hợp được giải mã một lần, sau đó tick đọc lặp. Kiểm nhảy lùi, tiếp tục tick khi tín hiệu còn mới và đọc frame tiếp theo. B06 vẫn kiểm mất tín hiệu và nhả Hold. |

## Quyết định triển khai

- CLI `tools/list_smpte_anchors "<project.showproj>"` đọc package, chạy migration trong bộ nhớ nếu cần rồi in JSON. Anchor có thể phát được đánh dấu theo cấu hình cue, bài, offset và đích OSC bật. Thông báo hiện một lần mỗi lượt File → Open. Scheduler giữ hành vi đã duyệt ở Đợt 5.
- Lần đầu ghi vào cùng package v7 tạo một bản sao cạnh package trước khi thay manifest. Nếu tên backup đã có, dùng hậu tố tiếp theo. Save As sang đường dẫn khác giữ nguyên package v7 nguồn. [Hướng dẫn khôi phục](README.md).
- Paste sao chép block và giữ vị trí tương đối. Cue sao chép nhận định nghĩa riêng tại bài đích, còn anchor SMPTE độc lập vẫn thuộc cue nguồn.
- Import/Relink kiểm đồng thời revision và đường dẫn package trước khi publish. Tác vụ bị từ chối nếu project thay đổi trong lúc xử lý.
- Gỡ lệnh dọn trùng thủ công vì các block cũ thiếu ID chung để xác định một lần bấm. Đường nhận diện echo trực tiếp của B12 giữ nguyên.
- OGG bị bỏ khỏi Convert nhạc. Các định dạng khác có sẵn và khả năng đọc media của project giữ nguyên.
- Hướng dẫn FFmpeg trong app trỏ tới cặp binary đặt cạnh app executable trong `Contents/MacOS` hoặc Homebrew. Nhờ dò thêm thư mục chuẩn, test với `PATH=/usr/bin:/bin` tìm thấy `/opt/homebrew/bin/ffmpeg` và `/opt/homebrew/bin/ffprobe`, giải mã WAV mẫu và đọc được thông tin stream. Bundle tiếp tục dùng tool ngoài do người dùng cài hoặc đặt cạnh executable.
- Ảnh bìa được mã hóa lại thành PNG và giữ theo tùy chọn riêng, bật mặc định cho MP3/FLAC/M4A. Tùy chọn Giữ metadata như trước điều khiển tag của container.
- Tiến trình Save As tính cả media và cache waveform được sao chép. Hủy được kiểm tra sau từng khối 128 KiB và trước lần công bố nguyên tử. Nếu thao tác đã qua điểm công bố, kết quả lưu hoàn tất.

## Đề xuất 1(c) · Opt-in rõ ràng cho anchor cũ

Đề xuất thử trong đợt riêng. Giữ `smpte_frame` làm metadata và thêm `smpte_anchor_enabled` trên từng cue. Khi chuyển v7/v8 sang v9, giữ nguyên giá trị mốc và đặt cờ tắt. Inspector và CLI hiển thị trạng thái, còn thao tác bật tường minh đánh dấu cue được phép lập lịch. Kèm màn hình kiểm các cue đang dùng anchor, vì việc nâng phiên bản sẽ tạm ngưng anchor của show cũ cho đến khi operator bật lại từng cue.

Việc nâng schema giúp bản app chưa hiểu cờ từ chối mở v9. Nếu dùng trường bổ sung mà giữ schema v8, bản cũ có thể bỏ qua cờ và tiếp tục phát các mốc đã tắt. Cần test migration v7/v8, round-trip v9, SAFE/LIVE và trường hợp một mốc đã tắt. Có thể áp dụng chính sách sao lưu tương tự v7 trước khi ghi v9. Đợt 6 chỉ bổ sung kiểm toán và cảnh báo.

## Số đo

### B21 · Import audio

Fixture WAV PCM 16-bit mono, 16 kHz, dài 2 giờ, 230.400.000 byte dữ liệu audio. Đo một lượt mỗi bản debug trên Apple M1 Max/macOS. Latency từ lúc gửi lệnh qua IPC mô phỏng của Tauri đến khi có phản hồi. RSS đỉnh của tiến trình test do `/usr/bin/time -l` báo.

| Phiên bản | IPC (ms) | RSS đỉnh | Frame phân tích |
| --- | ---: | ---: | ---: |
| Trước | 14.418,6 | 716.111.872 byte (682,9 MiB) | 60.006.400 / 115.200.000 |
| Sau | 19.120,1 | 15.892.480 byte (15,2 MiB) | 115.200.000 / 115.200.000 |

RSS giảm khoảng 97,8%. Lượt sau phân tích gần gấp đôi số frame nên thời gian chờ kết quả tăng. Decode, hash và copy chạy trong worker sau sửa. Fixture xác nhận peak ở cuối tệp xuất hiện.

### Mục 12 · MIDI khi tick trễ

Fixture 30 fps. Hai NoteOn nhận ở 5 ms và 75 ms. Tick xử lý sau 210 ms. Frame kỳ vọng là `[0, 2]`. Trước sửa ghi `[6, 6]`, sai lệch tối đa 6 frame. Sau sửa ghi `[0, 2]`, sai lệch tối đa 0 frame trong fixture. Mốc nhận có sẵn ở callback MIDI được ánh xạ vào clock của bài đang phát. Event cũ hơn anchor hiện hành được kẹp tại anchor để tránh ghi lùi qua seek. Playhead của bài đứng yên vẫn giữ nguyên.

### Mục 13 · LTC lặp trong 500 ms

Fixture 30 fps, một sequence LTC tổng hợp và 14 lần đọc. Sau frame đầu, mô phỏng clock tiến 13 frame (khoảng 433 ms) trong khi tín hiệu vẫn được coi là mới. Trước sửa, chaser nhận 14 quan sát, thực hiện 10 lần slew và 2 lần nhảy, lùi tối đa 13 frame. Sau sửa, chaser nhận 1 quan sát, 0 slew và 0 lần nhảy lùi. Sau đó fixture đưa thêm một sequence mới và xác nhận chaser nhận nó. Khi tín hiệu quá 500 ms, test B06 xác nhận vẫn dừng và nhả Hold.

## Xác minh và cần thử thật

Sau mỗi mục đã chạy `bash tools/check.sh`, `cargo test` cho showcore và Tauri, `npx tsc --noEmit` trong app và bộ test frontend Node. Các phép đo và test cần binary ngoài chạy riêng trên fixture. Lượt cuối đạt 731 test core, 57 test Tauri mặc định, 192 test frontend Node và 21 test browser chạy tuần tự, gồm benchmark U04. Lượt browser chạy đồng thời với build từng timeout ở bước tải app, sau đó tất cả đạt khi chạy tuần tự. Sáu test Tauri có đánh dấu ignored mặc định. Đã chạy riêng và đạt B20 PATH tối thiểu, B25 ảnh bìa/tag, B21 WAV dài và hai test PDF với Poppler. Test Office phụ thuộc `HS_DOCUMENT_FIXTURES` vẫn chờ fixture.

- Convert trên **bản sao thư mục nhạc**, gồm WAV float, FLAC, M4A và MP3 có ảnh bìa. Kiểm codec/bit depth, ảnh bìa, tag và phát lại trên app dùng thật.
- Mở bản sao project cũ, đối chiếu thông báo anchor với danh sách CLI. Lưu package v7 lần đầu và thử mở lại bản sao theo README.
- Save As project lớn, nhìn tiến trình và hủy giữa file. Kiểm package nguồn và thư mục đích. Nhập WAV rất dài, kiểm waveform đoạn cuối.
- Dùng bàn phím MIDI thật gõ dồn dập và thử LTC trên thiết bị thật khi rút/cắm tín hiệu. So block và clock với nguồn.

## Phát hiện thêm

- Cut và Duplicate còn đường tạo clip cue theo biểu diễn legacy. Chưa tái hiện riêng hai thao tác này với cue v8 và anchor.
- Bộ cache waveform hiện có không ghi phiên bản thuật toán. Cache cũ đã bị cắt ngắn có thể cần được tái tạo khi mở project cũ. Đợt này kiểm đường import mới.
