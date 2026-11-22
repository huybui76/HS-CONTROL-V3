# B07(b) · Render audio ngoài callback

Nhánh `fix/wave2-audio`. Báo cáo này tiếp nối phần B07(b) và mục phát hiện về kernel timeline trong [FIX_WAVE2.md](FIX_WAVE2.md).

| Bước | Trạng thái | Commit | Kiểm thử |
|---|---|---|---|
| 1 · Ring SPSC và epoch | Hoàn tất | `c13c541` | Đọc một phần block rồi đổi epoch, loại PCM đến muộn hoặc sai định dạng, giữ PCM đến sớm và chạy producer/consumer đồng thời. Test rút PCM vào buffer offline. Commit này chỉ thay đổi `showcore`. |
| 2 · Đường desktop và đổi rate | Hoàn tất triển khai | Commit chứa báo cáo này | Test callback offline kiểm PCM cũ sau seek và đổi rate, callback ngắn hơn block và fade khi thiếu dữ liệu. Test desktop worker kiểm seek đến marker 5 s, pause và voice đang tồn tại khi đổi 48 → 96 kHz. Test cấu hình kiểm mặc định và rollback. |

Test hồi quy kernel timeline dùng cùng voice nguồn 44,1 kHz qua 48 → 96 → 44,1 → 48 kHz. Trước khi sửa, kernel giữ bước `44.100 / 48.000` sau khi đổi sang 96 kHz. Test sau sửa kiểm cả bước kernel lẫn độ tiến cursor và đường không cần resample ở 44,1 kHz. Worker dùng chung bảng hệ số bất biến cho các voice/kênh cùng rate và chất lượng. Cursor và history vẫn thuộc từng voice.

## Cấu hình và hành vi

Đường buffered bật mặc định. Để quay lại đường cũ, lưu nội dung sau vào `~/Library/Application Support/com.showcontrol.app/audio-output.json` trên macOS rồi mở lại app. App đọc tệp từ `app_config_dir()` khi khởi động. Đổi `false` thành `true` hoặc bỏ tệp để bật lại. Panel audio hiển thị bộ đếm phù hợp với đường đã chọn.

```json
{"buffered": false}
```

Worker chuẩn bị nguồn, áp dụng thay đổi timeline, seek và render/resample. Callback đọc các block sẵn có theo vị trí mẫu tuyệt đối, epoch và định dạng thiết bị. Nó cập nhật đồng hồ thiết bị và số liệu bằng atomic, rồi đưa phần thiếu PCM về im lặng với fade 32 mẫu ở biên thông thường. Khi epoch đổi, callback loại PCM cũ ngay và tăng dần mức của PCM mới. Seek, chuyển transport, đổi project, đổi thiết bị hoặc đổi định dạng kích hoạt việc loại dữ liệu đã hết hiệu lực.

Ring có tám slot, tối đa bốn block sẵn sàng của epoch hiện tại. Trim cùng bài có hiệu lực ở block tiếp theo worker dựng. PCM đã xếp hàng của các voice khác tiếp tục phát. Ở 48 kHz, bốn block đang chờ tương ứng khoảng 10,7 / 21,3 / 42,7 ms cho buffer 128 / 256 / 512, cộng phần còn lại của block thiết bị đang phát. Preview giữ cursor riêng. Đường legacy được giữ để so sánh trong soak. Feature flags của `ltc_capture` và `ltc_input` giữ nguyên.

## Đo lại baseline và đường buffered

MacBookPro18,2, macOS 15.8.1, build release. Hai harness gọi trực tiếp sink tương ứng, cùng fixture 500 clip, 8 voice hoạt động, WAV stereo 44,1 kHz, render Balanced ra 48 kHz. Mỗi lượt gồm 1.500 callback sau khi chuẩn bị voice. Kịch bản seek + trim đổi source-in mỗi khoảng 11 ms và seek luân phiên frame 60/270 sau mỗi 11 trim. Số edit thực tế khác nhau vì các lượt pacing theo hệ điều hành.

- p99 và p99,9 đo wall time quanh lời gọi sink, kể cả thời gian bị hệ điều hành ngắt. Budget lần lượt là 2.667 / 5.333 / 10.667 µs.
- Cột quá budget của legacy dùng bộ đếm `AudioBridge` loại 20 khoảng gọi đầu. Đường buffered đếm mọi callback trong lượt đã làm ấm. Khoảng gọi trễ quá 1,5 period là số liệu pacing của harness.
- Thiếu PCM tính số callback và số frame không có block hợp lệ cho vị trí yêu cầu. Số này bao gồm PCM mất hiệu lực sau seek. Chỉ bảng CoreAudio bên dưới dùng thông báo quá hạn từ driver.

### Legacy

| Buffer | Trim | Seek | p99 µs | p99,9 µs | Max µs | Hụt khóa | Quá budget | Gọi trễ |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 128 | 0 | 0 | 6746.29 | 9955.21 | 23332.96 | 0 | 84 | 121 |
| 128 | 244 | 22 | 4036.42 | 18748.83 | 28531.29 | 144 | 58 | 93 |
| 256 | 0 | 0 | 7658.21 | 17146.62 | 28829.25 | 0 | 59 | 79 |
| 256 | 478 | 43 | 6318.83 | 16631.42 | 22301.00 | 169 | 36 | 29 |
| 512 | 0 | 0 | 6655.46 | 8588.29 | 13374.08 | 0 | 1 | 7 |
| 512 | 947 | 86 | 8537.17 | 26413.33 | 32916.62 | 214 | 7 | 29 |

### Buffered

| Buffer | Trim | Seek | p99 µs | p99,9 µs | Max µs | Hụt khóa | Quá budget | Gọi trễ | Callback thiếu PCM | Frame thiếu |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 128 | 0 | 0 | 52.79 | 504.58 | 915.33 | 0 | 0 | 159 | 14 | 1792 |
| 128 | 268 | 24 | 76.12 | 742.46 | 745.12 | 0 | 0 | 157 | 39 | 4992 |
| 256 | 0 | 0 | 149.67 | 1320.62 | 4185.12 | 0 | 0 | 92 | 1 | 256 |
| 256 | 548 | 49 | 32.88 | 298.71 | 353.29 | 0 | 0 | 120 | 53 | 13568 |
| 512 | 0 | 0 | 166.83 | 462.67 | 484.00 | 0 | 0 | 19 | 0 | 0 |
| 512 | 1117 | 101 | 86.50 | 840.92 | 1886.21 | 0 | 0 | 31 | 102 | 52224 |

Trong lượt cuối, p99,9 của buffered dưới nửa chu kỳ ở cả ba cỡ. Khi phát đều, 512 frame có đủ PCM, 256 thiếu một block và 128 thiếu 14 block. Lượt trước của 128 frame phát đều có p99,9 khoảng 2.722 µs và thiếu 18 block. Cả ba cỡ đều có callback thiếu PCM khi đang seek + trim, xấp xỉ một block mỗi seek ở 256 và 512 frame. Kết quả 128 frame cần kiểm lại bằng buffer thực trên interface. Phép đo phần mềm có pacing bằng timer và có các lượt gọi trễ.

## Đo driver CoreAudio

Probe chạy CPAL qua ngõ ra vật lý `MacBook Pro Speakers` ở 48 kHz, 512 frame thực mỗi callback. Cả hai dùng chất lượng Best mặc định của desktop. Mỗi đường chạy 30 s, trim khoảng 50 ms/lần và seek sau mỗi 11 trim. Probe render đủ PCM rồi đặt ngõ ra về im lặng. Listener `kAudioDeviceProcessorOverload` đăng ký thành công trong cùng tiến trình cho thiết bị mặc định. Probe giữ nguyên mức buffer của hệ thống.

| Đường | Callback | Trim | Seek | p99 µs | p99,9 µs | Hụt khóa | Callback thiếu PCM | Quá budget | CoreAudio overload |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Legacy | 2812 | 600 | 54 | 1296.04 | 2805.75 | 202 | — | 0 | 0 |
| Buffered | 2812 | 600 | 54 | 9.58 | 12.17 | 0 | 27 | 0 | 0 |

Đường buffered thiếu 13.824 frame trong lượt cuối. Lượt trước cũng ghi 0 overload ở cả hai đường và 23 callback thiếu PCM trên buffered. CoreAudio vẫn có thể hoàn thành callback đúng hạn khi callback trả về PCM đã vuốt biên hoặc im lặng. Hai số liệu phản ánh hai loại sự cố khác nhau. Lần đo chỉ có loa tích hợp làm ngõ ra vật lý. Các mức 128/256 frame ở trên là số đo offline.

## Kiểm tra và soak còn lại

- Chạy `bash tools/check.sh`, `cargo test --manifest-path crates/showcore/Cargo.toml`, `cargo test --manifest-path app/src-tauri/Cargo.toml` và `npx tsc --noEmit` trong `app`. Ba test tích hợp converter cần fixture/công cụ ngoài vẫn được đánh dấu ignored.
- Soak hơn một giờ trên audio interface dùng khi chạy show. Tách một lượt phát đều và một lượt seek/trim. Đo overload của driver, số frame thiếu, thời gian phục hồi và callback p99/p99,9 ở 128/256/512 frame nếu interface hỗ trợ.
- Ghi loopback với tone có marker, kiểm độ trễ và vị trí phát sau seek, Pause, Stop, đổi project và đổi rate thiết bị. Cần thử rút/cắm rồi Start lại, nghe click tại biên clip và preview 0,5×/1×/2×.
- Giữ đường legacy cho đến khi có xác nhận sau soak.
