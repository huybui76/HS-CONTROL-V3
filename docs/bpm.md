# BPM và Auto Effect
Người dựng show đo nhịp bằng TAP, tín hiệu âm thanh hoặc clip. Chỉ clip đã nhập mới được phân đoạn và dựng cue. Không thay đổi Bám AUX/MIC.

1. Kiểm tra nhịp bằng chuỗi xung, im lặng, thay đổi cường độ và tempo. Phân cụm năng lượng cục bộ. Giả định nhịp 4/4 và tempo chính ổn định.
2. Thử trên Project tạm. SAFE mới cho phân tích và áp dụng một lần Undo. Chặn bài khóa, bản xem trước cũ và đầu ra ngoài danh sách. Dừng FX chỉ tác động các cue tự tạo.
3. Dùng hai mẫu đã duyệt. Dialog nền tối, nhãn trắng, BPM cam, phách xanh mint, nút dừng đỏ. Hai tab chuyển sang bố cục dọc khi hẹp. Kiểm tra bằng trình duyệt và build riêng. Không cài đè.

## Sử dụng bản thử
- Mở Công cụ → BPM & Auto Effect. Ở SAFE, dừng phát, tắt chase, chọn clip trên timeline và bấm Phân tích offline. Đoạn hỗ trợ từ 3 giây đến 60 phút.
- Kiểm tra phách đầu và BPM. Dùng TAP, RESYNC, nhân đôi hoặc chia đôi nếu cần. Độ tin cậy là chỉ số tương quan nhịp ước tính.
- Chọn Auto Effect, chọn đầu ra OSC và nhập số layer đã kiểm tra không chứa camera. Học lấy địa chỉ layer gần nhất từ nhật ký. Kiểm tra thủ công cả đích và nội dung clip trong Arena. Địa chỉ không cho biết một Video Router có lấy hình CAM hay không.
- Bật từng quy tắc, xem danh sách thời điểm rồi Áp dụng và xác nhận. Gỡ FX chỉ gỡ các lần tự tạo của clip đang chọn. Kiểu Hold yêu cầu thiết lập Piano tương ứng trong Arena. Float tạo đường bao về 0. Nên dùng layer FX riêng.
- Auto Effect chỉ cấp quyền phát cue đã tạo của bài được chọn trong LIVE. Dừng FX trước khi chuyển về SAFE. SAFE chặn cả lệnh nhả gửi ra ngoài. Đồng bộ tempo là tùy chọn riêng khi mở bảng.
- AUX và MIC dùng thiết bị được chọn trong trình duyệt hệ thống để đo nhịp thường. Không dùng để phân đoạn hay tạo cue. Chưa kiểm tra thiết bị vật lý.
- Phân đoạn dùng phân cụm năng lượng cục bộ và quy tắc. Nhãn đoạn chỉ là gợi ý. Bài thay đổi tempo, có đảo phách hoặc mở đầu lệch phách cần rà lại.

## Đối chiếu hai mẫu với ảnh Edge
| Thành phần | Mẫu | Kết quả và điều chỉnh |
| --- | --- | --- |
| TAP và RESYNC | Một hàng | Đã sửa xung đột bố cục dọc, kiểm tra lại ở 1440 px |
| Nhịp | BPM cam, bốn phách, độ tin cậy xanh | Đã khớp màu, hiện TAP khi nhập tay |
| Nguồn | AUX, MIC, nhạc, tự động | Dùng lựa chọn TAP tường minh để tránh tự đổi nguồn |
| Bảng FX | Công tắc và mức | Thêm ô địa chỉ và kiểu, chỉ Float có thanh mức |
| Dừng | Nút đỏ cuối bảng | Giữ nút đỏ và thêm nút trên thanh chính khi bật FX |
| Chiều rộng | Hộp thoại ngang | 390 px chuyển thành hai cột, kiểm tra không tràn ngang |

## Tránh trùng cue và dừng hiệu ứng
- Khi dựng cue, mỗi layer chỉ nhận một hiệu ứng trong cùng khoảng frame. Cue đang bật có sẵn được ưu tiên. Nếu hai quy tắc cùng khớp, dòng trên được xét trước. Hai cue có thể tiếp giáp. Các layer độc lập vẫn có thể chạy cùng lúc.
- Dừng FX chặn các cue tự động tiếp theo và nhả Hold/Float. Với clip Trigger chạy lặp, HS Control đọc trạng thái từ Arena Web Server ở cổng 8080 trên IP của OSC out. Chỉ khi đúng clip vừa kích hoạt còn kết nối thì ứng dụng mới yêu cầu ngắt layer. Cần bật Web Server trước buổi diễn. Nếu không xác minh được, kiểm tra và ngắt thủ công trên Arena.
- Thao tác này không dừng nhạc. Hãy bấm Dừng FX trong LIVE và chờ Arena nhả hiệu ứng trước khi chuyển về SAFE. Không thể phân biệt thao tác thủ công kích hoạt lại chính ô clip đã chạy tự động.
