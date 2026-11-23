# HS Control

## Khôi phục project v7

Khi lưu đè lần đầu lên một project v7, HS Control tạo một bản sao nguyên trạng cạnh thư mục gốc, ví dụ `Show.showproj.v7.bak`. Nếu tên đó đã có, app dùng hậu tố `.2`, `.3` và tiếp tục tìm tên trống. Save As sang một package mới giữ nguyên package v7 nguồn.

1. Đóng project trong HS Control.
2. Sao chép toàn bộ thư mục backup sang một tên mới có đuôi `.showproj`, ví dụ `Show-recovered.showproj`.
3. Mở bản sao bằng phiên bản HS Control hỗ trợ v7. Nếu mở bằng bản mới rồi lưu vào cùng thư mục, app sẽ chuyển bản sao đó sang v8.

## Kiểm tra mốc SMPTE

Chạy `tools/list_smpte_anchors "<đường dẫn tới project.showproj>"` để liệt kê mốc, bài, lane và đích OSC. Cần Cargo để chạy công cụ. Lệnh chỉ đọc package.
