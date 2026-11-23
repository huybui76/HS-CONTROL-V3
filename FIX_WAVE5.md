# Đợt 5 · Frontend và UI

Nhánh `fix/wave5-ui` tạo từ `fix/wave4-midi-rec` tại `f3e5c12`. Commit này chưa có trong `main` khi tạo nhánh.

| Mục | Trạng thái | Commit | Test hồi quy |
| --- | --- | --- | --- |
| U01 | Đã sửa | `2ecd6fc` | Browser mock mở Convert, kiểm vòng Tab, bấm Space, Delete, Escape rồi kiểm transport và selection. Kịch bản batch bận trong F06 kiểm hộp lựa chọn khi bấm Escape. |
| F05 | Đã sửa | `23d080d` | Hai test Node cho đăng ký IPC resolve sau unmount và sau chu kỳ setup, cleanup, setup của StrictMode. Mỗi registration được dọn một lần. |
| F06 | Đã sửa | `a07b693` | Browser mock Pause hai job, đóng panel để chạy nền, mở lại, Resume và Cancel. Test riêng cho sự kiện finished đến trước phản hồi Start. |
| U05 | Đã sửa | `127bb37` | Fixture R1 xác nhận selection là ID block vẫn resolve được cue ID dùng cho MAP và Play OSC. |
| F02 | Đã sửa | `75b72e2` | Test kéo ngang giữ nguyên frame khi đổi V1→V2 và A1→A2. |
| F03 | Đã sửa | `b5e440d` | Test hai block chồng nhau, gồm hòa frame và thứ tự ID. Hit-test chọn block vẽ trên cùng. |
| F04 | Đã sửa | `7150caa` | Browser mock đang phát A ở frame 900, xem B ở frame 87. Nút +A1 gửi vị trí đặt clip bằng 87. |
| F08 | Đã sửa | `ef7ddf5` | Sự kiện chuột trên SVG xóa điểm bằng double-click rồi click một lần ở vùng trống để thêm điểm. |
| U03 | Đã sửa | `1ccb807` | Browser mock phát sự kiện chuột phải cách mép timeline 3 px theo cả hai trục, đo toàn bộ menu và kiểm đóng bằng Escape. |
| U02 | Đã sửa | `40296fc` | Browser mock đo root và từng nút Play, Stop, trạng thái kết nối core, MIDI REC và Lưu ở 900×560, 1280×720, 1440×850. Root từng rộng 1.045 px ở cửa sổ 900 px. Sau sửa, root có chiều rộng bằng viewport ở cả ba kích thước. |
| F07 | Đã sửa | `627ca19`, `0df0ba9` | Browser mock và test Node đối chiếu nhãn DF với core. UDP loopback kiểm anchor một lần mỗi epoch, độc lập với block. Test engine kiểm phạm vi bài, SAFE/LIVE, LTC chase và nhả Hold về đích ban đầu khi mất LTC. |
| U06 | Đã sửa | `8780448` | Browser mock kiểm Cmd+Q với lựa chọn chờ hoặc hủy, và sự kiện yêu cầu thoát từ native. Test Rust hủy giữa batch, kiểm dọn staging và chỉ dọn thư mục mồ côi có dấu nhận diện khi khởi động lại. |
| U04 | Đã sửa | `44b78f3` | Browser mock đo cùng fixture trước và sau. Test hồi quy đếm số lệnh `stroke()` và kiểm phần cue còn hiển thị vẫn có sọc. |

## Kiểm chứng

Mỗi mục đã sửa có test thất bại trên mã cũ trước khi áp dụng bản sửa. Sau từng mục đã chạy `bash tools/check.sh`, `cargo test` cho `crates/showcore` và `app/src-tauri`, `npx tsc --noEmit` trong `app`, và bộ test frontend Node.

Lần chạy cuối có 726 test showcore, 50 test Tauri, 192 test frontend Node và 15 test browser đạt, gồm test hiệu năng U04. Bộ Tauri mặc định bỏ qua ba test cần công cụ hoặc fixture ngoài. Hai test PDF dùng Poppler đã được chạy riêng và đạt. Test LibreOffice cần `HS_DOCUMENT_FIXTURES`. Browser runner giới hạn thời gian kết nối DevTools và thử khởi động lại một lần nếu bước kết nối lỗi. Lượt chạy xác minh cuối qua 14 test browser thường và một test benchmark chạy riêng.

### Số đo U04

Edge headless trên Apple M1 Max, cửa sổ 1280×720 và canvas rộng 846 CSS px. Fixture có cue ẩn dài 10 phút ở 30 fps (18.000 frame), zoom 200 px/frame và còn 50 px nhìn thấy. Mỗi cấu hình chạy ba lượt khoảng 3,017 giây trên Vite. Lấy các mẫu thời gian `draw` từ số đo sẵn có của timeline, cập nhật khi giá trị hiển thị thay đổi. Nhịp hiển thị rớt được tính từ các khoảng trống `requestAnimationFrame` so với nhịp đo lúc đứng yên khoảng 16,7 ms. Cột frame transport bỏ qua đếm frame nguồn 30 fps vắng mặt trong các snapshot thấy được ở frontend.

| Cấu hình và lượt | Mẫu draw | Median (ms) | p95 (ms) | Max (ms) | Nhịp hiển thị rớt | Frame transport bỏ qua |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Trước 1 | 64 | 38,9 | 39,4 | 39,6 | 37 | 19 |
| Trước 2 | 59 | 38,8 | 39,4 | 39,5 | 39 | 20 |
| Trước 3 | 66 | 39,0 | 39,4 | 44,2 | 40 | 20 |
| Sau 1 | 28 | 0,2 | 0,2 | 0,3 | 0 | 1 |
| Sau 2 | 31 | 0,2 | 0,2 | 1,1 | 0 | 1 |
| Sau 3 | 38 | 0,1 | 0,2 | 0,2 | 0 | 0 |

Lượt xác minh sau đó cho p95 0,2 ms ở cả ba lần và số nhịp rớt lần lượt 1, 0 và 0.

Test đếm `stroke()` trên một redraw giảm từ 600.012 xuống 20 lượt. Vòng lặp giữ nhịp sọc theo tọa độ gốc của cue và chỉ xét các đường chéo có thể giao viewport. Số đo sau sửa đạt ngân sách một refresh trong fixture, nên giữ playhead trên canvas hiện tại. Có thể lặp lại phép đo bằng `HS_UI_PERF=1 node --test tools/ui-timeline-perf.test.mjs` khi Vite phục vụ ở cổng 5193.

## F07 · Hợp đồng SMPTE sau khi chọn A

Trước khi sửa, `smpte_frame` chỉ được lưu và hiển thị. Scheduler lập lịch theo `instance.start_frame`. Hiện anchor chạy khi clock hiển thị tới mốc, tính bằng frame transport cộng offset project, kể cả khi transport chạy LTC chase. Offset của từng bài nằm ngoài phép tính này.

- Chỉ cue thuộc bài đang phát được xét. Anchor được kích hoạt tối đa một lần mỗi epoch và không phát trước do timeline lookahead. Seek qua mốc không phát bù. Seek về đúng mốc hoặc chạy qua mốc trong epoch mới sẽ phát lại.
- Anchor dùng mode, args, duration mặc định và routing của định nghĩa cue. Anchor Trigger phát một gói tới mỗi đích hợp lệ. Hold dùng độ dài mặc định và nhả về đích đã nhận lúc bắt đầu. Float tĩnh lặp theo nhịp Float hiện có trong cửa sổ mặc định. Envelope riêng đi theo block timeline.
- Các block tiếp tục có lịch riêng. Nếu đặt block và anchor của cùng cue vào cùng thời điểm, cả hai lần phát đều hợp lệ. Nếu mốc nhỏ hơn offset project, mốc đó đã nằm trước điểm đầu của clock hiển thị.
- Ước lượng lúc chọn phương án là 2–4 ngày kỹ thuật cho nối scheduler, hoặc nửa đến một ngày nếu ẩn trường hay chuyển thành chỉ đọc. Cả hai phương án đều bảo toàn metadata cũ. Quyết định cuối là nối lịch ở core. Định dạng project giữ nguyên.

## U06 · Quit và staging

File → Đóng ứng dụng, Cmd+Q và yêu cầu đóng native dùng chung vòng đời batch. Người dùng có thể chờ rồi thoát, hủy rồi thoát hoặc ở lại. Hủy được kiểm giữa các mục và trước khi công bố thư mục đầu ra. Một trang đang render hoặc một tệp đang copy được phép chạy tới điểm kiểm tiếp theo. Những thư mục đã xuất xong được giữ lại. Nếu bước dọn staging trả lỗi, đường Quit đang chờ sẽ dừng để hiển thị lỗi.

Khởi động đọc các bản ghi staging trong thư mục dữ liệu của app, kiểm dấu nhận diện khớp tên và bỏ qua bản ghi đang có tiến trình giữ khóa. Mỗi thư mục mồ côi được xóa có ghi đường dẫn vào log. Các thư mục cũ chỉ giống tiền tố tên, gồm staging từ phiên bản trước khi có dấu, được giữ nguyên.

## Cần thử trên app thật

- MacBook ở 900×560. Kiểm các nút vận hành vừa khung và thử Lưu khi chưa có đường dẫn lẫn khi đã lưu lần đầu.
- Kéo block giữa các lane video và audio khi X cố định. Chồng hai block rồi kiểm click, trim và dao cắt chọn block trên cùng.
- Bấm chuột phải sát mép phải và dưới của timeline. Kiểm menu nhấc lên, lật trái và đóng khi cuộn, resize hoặc Escape.
- Mở Convert rồi bấm Space, Escape và Delete ngay khi modal nhận focus. Khi batch chạy, kiểm lựa chọn chạy nền, ở lại, hủy và thao tác Resume sau khi mở lại.
- Đang xuất nhiều tài liệu, thử Cmd+Q, nút đóng cửa sổ và File → Đóng ứng dụng trên macOS. Kiểm cả lựa chọn chờ và hủy, và xác nhận thư mục đã xuất xong còn nguyên khi mở lại.
- Dùng nguồn LTC vật lý và theo dõi gói tại Resolume. Đặt anchor lệch vị trí block, thử offset khác 0, seek rồi chạy qua lại và mất tín hiệu khi đang Hold.
- So cuộn và playhead ở zoom 200 px/frame trong WebView thật. Số đo trên Edge chưa đại diện cho WKWebView và GPU phát Resolume đồng thời.

## Phát hiện thêm

- Luồng Dán clip vẫn truyền `snapRef.current.frame` từ `App.tsx` vào `clips_paste`. Core dùng frame đó làm mốc dán và cộng khoảng cách tương đối từ clipboard. Khi bài đang xem khác bài đang phát, cần test Dán riêng để xác nhận vị trí kỳ vọng. Nguồn đã được kiểm tra, chưa có test tái hiện và chưa sửa.
