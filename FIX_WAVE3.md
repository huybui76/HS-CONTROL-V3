# Đợt 3 · Bảo vệ dữ liệu

Nhánh `fix/wave3-data-safety` được tạo từ `fix/wave2-audio` tại `a485e61`, gồm cả B07(b). Các đợt trước chưa có trong `main` tại thời điểm tạo nhánh. Tám lỗi được xử lý theo thứ tự trong yêu cầu, mỗi lỗi một commit.

| Lỗi | Trạng thái | Commit | Kiểm thử hồi quy |
|---|---|---|---|
| F01 | Đã sửa | `1fa0bab` | `F01 confirms an edit made before the next status poll` tái hiện poll còn báo sạch khi backend đã dirty. `f01_an_edit_after_confirmation_preserves_the_current_project` tái hiện chỉnh sửa sau xác nhận. Các test frontend còn kiểm trạng thái chưa biết và giữ đúng revision lúc xác nhận. New và Open đối chiếu token trong cùng khóa với thao tác đổi project. |
| B17 | Đã sửa | `ca1ed8a` | `b17_manifest_cannot_reference_media_outside_the_package` kiểm đường dẫn tuyệt đối, thành phần `..` và symlink bằng package fixture. `b17_import_provenance_does_not_grant_external_access` kiểm đường dẫn nguồn cũ. Cả hai test thất bại với hành vi ban đầu. Relink nhập tệp được chọn tường minh thành bản sao nội bộ. `original_path` chỉ lưu xuất xứ. |
| B08 | Đã sửa | `2a58f06` | `b08_save_as_survives_removing_the_original_and_source_package` so byte của WAV và đọc peaks sau khi bỏ file nguồn lẫn package cũ trong fixture. `b08_bad_media_does_not_publish_or_modify_the_existing_package` và `b08_copy_failure_after_writing_to_staging_cleans_it_up` kiểm media thiếu và lỗi giữa lúc ghi staging. |
| B16 | Đã sửa | `0984699` | `b16_recovery_checks_content_instead_of_file_clock` ép mtime theo thứ tự ngược với nội dung. `b16_unnamed_project_can_find_its_worker_mirror` ghi scratch bằng worker rồi tìm và nạp từ state chưa có package. Test khác kiểm bản gốc đã bị thay và tác vụ autosave cũ đến sau khi scratch đã được dọn. |
| B15 | Đã sửa | `da96ea5` | `b15_waveform_is_loaded_after_reopening_with_a_fresh_state` tái hiện mở package trong state sạch. `b15_rebuilds_missing_corrupt_and_older_peaks` kiểm nạp cache hợp lệ và dựng lại khi thiếu, hỏng hoặc cũ hơn media. Frontend tách mảng rỗng đã trả về khỏi yêu cầu chưa sẵn sàng. |
| B10 | Đã sửa | `a52de7a` | `b10_convert_preserves_preexisting_probe_and_part_files` chạy Convert với FFmpeg giả và hai tệp sentinel. Test khác xác nhận hai tệp tạm khác nhau, cùng thư mục đích và độc lập khi dọn. |
| B09 | Đã sửa | `2fa3a94` | `b09_parallel_jobs_reserve_distinct_outputs_under_all_conflict_policies` cho hai worker bắt đầu cùng lúc với cùng basename. `b09_overwrite_cannot_replace_another_batch_input` so SHA-256 của WAV nguồn. Các test còn kiểm tên khác hoa thường, symlink, thư mục con mới tạo và tệp đích xuất hiện trong lúc encode. |
| B19 | Đã sửa | `eb7cb20` | `b19_run_registration_is_atomic` kiểm hai bên cùng gắn run. `b19_cancel_reaps_a_child_spawned_before_registration` đặt barrier giữa spawn và đăng ký rồi kiểm child đã dừng và được thu hồi. `b19_failed_publish_releases_its_child_and_part` dùng một thư mục fixture cản rename và kiểm không còn child, mục theo dõi hoặc staging. |

## Hành vi cần biết

- Khi chưa đọc được trạng thái backend, New/Open hiện xác nhận. Lệnh chờ người dùng thử lại khi chưa có revision hợp lệ.
- Save As yêu cầu đích mới, kiểm dung lượng và chép toàn bộ media trong thư viện của package. Package đang mở chỉ chuyển sau khi staging đã được kiểm tra và publish. Nếu project thay đổi trong lúc copy, bản chụp vẫn nằm ở đích đã lưu, còn app giữ project hiện tại và báo trạng thái.
- Autosave mới lưu hash của manifest làm gốc. App vẫn đọc mirror định dạng cũ, dùng nội dung và revision có trong mirror. Khi Recover, app thay state và yêu cầu frontend làm mới timeline.
- Convert gộp tên đích khác hoa thường khi đặt chỗ. Điều này có thể tạo hậu tố trên volume phân biệt hoa thường. Nếu một tiến trình bên ngoài tạo đích vào phút cuối, chế độ no-clobber giữ tệp đó và báo lỗi xuất bản.

## Xác minh

Đã chạy `bash tools/check.sh`, `cargo test --manifest-path crates/showcore/Cargo.toml`, `cargo test --manifest-path app/src-tauri/Cargo.toml` và `npx tsc --noEmit` trong `app` sau từng lỗi. Lượt cuối có 705 unit test core và 45 unit test Tauri đạt, cùng các test tích hợp mặc định. Ba test converter tài liệu phụ thuộc fixture hoặc công cụ ngoài vẫn ở chế độ ignored. Toàn bộ test thêm mới dùng file fixture trong thư mục tạm. Các feature flags LTC giữ nguyên.

## Cần thử thật

1. Dùng **project bản sao** để Save As sang ổ ngoài. Chuyển package mới sang thư mục khác rồi mở lại, nghe media và kiểm waveform. Lặp với một package đích trùng tên và kiểm cả hai bản vẫn mở được.
2. Dùng project thử để chỉnh cue rồi force quit. Khởi động lại và bấm Recover, xác nhận timeline hiện thay đổi. Lặp với project chưa đặt tên có nhập WAV. Lưu xong, xác nhận chỉ báo Recover tắt.
3. Dùng **bản sao** một thư mục nhạc có hai file cùng basename. Thử Auto Rename, Skip và Ghi đè. Nhấn Cancel giữa encode, kiểm trạng thái, checksum đầu vào và tệp staging. Chạy lại với một thư mục con đi qua alias nếu cấu hình thực tế có dùng alias.

## Phát hiện thêm

- Import và Relink chụp đường dẫn package trước lúc I/O. Khi quay lại cập nhật state, hai lệnh chưa đối chiếu document đã đổi trong lúc xử lý. Cần kiểm tình huống New/Open từ cửa sổ khác khi đang nhập file lớn.
