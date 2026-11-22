# Review HS Control V3

Ngày 22/11/2026 · Nhánh `feat/midi-rec-osc-learn` · HEAD `7880ba2` và các thay đổi đang có trong workspace, gồm cả hai công cụ Convert. Review chỉ đọc mã nguồn, chạy kiểm tra và thử giao diện với dữ liệu giả. File này là đầu ra duy nhất được thêm vào repo.

## 1. Tóm tắt

Build, test Rust, TypeScript và hai audit IPC đều qua. Các vấn đề có ảnh hưởng lớn nằm ở tích hợp desktop, điều khiển trong lúc diễn, vòng đời audio và bảo vệ dữ liệu khi lưu hoặc convert. Clippy của `showcore` hiện chặn tại một phép so sánh trong LTC.

| Critical | High | Medium | Low |
|---:|---:|---:|---:|
| 0 | 12 | 25 | 3 |

**Năm rủi ro lớn nhất**

1. Cue OSC chọn một máy vẫn có thể được gửi sang mọi máy đang bật, và có thể gửi lặp.
2. Pause hoặc Stop có thể giữ nguyên giá trị Hold trên Resolume vì phần gửi lệnh nhả bị bỏ qua.
3. Audio tự dừng sau một giờ. Bộ mixer phát âm thanh cũng dùng sai frame rate khi project không chạy 30 fps.
4. Convert nhạc có thể ghi đè một tệp nguồn khác trong batch, và hai worker có thể tranh cùng đích hoặc tệp tạm.
5. Nút lưu bản sao không mang theo media vào package mới. Ngoài ra, cache trạng thái project có thể làm File mới hoặc Mở bỏ qua xác nhận thay đổi chưa lưu.

## 2. Danh sách phát hiện

### Backend Rust và Tauri

#### [B01] [Mức độ: High] [Loại: Bug] OSC sai đích và gửi lặp

- **Vị trí** `crates/showcore/src/engine.rs:798`, `app/src-tauri/src/lib.rs:61`, `app/src-tauri/src/lib.rs:438`.
- **Mô tả** Engine xét từng đích được cue cho phép, nhưng emission không mang đích cụ thể. Desktop sink gửi mỗi emission đến toàn bộ đầu ra đang bật. Chọn A vẫn gửi đến B. Chọn cả A và B có thể làm mỗi đầu nhận hai gói. Lỗi gửi UDP cũng bị bỏ qua tại sink.
- **Cách tái hiện** Dùng hai UDP receiver loopback với địa chỉ thử nghiệm và một cue chỉ chọn A. So sánh số gói ở từng receiver và số trong diagnostics.
- **Gợi ý sửa** Mang host/port đã được router duyệt đến sink. Gửi một lần cho mỗi đích và chỉ cập nhật thống kê theo kết quả gửi tại socket.
- **Độ chắc chắn** Đã xác minh bằng luồng dữ liệu source. Chưa gửi gói đến Resolume thật.

#### [B02] [Mức độ: High] [Loại: Bug] Pause và Stop bỏ qua nhả Hold

- **Vị trí** `crates/showcore/src/engine.rs:626`, `crates/showcore/src/engine.rs:712`, `app/src-tauri/src/lib.rs:829`.
- **Mô tả** Pause/Stop đưa HoldEnd vào hàng đợi, nhưng desktop chỉ gọi `tick()` khi Playing. Luồng luôn chạy `drain_pending_manual` không xả hàng đợi HoldEnd. Resolume có thể giữ giá trị Hold tới lần Play sau.
- **Cách tái hiện** Phát cue Hold vào receiver loopback, Pause giữa cue và kiểm tra gói nhả ngay sau Pause. Lặp với Stop.
- **Gợi ý sửa** Xả release ngay cả khi clock không chạy. Lưu payload và đích đã phát của Hold để việc sửa cue giữa chừng không làm sai đích hoặc mất release.
- **Độ chắc chắn** Đã xác minh bằng code. Test hiện có ở `engine.rs:1193` kiểm tra ledger nội bộ, chưa xác nhận gói nhả ở desktop.

#### [B03] [Mức độ: High] [Loại: Bug] Audio tự dừng sau một giờ

- **Vị trí** `crates/showcore/src/audio/backend/cpal_backend.rs:138`, `crates/showcore/src/audio/backend/cpal_backend.rs:203`.
- **Mô tả** Thread thiết bị gọi `recv_timeout(3600s)`, rồi hủy stream kể cả khi không nhận lệnh Stop. Handle còn được lưu làm lần Start sau tưởng stream đang sống.
- **Cách tái hiện** Đọc nhánh timeout và trạng thái handle sau khi thread kết thúc. Kiểm thử tự động bằng timeout cấu hình nhỏ, sau đó chạy soak test trên thiết bị.
- **Gợi ý sửa** Chờ tín hiệu dừng hoặc disconnect, phát trạng thái health, và thu hồi handle đã kết thúc.
- **Độ chắc chắn** Đã xác minh trực tiếp theo luồng điều khiển. Chưa chạy một giờ trên audio interface.

#### [B04] [Mức độ: High] [Loại: Bug] Mixer desktop tính vị trí âm thanh theo 30 fps

- **Vị trí** `app/src-tauri/src/lib.rs:4141`, `app/src-tauri/src/lib.rs:2200`, `app/src-tauri/src/lib.rs:2972`, `crates/showcore/src/audio/mixer.rs:515`.
- **Mô tả** Mixer dùng ở callback được tạo với FPS_30. Đổi hoặc mở project khác rate chỉ cập nhật engine và mixer riêng của engine. Sau seek/re-anchor ở 25 fps, 25 frame của project có thể quy đổi thành 0,833 giây sample thay vì 1 giây.
- **Cách tái hiện** So sánh cursor sample sau seek ở project 25 fps với file âm thanh có mốc tại giây 1.
- **Gợi ý sửa** Truyền rate hữu tỉ đến callback mixer cùng trạng thái transport và đồng bộ lại voice khi đổi rate.
- **Độ chắc chắn** Đã xác minh hai mixer và công thức. Chưa đo độ lệch với thiết bị vật lý.

#### [B05] [Mức độ: High] [Loại: Bug] Play từ OSC hoặc LTC có thể chạy clock mà không phát bài

- **Vị trí** `crates/showcore/src/engine.rs:334`, `crates/showcore/src/engine.rs:503`, `crates/showcore/src/engine.rs:675`, `app/src-tauri/src/lib.rs:1402`, `crates/showcore/src/scheduler.rs:102`.
- **Mô tả** Stop xóa bài đang phát. Nút Play desktop chọn bài và mở audio gate, còn Play/Toggle từ OSC hoặc LTC Start gọi đường play clock. Scheduler không lập lịch cue thuộc bài khi playing song là `None`.
- **Cách tái hiện** Với project thử, Play → Stop → Play bằng remote OSC hoặc LTC, so sánh với nút Play.
- **Gợi ý sửa** Dùng một lệnh khởi phát bài chung cho UI, OSC và LTC. Giữ quy tắc chọn bài và xây voice ở cùng điểm.
- **Độ chắc chắn** Đã xác minh bằng source. Chưa thử tín hiệu vật lý.

#### [B06] [Mức độ: High] [Loại: Bug] Mất LTC vẫn tiếp tục phát cue

- **Vị trí** `app/src-tauri/src/lib.rs:804`, `app/src-tauri/src/lib.rs:829`, `crates/showcore/src/chase.rs:95`.
- **Mô tả** Khi dữ liệu hết hạn 500 ms, desktop bỏ qua cập nhật LTC nhưng vẫn tick nếu đang Playing. Quy tắc signal-lost trong chase core không được tuyến desktop gọi.
- **Cách tái hiện** Trong show fixture, bật chase rồi dừng nguồn LTC trước một cue tương lai. Quan sát clock và đầu ra thử nghiệm sau ngưỡng mất lock.
- **Gợi ý sửa** Phát hiện chuyển từ lock sang mất lock, thực thi chính sách Stop hoặc Hold đã định, nhả cue và báo trạng thái lên UI.
- **Độ chắc chắn** Đã xác minh bằng source. Chưa mô phỏng mất dây vật lý.

#### [B07] [Mức độ: High] [Loại: Perf] I/O và decode nằm trên đường realtime

- **Vị trí** `app/src-tauri/src/lib.rs:437`, `app/src-tauri/src/lib.rs:845`, `crates/showcore/src/audio/bridge.rs:293`, `crates/showcore/src/audio/mixer.rs:527`, `crates/showcore/src/audio/decode.rs:192`.
- **Mô tả** Tick giữ mutex khi gọi gửi UDP, có thể phân giải hostname, và thực hiện autosave đồng bộ. Callback audio có đường seek/read/decode file và sẽ phát im lặng nếu không lấy được mixer lock (`bridge.rs:320`). Đây là các điểm deadline có thể bị kéo dài bởi workload không realtime.
- **Cách tái hiện** Dùng receiver loopback và project tải lớn, đo p99/p999 tick, số lần lock thất bại, xrun khi autosave, seek và chỉnh clip.
- **Gợi ý sửa** Đưa I/O ra worker, snapshot nhanh dưới mutex rồi lưu sau, chuẩn bị decode/resample trước và đẩy mẫu qua buffer hữu hạn.
- **Độ chắc chắn** Đã xác minh đường gọi. Mức giật/dropout trên máy diễn chưa được đo.

#### [B08] [Mức độ: High] [Loại: Bug] Lưu bản sao không chép media package

- **Vị trí** `app/src/ProjectBar.tsx:102`, `app/src-tauri/src/lib.rs:2177`, `crates/showcore/src/persist.rs:399`, `crates/showcore/src/media.rs:180`.
- **Mô tả** Save As sử dụng cùng lệnh ghi manifest. Package đích tạo `media/` rỗng và được chọn làm package hiện hành, manifest vẫn trỏ vào media tương đối cũ. Fallback đường dẫn import có thể che lỗi đến khi tệp gốc bị dời.
- **Cách tái hiện** Trên bản thử, nhập WAV, lưu bản sao ở thư mục khác và kiểm tra package mới có bản sao media. Dùng một fixture đã có đầy đủ media trong package nhưng không còn đường dẫn gốc.
- **Gợi ý sửa** Copy hoặc link các media cần dùng vào vùng staging, xác minh manifest tham chiếu hợp lệ rồi mới đổi package hiện hành.
- **Độ chắc chắn** Đã xác minh từ Save As đến ghi manifest và resolve.

#### [B09] [Mức độ: High] [Loại: Bug] Convert nhạc tranh đích và ghi đè nguồn trong batch

- **Vị trí** `app/src-tauri/src/convert.rs:531`, `app/src-tauri/src/convert.rs:830`, `app/src-tauri/src/convert.rs:893`, `app/src-tauri/src/convert.rs:1220`.
- **Mô tả** Hai worker chọn đích trước khi đặt chỗ và dùng tên `.part` cố định theo đích. Hai input trùng basename có thể dùng chung đích kể cả Auto Rename hoặc Skip. Với Ghi đè, chặn ghi nguồn chỉ so với input của job hiện tại, nên `Track.mp3` có thể ghi lên `Track.wav` đang nằm trong cùng batch.
- **Cách tái hiện** Dùng fixture bỏ được, cho hai job song song với hai basename trùng và đối chiếu checksum nguồn/đích qua ba chính sách conflict.
- **Gợi ý sửa** Đặt chỗ đích nguyên tử, bảo vệ toàn bộ input bằng định danh chuẩn hóa, dùng temp độc quyền mỗi job và xuất bản kiểu no-clobber khi phù hợp.
- **Độ chắc chắn** Đã xác minh code của hai đường. Chưa chạy tình huống có tính ghi đè lên dữ liệu người dùng.

#### [B10] [Mức độ: High] [Loại: Bug] Convert xóa tệp mang tên tạm có sẵn

- **Vị trí** `app/src-tauri/src/convert.rs:830`, `app/src-tauri/src/convert.rs:924`.
- **Mô tả** Kiểm tra quyền ghi ghi đè tệp `.sc-convert-write-test` rồi xóa. Job cũng xóa `.part` theo tên cố định trước khi xác lập chính nó tạo ra tệp.
- **Cách tái hiện** Kiểm tra `fs::write` và `remove_file` trong hai nhánh. Test bằng thư mục riêng và tệp sentinel.
- **Gợi ý sửa** Tạo temp tên ngẫu nhiên bằng create-new, giữ quyền sở hữu dưới RAII và chỉ xóa tệp được job tạo.
- **Độ chắc chắn** Đã xác minh source.

#### [B11] [Mức độ: Medium] [Loại: Bug] LTC drop-frame lệch 108 frame ở mốc một giờ

- **Vị trí** `crates/showcore/src/ltc.rs:30`, `app/src-tauri/src/lib.rs:808`, `crates/showcore/src/time.rs:172`.
- **Mô tả** Đường LTC → vị trí chỉ dùng fps danh nghĩa, bỏ qua cờ drop-frame. Ở 29.97 DF, `01:00:00;00` thành 108000 thay vì 107892.
- **Cách tái hiện** Dùng mẫu LTC DF giả lập ở biên phút không chia hết cho 10 và mốc giờ.
- **Gợi ý sửa** Dùng phép chuyển SMPTE của core với rate và cờ DF trước khi chase.
- **Độ chắc chắn** Đã xác minh công thức và điểm gọi.

#### [B12] [Mức độ: Medium] [Loại: Bug] MIDI gộp hai lần bấm nhanh và bỏ qua trim ProgramChange

- **Vị trí** `crates/showcore/src/midi_record.rs:167`, `crates/showcore/src/midi_record.rs:231`, `crates/showcore/src/midi_record.rs:317`.
- **Mô tả** NoteOn thứ hai trong cửa sổ dedupe 2 frame có thể gộp vào take cũ trước bước rút ngắn cue. ProgramChange dạng Point ngoài cửa sổ dedupe lại không gọi logic trim, nên hai block Trigger một giây có thể chồng nhau.
- **Cách tái hiện** Cho hai NoteOn thật của cùng phím cách 1 frame, rồi hai ProgramChange cùng phím cách 5 frame ở 30 fps. Kiểm tra số block và duration.
- **Gợi ý sửa** Dedupe theo nguồn echo/capture, giữ hai lần nhấn vật lý độc lập và dùng cùng quy tắc trim cho Trigger dạng Point.
- **Độ chắc chắn** Đã xác minh theo đường apply trong core. Chưa thử bàn phím vật lý.

#### [B13] [Mức độ: Medium] [Loại: Bug] OSC Learn chặn hai phím chung đích và rebind không xuyên bài

- **Vị trí** `app/src-tauri/src/lib.rs:646`, `app/src-tauri/src/lib.rs:679`, `crates/showcore/src/learn.rs:311`, `crates/showcore/src/model/project.rs:707`, `crates/showcore/src/model/project.rs:792`.
- **Mô tả** Lane có thể tách theo phím, nhưng auto-learn loại địa chỉ đang được phím khác giữ. Cùng một phím đã ghi ở hai bài có thể giữ địa chỉ cũ ở bài kia sau rebind. Các lần xuất hiện cùng một cue trong một bài có chia sẻ địa chỉ.
- **Cách tái hiện** Học cùng clip cho hai phím trên fixture, rồi ghi một phím ở hai bài và đổi map ở một bài. So sánh lane và đích.
- **Gợi ý sửa** Tách định danh lane khỏi ánh xạ. Định nghĩa map chung theo MIDI key hoặc cập nhật đồng nhất các cue theo phạm vi người dùng đã chọn.
- **Độ chắc chắn** Đã xác minh source. Chưa chạy với thiết bị MIDI.

#### [B14] [Mức độ: Medium] [Loại: Bug] Float envelope phát giá trị Trigger dư tại đầu block

- **Vị trí** `crates/showcore/src/scheduler.rs:225`, `crates/showcore/src/scheduler.rs:257`, `crates/showcore/src/engine.rs:750`.
- **Mô tả** Scheduler xếp Trigger với args tĩnh và sau đó xếp sample envelope trong cùng lượt. Nếu chúng khác nhau, đầu nhận có thể thấy một xung không mong muốn.
- **Cách tái hiện** Dùng cue Float có args tĩnh khác điểm đầu envelope và ghi chuỗi giá trị bằng loopback.
- **Gợi ý sửa** Đối với Float có envelope, chỉ phát sample đường cong tại biên bắt đầu.
- **Độ chắc chắn** Đã xác minh hai action được xếp và gửi.

#### [B15] [Mức độ: Medium] [Loại: Bug] Waveform trống sau khi mở lại project

- **Vị trí** `app/src-tauri/src/lib.rs:2968`, `app/src-tauri/src/lib.rs:3122`, `app/src/App.tsx:318`.
- **Mô tả** Load xóa cache peaks trong RAM. Lệnh waveform chỉ đọc cache trong RAM dù package có peaks trên đĩa, frontend đánh dấu đã fetch cả khi nhận mảng rỗng.
- **Cách tái hiện** Mở lại project có clip và peaks hợp lệ trong phiên mới, quan sát waveform trước khi import/relink thêm.
- **Gợi ý sửa** Nạp lazy từ cache package hoặc tái tạo nếu thiếu. Cache frontend theo document/media revision và phân biệt rỗng với chưa sẵn sàng.
- **Độ chắc chắn** Đã xác minh toàn bộ đường từ load đến hiển thị.

#### [B16] [Mức độ: Medium] [Loại: Bug] Autosave báo sai sau Save và ảnh khôi phục project mới không tới UI

- **Vị trí** `app/src-tauri/src/lib.rs:2184`, `app/src-tauri/src/lib.rs:2853`, `app/src-tauri/src/lib.rs:2876`, `crates/showcore/src/persist.rs:424`, `crates/showcore/src/persist.rs:434`.
- **Mô tả** Save ghi mirror sau manifest, còn Recovery dựa vào mtime lớn hơn, nên cùng một nội dung có thể bị báo có bản mới. Với project chưa có package, worker ghi scratch, nhưng API trạng thái và Recover chỉ nhìn package hiện hành. Mirror cũng ghi thẳng vào tệp thay vì publish nguyên tử.
- **Cách tái hiện** Save một project thử, kiểm tra recovery sau khi mtime phân biệt được. Riêng project chưa lưu, kiểm tra API khi scratch đã tồn tại.
- **Gợi ý sửa** So revision hoặc hash, nhập scratch vào quy trình khôi phục và ghi mirror bằng temp + rename.
- **Độ chắc chắn** Đã xác minh source. Mtime thực tế phụ thuộc độ phân giải hệ thống tệp.

#### [B17] [Mức độ: Medium] [Loại: Security] Resolve media thiếu ranh giới package

- **Vị trí** `crates/showcore/src/media.rs:180`, `crates/showcore/src/persist.rs:455`, `crates/showcore/src/model/project.rs:1311`.
- **Mô tả** Đường dẫn tương đối từ manifest được join trực tiếp và kiểm tra tồn tại, thiếu kiểm tra containment/canonical identity. Fallback đường dẫn gốc cũng tự động cấp lại quyền truy cập vào tệp cũ. Ảnh hưởng đã xác minh là ranh giới đọc file của package, chưa xác định tác động khác.
- **Cách tái hiện** Rà soát code và thêm test hợp đồng từ chối đường dẫn ngoài package trong suite cô lập.
- **Gợi ý sửa** Kiểm tra thành phần path, ràng buộc canonical path vào gốc media, phân biệt tham chiếu package với nguồn ngoài đã được người dùng chọn lại.
- **Độ chắc chắn** Đã xác minh thiếu guard bằng source. Không thử trên dữ liệu ngoài phạm vi.

#### [B18] [Mức độ: Medium] [Loại: Bug] OGG truyền sai tham số và WAV Gốc có thể hạ xuống 16-bit

- **Vị trí** `app/src-tauri/src/convert.rs:383`, `app/src-tauri/src/convert.rs:585`, `app/src-tauri/src/convert.rs:630`, `app/src-tauri/src/convert.rs:658`.
- **Mô tả** Vorbis nhận `-q:a q7` thay vì một giá trị số. Probe WAV float 32-bit trả `bits_per_sample` dạng số nhưng parser dùng `as_str()`, nên mặc định WAV Gốc có thể chọn 16-bit. FFmpeg trên máy thử thiếu encoder libvorbis nên nút OGG hiện bị vô hiệu.
- **Cách tái hiện** Dùng audio tổng hợp và kiểm tra ffprobe JSON. FFmpeg báo `Expected number for q:a` với `q7`.
- **Gợi ý sửa** Truyền quality số, đọc bit depth cả dạng số và chuỗi, lấy sample format/codec để phân biệt float và integer.
- **Độ chắc chắn** Đã kiểm tra cú pháp bằng CLI và dữ liệu probe. Chưa chạy encode Vorbis thành công vì encoder thiếu.

#### [B19] [Mức độ: Medium] [Loại: Bug] Cancel và publish Convert chưa nhất quán

- **Vị trí** `app/src-tauri/src/convert.rs:849`, `app/src-tauri/src/convert.rs:893`, `app/src-tauri/src/convert.rs:1013`, `app/src-tauri/src/convert.rs:1078`, `app/src-tauri/src/convert.rs:1257`.
- **Mô tả** Cancel chụp PID một lần, nên có thể bỏ qua child phát sinh giữa kiểm tra và đăng ký. Bắt đầu batch kiểm tra và gắn run trong hai vùng khóa. Rename lỗi để lại `.part` rồi bỏ theo dõi nó.
- **Cách tái hiện** Dùng worker giả có barrier trước register PID, và đích fixture làm rename lỗi, kiểm tra process và staging sau Cancel.
- **Gợi ý sửa** Đăng ký run/child và hủy theo transaction của runner. Dùng cleanup sở hữu temp đến khi publish thành công.
- **Độ chắc chắn** Đã xác minh các khoảng race và nhánh lỗi. Chưa stress scheduler thực.

#### [B20] [Mức độ: Medium] [Loại: Bug] Tự phát hiện FFmpeg có thể báo sẵn sàng sai

- **Vị trí** `app/src-tauri/src/convert.rs:223`, `app/src-tauri/src/convert.rs:302`, `app/src/ConvertPanel.tsx:493`, `tools/bundle_macos.sh:21`.
- **Mô tả** Phiên bản đọc không kiểm exit status, FFprobe chưa được chạy thử, ứng viên đầu có thể che ứng viên tốt. UI hướng dẫn dùng `binaries/` nhưng script bundle không chép thư mục này. Đối số file đã đi theo vector, không qua shell.
- **Cách tái hiện** Dùng fixture executable lỗi có stdout và một cặp hợp lệ ở vị trí dự phòng. So sánh status với kết quả convert.
- **Gợi ý sửa** Xác thực cả hai binary, thử fallback khi ứng viên lỗi, và làm cho cách đóng gói khớp thông báo UI.
- **Độ chắc chắn** Đã xác minh source và cấu trúc bundle. PATH khi mở từ Finder chưa được đo riêng.

#### [B21] [Mức độ: Medium] [Loại: Perf] Import audio giữ toàn bộ file và buffer phân tích

- **Vị trí** `crates/showcore/src/media.rs:104`, `app/src-tauri/src/lib.rs:3071`, `app/src-tauri/src/lib.rs:3086`.
- **Mô tả** Import đọc toàn bộ file vào RAM để hash/copy, rồi phân tích vào vector mono cấp phát theo total frames trước khi áp giới hạn 60 triệu mẫu. Với nhạc dài hoặc nhiều import, giới hạn đọc không bảo vệ bước cấp phát.
- **Cách tái hiện** Đo RSS và độ trễ IPC khi import fixture nhiều giờ, đồng thời kiểm waveform phần cuối vượt giới hạn phân tích.
- **Gợi ý sửa** Stream hash/copy, tạo peaks theo block có giới hạn và đưa công việc khỏi command đồng bộ.
- **Độ chắc chắn** Đã xác minh thuật toán và giới hạn. Chưa đo RSS trên file show lớn.

#### [B22] [Mức độ: Medium] [Loại: Bug] Preview Speed không đổi tốc độ sample thực

- **Vị trí** `crates/showcore/src/audio/mixer.rs:523`, `crates/showcore/src/audio/mixer.rs:569`, `crates/showcore/src/audio/mixer.rs:650`, `crates/showcore/src/audio/mixer.rs:1075`.
- **Mô tả** Tốc độ chỉ được áp vào state trung gian, sau đó cursor bị cập nhật theo số sample ở 1× hoặc chỉ theo tỷ lệ sample rate. Test hiện tại còn mong mẫu nguồn tăng ở 1× giữa các block.
- **Cách tái hiện** Dùng ramp sample xác định được vị trí ở 0.5× và 2×, đối chiếu cursor và thời lượng.
- **Gợi ý sửa** Dùng speed trong bước cursor/resampling thực tế và viết test so sánh hai tốc độ khác nhau.
- **Độ chắc chắn** Đã xác minh phép cập nhật từ source. Chưa nghe qua output vật lý.

#### [B23] [Mức độ: Medium] [Loại: Bug] Trim có biên cứng dễ tạo click

- **Vị trí** `crates/showcore/src/audio/mixer.rs:344`, `crates/showcore/src/audio/mixer.rs:483`, `crates/showcore/src/audio/mixer.rs:653`.
- **Mô tả** Ở biên clip, mixer chuyển từ im lặng sang raw sample hoặc ngược lại. Khi sample biên khác 0 sẽ có bước nhảy biên độ, kể cả khi seek đúng.
- **Cách tái hiện** Tạo waveform tổng hợp cắt ở sample khác 0, render offline và so delta qua biên.
- **Gợi ý sửa** Fade vài ms ở biên không liền mạch, thêm kiểm thử để không làm hụt biên của các clip nối liên tục.
- **Độ chắc chắn** Đã xác minh bước nhảy theo thuật toán. Chưa đo độ nghe thấy trên thiết bị.

#### [B24] [Mức độ: Low] [Loại: Dead code] Clippy core dừng vì nhánh LTC vô hiệu

- **Vị trí** `crates/showcore/src/ltc.rs:377`.
- **Mô tả** So sánh chỉ số unsigned `i >= 0` luôn đúng. Thân chỉ tính rồi bỏ biến. Lint `absurd_extreme_comparisons` làm Clippy exit 101.
- **Cách tái hiện** `cd crates/showcore && cargo clippy --all-targets`.
- **Gợi ý sửa** Xóa nhánh thừa nếu không còn chức năng dự định và thêm Clippy core vào gate.
- **Độ chắc chắn** Đã chạy và quan sát lỗi.

#### [B25] [Mức độ: Low] [Loại: Bug] Convert giữ tag nhưng bỏ ảnh bìa

- **Vị trí** `app/src-tauri/src/convert.rs:685`.
- **Mô tả** `-map_metadata 0` giữ tag như title, nhưng `-vn` luôn loại video stream, kể cả attached cover. Nếu tính cả bìa trong chữ «metadata», lựa chọn hiện tại thiếu phần này.
- **Cách tái hiện** Kiểm media test có attached picture và so stream sau convert. Tùy chọn title đã được chạy riêng bằng FLAC tổng hợp.
- **Gợi ý sửa** Làm rõ phạm vi giữ tag hoặc map riêng attached picture với container hỗ trợ.
- **Độ chắc chắn** Đã kiểm tag bằng CLI và xác minh tùy chọn loại video stream bằng source.

#### [B26] [Mức độ: Medium] [Loại: Bug] Inspector cho phép TRIM OUT vượt hết file

- **Vị trí** `app/src/Inspector.tsx:306`, `app/src-tauri/src/lib.rs:2445`.
- **Mô tả** Cả form và command chỉ yêu cầu TRIM OUT lớn hơn TRIM IN. Backend cập nhật độ dài block theo giá trị đó mà không kiểm tra thời lượng media, nên timeline có thể hiển thị clip dài hơn phần âm thanh có thể phát.
- **Cách tái hiện** Dùng một file thử dài 5 giây, nhập TRIM OUT là 10 giây và so block với thời điểm decoder hết dữ liệu.
- **Gợi ý sửa** Dùng cùng giới hạn nguồn và quy tắc overlap cho Inspector lẫn kéo mép clip. Hiển thị lỗi validate hoặc giá trị được giới hạn.
- **Độ chắc chắn** Đã xác minh điều kiện và cập nhật duration từ source.

### Frontend logic

#### [F01] [Mức độ: High] [Loại: Bug] New/Open có thể bỏ qua xác nhận mất chỉnh sửa

- **Vị trí** `app/src/ProjectBar.tsx:29`, `app/src/ProjectBar.tsx:76`, `app/src-tauri/src/lib.rs:2812`, `app/src-tauri/src/lib.rs:2949`.
- **Mô tả** Guard đọc trạng thái poll mỗi 700 ms và xem trạng thái chưa biết như sạch. Chỉnh sửa rồi chọn File mới hoặc Mở trước poll kế tiếp có thể thay project và xóa lịch sử.
- **Cách tái hiện** Với project thử, trì hoãn poll status và thực hiện chỉnh cue → New ngay, kiểm có hiện confirm.
- **Gợi ý sửa** Lấy trạng thái có thẩm quyền lúc hành động, dùng revision token xác nhận ở backend để tránh race tiếp theo.
- **Độ chắc chắn** Đã xác minh bằng source. Không thử bỏ dữ liệu thật.

#### [F02] [Mức độ: Medium] [Loại: Bug] Kéo thẳng đứng không đổi lane

- **Vị trí** `app/src/Timeline.tsx:1255`, `app/src/Timeline.tsx:1271`.
- **Mô tả** Pointer handler return nếu frame sau làm tròn chưa đổi, trước khi đọc lane đích. Di chuyển dọc giữ nguyên frame không thể đổi lane.
- **Cách tái hiện** Kéo một block duy nhất từ V1 lên V2 với X giữ nguyên. Lặp với hai lane audio có thể chỉnh.
- **Gợi ý sửa** Chuẩn hóa và so cả cặp frame/lane trước khi bỏ qua cập nhật.
- **Độ chắc chắn** Đã xác minh thứ tự điều kiện.

#### [F03] [Mức độ: Medium] [Loại: Bug] Hit-test chọn cue nằm dưới

- **Vị trí** `app/src/Timeline.tsx:274`, `app/src/timelineInteraction.ts:194`, `app/src-tauri/src/lib.rs:996`.
- **Mô tả** Canvas vẽ cue bắt đầu muộn đè lên cue sớm, còn hit-test trả phần tử khớp đầu tiên theo thứ tự DTO từ sớm đến muộn.
- **Cách tái hiện** Tạo hai block cùng lane chồng nhau, click phần giao. Fixture Node trả ID block cũ trong khi block mới nằm trên.
- **Gợi ý sửa** Duyệt hit-test ngược đúng draw order, kể cả tie-break theo ID.
- **Độ chắc chắn** Đã xác minh bằng source và fixture Node.

#### [F04] [Mức độ: Medium] [Loại: Bug] Đặt audio theo playhead của bài khác

- **Vị trí** `app/src/App.tsx:124`, `app/src/App.tsx:302`, `app/src/MediaLibrary.tsx:267`.
- **Mô tả** Nút đặt audio không truyền frame nên fallback về clock global. Khi A đang phát và người dùng xem B, clip vào timeline B tại thời điểm của A thay vì playhead hiển thị của B.
- **Cách tái hiện** Chạy A trên fixture, xem B đã đặt con trỏ riêng, rồi bấm thêm audio vào A1 của B.
- **Gợi ý sửa** Lấy frame từ playhead của bài đích và truyền rõ qua entry point khi nhấn nút.
- **Độ chắc chắn** Đã xác minh bằng source.

#### [F05] [Mức độ: Medium] [Loại: Bug] Listener IPC có thể sống sau unmount

- **Vị trí** `app/src/App.tsx:602`, `app/src/ConvertPanel.tsx:257`, `app/src/ConvertPanel.tsx:338`, `app/src/main.tsx:6`.
- **Mô tả** Cleanup chỉ gọi unsubscribe nếu promise đăng ký đã giải quyết. StrictMode dev hoặc đóng/mở nhanh có thể để lại listener cũ. Dirty close có thể tạo nhiều prompt, Convert có thể nhận sự kiện từ panel đã đóng.
- **Cách tái hiện** Fake `listen` giải quyết sau unmount, xác nhận mỗi registration đều được dọn. Lặp với drag/drop.
- **Gợi ý sửa** Dùng cờ disposed và gọi unsubscribe ngay khi promise hoàn thành muộn, như cách panel tài liệu đang làm.
- **Độ chắc chắn** Đã xác minh race bằng source.

#### [F06] [Mức độ: Medium] [Loại: Bug] Mở lại Convert nhạc mất trạng thái batch

- **Vị trí** `app/src/ConvertPanel.tsx:202`, `app/src/ConvertPanel.tsx:234`, `app/src/ConvertPanel.tsx:428`, `app/src/ConvertPanel.tsx:573`.
- **Mô tả** Đóng panel có thể để backend tiếp tục hoặc tạm dừng. Mở lại lấy danh sách file nhưng reset running/paused false, khiến Resume và Cancel không dùng được. Có thêm race nếu finished đến trước lúc lệnh start đặt running true.
- **Cách tái hiện** Start hai file thử, Pause, đóng và mở lại. Kiểm khả năng Resume và Cancel.
- **Gợi ý sửa** Hydrate snapshot theo run ID, nhận event theo run và lấy backend làm nguồn trạng thái.
- **Độ chắc chắn** Đã xác minh state khởi tạo và luồng callback.

#### [F07] [Mức độ: Medium] [Loại: Bug] Inspector SMPTE không đồng nhất với engine

- **Vị trí** `app/src/Inspector.tsx:624`, `app/src/uiFormat.ts:65`, `crates/showcore/src/model/cue.rs:165`, `crates/showcore/src/scheduler.rs:307`.
- **Mô tả** Parser Inspector không chấp nhận dấu chấm phẩy DF. `00:01:00;02` trả null trong fixture Node. Trường `smpte_frame` được lưu và hiển thị, nhưng scheduler chỉ dùng `instance.start_frame`, chưa thấy đường phát theo anchor SMPTE như model mô tả.
- **Cách tái hiện** Nhập label DF ở project 29.97, riêng anchor, đặt SMPTE khác frame block rồi so frame phát trên receiver thử.
- **Gợi ý sửa** Dùng conversion DF có thẩm quyền và quyết định hợp đồng anchor, sau đó nối scheduler hoặc bỏ affordance gây hiểu sai.
- **Độ chắc chắn** Đã xác minh parser bằng fixture và scheduler bằng source.

#### [F08] [Mức độ: Low] [Loại: UI] Xóa điểm Envelope làm mất click kế tiếp

- **Vị trí** `app/src/EnvelopeEditor.tsx:120`, `app/src/EnvelopeEditor.tsx:156`.
- **Mô tả** Sau hai click của double-click, handler đặt cờ `dbl`. Cờ này còn tồn tại tới click tiếp theo ở vùng trống và nuốt thao tác thêm điểm.
- **Cách tái hiện** Double-click xóa một điểm, rồi click một lần ở vùng trống.
- **Gợi ý sửa** Dựa vào handler điểm và event propagation để tránh tạo điểm trong double-click, không để cờ tồn tại sang thao tác sau.
- **Độ chắc chắn** Đã xác minh trình tự sự kiện và source.

### UI

#### [U01] [Mức độ: High] [Loại: UI] Convert nhạc để phím tắt thao tác show phía sau

- **Vị trí** `app/src/App.tsx:625`, `app/src/App.tsx:655`, `app/src/ConvertPanel.tsx:467`.
- **Mô tả** Global hotkey chỉ được chặn cho panel tài liệu. Space kích hoạt Play/Pause và Delete đi vào chọn timeline phía sau. Escape chạm trạng thái timeline, không đóng Convert nhạc.
- **Cách tái hiện** Mở Convert nhạc trong browser mock, bấm Space rồi Escape. Nút Play chuyển active và panel vẫn mở.
- **Gợi ý sửa** Dùng modal có focus đúng, chặn hotkey show khi modal mở, định nghĩa Escape riêng theo trạng thái batch.
- **Độ chắc chắn** Đã tái hiện Space và Escape trong browser mock. Delete xác minh bằng code. Không phát ra thiết bị.

#### [U02] [Mức độ: Medium] [Loại: UI] Thanh công cụ tràn ở kích thước cửa sổ tối thiểu

- **Vị trí** `app/src-tauri/tauri.conf.json:16`, `app/src/styles.css:904`, `app/src/styles.css:947`, `app/src/MenuBar.tsx:300`.
- **Mô tả** Ở viewport 900 × 560, browser mock có chiều rộng tài liệu vượt viewport 145 px. Các cụm rail và nút cố định cạnh nhau. Ở 1440 × 850 không ghi nhận root overflow.
- **Cách tái hiện** Mở main UI ở 900 × 560 và kiểm bounding box từng nút toolbar.
- **Gợi ý sửa** Đặt breakpoint giảm độ rộng rail hoặc chuyển các phần phụ sang menu, đảm bảo nút vận hành quan trọng nằm trong khung.
- **Độ chắc chắn** Đã đo browser mock ở cả hai viewport. Chưa đo lại trên màn hình non-Retina vật lý.

#### [U03] [Mức độ: Medium] [Loại: UI] Menu ngữ cảnh có thể bị cắt khỏi timeline

- **Vị trí** `app/src/Timeline.tsx:922`, `app/src/Timeline.tsx:1386`, `app/src/styles.css:66`, `app/src/styles.css:385`.
- **Mô tả** Menu luôn neo lệch +8 px và có chiều rộng tối thiểu, trong khi vùng cha cắt overflow. Gần mép phải/dưới, một phần hoặc toàn bộ menu nằm ngoài vùng nhìn.
- **Cách tái hiện** Right-click cách mép phải của timeline dưới 8 px, lặp ở mép dưới.
- **Gợi ý sửa** Đo menu và clamp vị trí hoặc render qua portal có xử lý va chạm biên.
- **Độ chắc chắn** Đã xác minh bằng CSS và phép đặt tọa độ.

#### [U04] [Mức độ: Medium] [Loại: Perf] Cue dài ngoài viewport vẫn tiêu tốn redraw

- **Vị trí** `app/src/Timeline.tsx:385`, `app/src/Timeline.tsx:691`.
- **Mô tả** Cue ẩn hoặc chưa map chỉ cần giao viewport để vào vẽ sọc, nhưng vòng lặp chạy qua cả chiều rộng block. Ở zoom 200 px/frame, một cue 10 phút tại 30 fps có khoảng 600.000 bước sọc trước khi clip ở raster. Mỗi frame thay đổi lại chạy draw.
- **Cách tái hiện** Fixture cue dài, zoom cao, chỉ để lộ vài pixel, đo thời gian `draw` và frames dropped.
- **Gợi ý sửa** Giới hạn geometry trước khi lặp theo viewport và cân nhắc render playhead trên lớp riêng.
- **Độ chắc chắn** Đã xác minh giới hạn vòng lặp và số bước theo code. Chưa benchmark.

#### [U05] [Mức độ: Medium] [Loại: UI] Chọn block MIDI trên lane R không mở thao tác MAP

- **Vị trí** `app/src/App.tsx:869`, `app/src/Timeline.tsx:1053`, `app/src/MidiRecBar.tsx:84`.
- **Mô tả** Timeline chọn ID instance, nhưng MIDI REC bar chỉ tìm selection trong danh sách ID cue. Chọn một block đã ghi có thể làm nút gán hoặc phát OSC bị vô hiệu dù cue tồn tại.
- **Cách tái hiện** Trên fixture có block ghi ở lane R, chọn block từ canvas, mở MAP và quan sát nút.
- **Gợi ý sửa** Resolve instance ID thành cue ID trước khi truyền selection.
- **Độ chắc chắn** Đã xác minh kiểu ID và điều kiện UI.

#### [U06] [Mức độ: Medium] [Loại: UI] Công cụ tài liệu có thể bị ứng dụng thoát giữa batch

- **Vị trí** `app/src/DocumentImagesPanel.tsx:269`, `app/src/ProjectBar.tsx:163`, `app/src-tauri/src/document_images/mod.rs:509`.
- **Mô tả** Panel chặn nút đóng khi bận, nhưng listener Cmd+Q của ProjectBar vẫn độc lập. Thoát giữa batch có thể để vùng staging ẩn lại trong thư mục đích. Các ảnh hoàn tất của batch khác vẫn nằm riêng.
- **Cách tái hiện** Kiểm đường shortcut trong fixture chạy dài, quan sát commit của thư mục đầu ra và cleanup khi thoát có kiểm soát.
- **Gợi ý sửa** Dùng cùng trạng thái hoạt động cho quy trình Quit, chờ hoàn tất hoặc hủy có cleanup.
- **Độ chắc chắn** Đã xác minh hai đường đóng độc lập. Không gián đoạn job thật để thử.

## 3. Kết quả công cụ

| Lệnh hoặc kiểm tra | Kết quả |
|---|---|
| `bash tools/check.sh` | Exit 0. 692 core unit test release. 183 test frontend. Revision audit 20 command. 129 khai báo/đăng ký/bridge khớp tên, 7 command được loại khỏi yêu cầu có UI theo chủ ý. Rust build và hai TypeScript check qua. |
| Core `cargo clippy --all-targets` | Exit 101. Lỗi `absurd_extreme_comparisons` ở `crates/showcore/src/ltc.rs:377`. Cảnh báo đáng chú ý gồm `queue_capacity` chưa dùng, API XML/atomic deprecated và dead code. |
| Tauri `cargo clippy --all-targets` | Exit 0. Cảnh báo unreachable `color` ở `app/src-tauri/src/lib.rs:1694`, nhánh màu instance ở `lib.rs:1719` bị nhánh shared ở `lib.rs:1689` bắt trước. Cũng có unused imports và warning core. |
| Core `cargo test` | Exit 0. 692 test lib, thêm 8 test ở các target có test, 0 fail. Các binary benchmark không có test case mặc định. |
| Tauri `cargo test` | Exit 0. 23 test lib qua, 3 ignored cần dependencies/fixture ngoài. 3 test integration sizing qua. |
| `npx --no-install tsc --noEmit` và `tsc -p tsconfig.test.json` | Cả hai qua. |
| ESLint | Không có cấu hình, script hoặc dependency ESLint trong app. |
| Browser mock Edge | UI ở 900 × 560 và 1440 × 850, DPR giả lập 1 và 2. Tái hiện hotkey Convert nhạc và overflow 900 px. Modal tài liệu mở và đóng được với Escape khi rảnh. |
| Bản macOS đã build | Xem lại cửa sổ đang chạy và kết quả lần kiểm tra native trước đó. Các chế độ tài liệu đã chuyển qua lại đúng với fixture PPTX. Không đo audio/OSC/MIDI/LTC bằng phần cứng trong lượt review. |

## 4. Kế hoạch sửa đề xuất

| Thứ tự | Nhóm và độ khó | Kiểm thử nên bổ sung |
|---|---|---|
| 1 | Cô lập output và sửa Hold/transport/LTC. Cao. | Hai receiver loopback, SAFE/LIVE, Hold mid-block Pause/Stop, remote Play sau Stop, LTC mất lock và DF. |
| 2 | Bảo vệ dữ liệu khi Save As, New/Open và Convert. Cao. | Package mở được sau khi dời file nguồn, revision guard, hai worker trùng basename, checksum input, tệp sentinel và cancellation đúng lúc spawn. |
| 3 | Ổn định audio theo rate/device và tách I/O khỏi realtime. Cao. | Seek sample-accurate ở 25/29.97/60 fps, 48/96 kHz device swap, soak >60 phút, p99 deadline, xrun, waveform reload và biên trim. |
| 4 | Chuẩn hóa MIDI/Float. Vừa. | Hai lần nhấn trong 1–2 frame, ProgramChange, hai phím cùng địa chỉ nhưng lane độc lập, rebind nhiều bài và envelope không phát dư. |
| 5 | Khóa phím tắt modal, sửa tương tác canvas và rejoin batch. Vừa. | Test native/DOM cho focus, Escape, Space, lifecycle event, kéo chỉ đổi lane, hit-test chồng, menu mép và viewport tối thiểu. |
| 6 | Đưa Clippy vào đường kiểm tra và thử converter theo ma trận codec. Thấp đến vừa. | WAV float 32-bit, OGG khi có libvorbis, MP3/WAV/FLAC/M4A, tag và bìa, FFmpeg/FFprobe thiếu hoặc không chạy được, đường dẫn Unicode. |

## 5. Những gì chưa kiểm tra được

- Không tìm thấy `PROMPT_SONNET.md` trong repo. Dùng `CODE-STRUCTURE.md`, cấu hình hiện tại và source làm căn cứ. Graphify là bản chỉ mục có sẵn, số dòng trong báo cáo lấy từ source hiện tại.
- Chưa chạy soak test một giờ, đo drift/xrun bằng audio interface, kiểm MIDI thực, ngắt LTC vật lý hoặc dùng nhiều Resolume thật. Các phát hiện liên quan phân biệt rõ luồng code với tác động chưa đo.
- Chưa chạy ma trận toàn bộ codec, thiết lập Finder PATH, filesystem lỗi/đầy, benchmark timeline rất lớn hoặc mọi thiết lập màn hình. Lần đo browser có đọc canvas backing store, nhưng số đo ngắn chưa đủ để kết luận HiDPI sai trên bản native.
- Fixture tài liệu xác minh output cơ bản và preview đã sửa. Chưa đối chiếu layout Office phức tạp bằng Microsoft Office, mọi loại media PPT đời cũ hoặc PDF có UserUnit và transparency mask khác chuẩn soft mask.
- Rà IPC theo registration, typed bridge và các đường được nêu. Audit tên command không thay thế test schema runtime cho mọi tham số và event trên cả cửa sổ Mini/Monitor. Chưa test Windows.
