# Document images implementation plan

The approved three-column converter lives under Công cụ. Its default output is one PNG per page or slide with the original aspect ratio and a 1920 px long edge. An explicit pixel canvas fits the content and pads the remaining space in black.

- [x] Add an integration test for rotated pages, mixed sizes, and an exact output canvas. Run it before adding the conversion module.
- [x] Implement local document preparation in Tauri. Render PDF pages offline and normalize Word and PowerPoint through LibreOffice. Inspect and export embedded raster images without resizing. Keep working files temporary.
- [x] Wire the React panel to file selection, native drag and drop, current item preview, destination selection, and export progress. Give each source a numbered image sequence in its own folder.
- [x] Verify the five inputs, actual exported pixel dimensions, order, repeat exports, and the desktop entry point.

## Verification

- PDF fixtures cover mixed orientation, rotation, CropBox, centering and soft alpha.
- Synthetic DOC, DOCX, PPT and PPTX fixtures each exported one exact 1920 × 1080 JPEG.
- The macOS dialog exported a 1920 × 1080 PNG and a byte-identical 311 × 193 embedded PNG. Resolume Alley opened the first file and reported 1920 × 1080.
- DOC and PPT support page export. Original raster extraction is available for PDF, DOCX and PPTX.
- Poppler and LibreOffice were provisioned locally. Font and layout fidelity against complex files rendered in Microsoft Office has not been compared.
