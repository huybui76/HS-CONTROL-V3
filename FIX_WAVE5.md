# Đợt 5 · Frontend và UI

Nhánh `fix/wave5-ui` tạo từ `fix/wave4-midi-rec` tại `f3e5c12`. Commit này chưa có trong `main` khi tạo nhánh. Công việc dừng tại điểm quyết định SMPTE của F07.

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
| F07 | Parser đã sửa. Anchor chờ quyết định. | `627ca19` | Browser mock nhập hai vector 29.97 DF qua Inspector và kiểm IPC cùng nhãn hiển thị lại. Nhãn bị bỏ qua theo SMPTE báo lỗi và giữ giá trị đã lưu. Test Node thêm biên phút thứ 10, 59.94 DF và các rate non-drop. |
| U06 | Hoãn | — | Chưa mô phỏng Quit giữa batch hoặc kiểm dọn staging. |
| U04 | Hoãn | — | Chưa chạy fixture cue 10 phút ở 200 px/frame, 30 fps. |

## Kiểm chứng

Mỗi mục đã sửa có test thất bại trên mã cũ trước khi áp dụng bản sửa. Sau từng mục đã chạy `bash tools/check.sh`, `cargo test` cho `crates/showcore` và `app/src-tauri`, `npx tsc --noEmit` trong `app`, và bộ test frontend Node.

Lần chạy cuối có 724 test showcore, 48 test Tauri, 192 test frontend Node và 10 test browser mock đạt. Ba test Tauri có đánh dấu `ignored`. Dùng Edge có sẵn và Node test runner để chạy browser mock, với Vite phục vụ app ở cổng 5193.

### Số đo U04

| Fixture | Thời gian `draw` | Số frame rớt |
| --- | --- | --- |
| Trước sửa, 10 phút, 200 px/frame, 30 fps | Chưa đo | Chưa đo |
| Sau sửa, cùng fixture | Chưa đo | Chưa đo |

U04 sẽ bắt đầu bằng đo baseline khi qua điểm dừng F07.

## F07 · Hợp đồng và quyết định SMPTE

Inspector lưu `smpte_frame` là số frame hoặc `null` trên định nghĩa cue dùng chung. Mã desktop ghi vào project, trả lại trong DTO và giữ giá trị qua lần mở lại. Comment của model mô tả mốc phát độc lập với timeline, một lần mỗi epoch. Scheduler hiện lập chỉ mục các instance thuộc bài đang phát bằng `instance.start_frame`, đánh dấu đã phát theo ID instance và dùng frame đó để xử lý Trigger, Hold và Float. Vì thế trường SMPTE hiện có tác dụng lưu và hiển thị metadata. Phần parser đã sửa theo quy tắc drop-frame của core. Scheduler giữ hành vi hiện tại trong lúc chờ chọn.

| Hướng | Phạm vi và chi phí |
| --- | --- |
| **A · Nối scheduler với anchor SMPTE** | Chi phí cao, khoảng 2–4 ngày kỹ thuật và thời gian chạy thử phần cứng. Cần chốt vị trí tuyệt đối tính theo clock nào và offset nào, phạm vi bài, có phát cả theo block và anchor không, cách chọn payload khi nhiều instance của cùng cue có giá trị khác nhau, và hành vi Hold/Float khi cue chỉ có anchor. Sau đó thêm lịch anchor theo epoch và kiểm seek tiến/lùi, đổi bài, LTC chase, SAFE/LIVE, phát trùng và nhả Hold bằng UDP loopback. |
| **B · Ẩn trường hoặc chuyển thành thông tin chỉ đọc trong Inspector** | Chi phí thấp, khoảng nửa đến một ngày kỹ thuật. Giữ trường trong model để project cũ vẫn đọc và lưu lại được. Kiểm UI và round-trip của project có giá trị SMPTE. Hành vi phát hiện tại giữ theo block timeline. |

## Cần thử trên app thật

- MacBook ở 900×560. Kiểm các nút vận hành vừa khung và thử Lưu khi chưa có đường dẫn lẫn khi đã lưu lần đầu.
- Kéo block giữa các lane video và audio khi X cố định. Chồng hai block rồi kiểm click, trim và dao cắt chọn block trên cùng.
- Bấm chuột phải sát mép phải và dưới của timeline. Kiểm menu nhấc lên, lật trái và đóng khi cuộn, resize hoặc Escape.
- Mở Convert rồi bấm Space, Escape và Delete ngay khi modal nhận focus. Khi batch chạy, kiểm lựa chọn chạy nền, ở lại, hủy và thao tác Resume sau khi mở lại. Kiểm Cmd+Q trong macOS WebView riêng vì browser mock chưa kiểm được vòng đời Quit native, và U06 còn hoãn.

## Phát hiện thêm

- Luồng Dán clip vẫn truyền `snapRef.current.frame` từ `App.tsx` vào `clips_paste`. Core dùng frame đó làm mốc dán và cộng khoảng cách tương đối từ clipboard. Khi bài đang xem khác bài đang phát, cần test Dán riêng để xác nhận vị trí kỳ vọng. Nguồn đã được kiểm tra, chưa có test tái hiện và chưa sửa.
