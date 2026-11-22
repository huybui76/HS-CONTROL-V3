mod embedded;
mod media;
mod sizing;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, GenericImageView, ImageFormat, RgbImage};
use serde::{Deserialize, Serialize};
use sizing::{PageSize, PixelSize, Sizing};
use tauri::{AppHandle, Emitter, State};
use tempfile::TempDir;

type Result<T> = std::result::Result<T, String>;

#[derive(Serialize)]
pub struct DocumentInfo {
    id: u64,
    pages: Vec<PageSize>,
    page_error: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentMode {
    Pages,
    Images,
    Media,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Png,
    Jpg,
}

impl OutputFormat {
    fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
        }
    }

    fn image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpg => ImageFormat::Jpeg,
        }
    }
}

#[derive(Deserialize)]
pub struct ExportSettings {
    mode: DocumentMode,
    sizing: Sizing,
    format: OutputFormat,
}

#[derive(Serialize)]
pub struct DocumentPreview {
    size: PixelSize,
    url: String,
}

#[derive(Clone, Serialize)]
struct ExportProgress {
    id: u64,
    completed: usize,
    total: usize,
}

#[derive(Serialize)]
pub struct ExportResult {
    directory: String,
    count: usize,
}

struct Document {
    work: TempDir,
    source: PathBuf,
    stem: String,
    extension: String,
    pages: Result<Vec<PageSize>>,
    images: OnceLock<Result<Vec<embedded::Asset>>>,
    media: OnceLock<Result<media::MediaArchive>>,
}

impl Document {
    fn media(&self) -> Result<&media::MediaArchive> {
        self.media
            .get_or_init(|| media::collect(self))
            .as_ref()
            .map_err(Clone::clone)
    }

    fn pdf(&self) -> PathBuf {
        self.work.path().join("source.pdf")
    }

    fn images(&self) -> Result<&[embedded::Asset]> {
        self.images
            .get_or_init(|| embedded::collect(self))
            .as_deref()
            .map_err(Clone::clone)
    }
}

#[derive(Default)]
pub struct DocumentStore {
    next_id: AtomicU64,
    documents: Mutex<HashMap<u64, Arc<Document>>>,
}

impl DocumentStore {
    fn get(&self, id: u64) -> Result<Arc<Document>> {
        self.documents
            .lock()
            .map_err(problem)?
            .get(&id)
            .cloned()
            .ok_or_else(|| "Tệp này đã được đóng.".into())
    }
}

fn problem(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn program(name: &str, hints: &[&str]) -> Option<PathBuf> {
    hints
        .iter()
        .map(PathBuf::from)
        .chain(
            std::env::var_os("PATH")
                .into_iter()
                .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
                .filter(|path| path.is_absolute())
                .map(|dir| dir.join(name)),
        )
        .find(|path| path.is_file())
}

fn poppler(name: &str) -> Result<PathBuf> {
    program(
        name,
        &[
            &format!("/opt/homebrew/bin/{name}"),
            &format!("/usr/local/bin/{name}"),
        ],
    )
    .ok_or_else(|| {
        "Cần Poppler để xử lý PDF. Trên macOS có thể cài bằng brew install poppler.".into()
    })
}

fn soffice() -> Result<PathBuf> {
    let user = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join("Applications/LibreOffice.app/Contents/MacOS/soffice"));
    user.filter(|path| path.is_file())
        .or_else(|| {
            program(
                "soffice",
                &[
                    "/Applications/LibreOffice.app/Contents/MacOS/soffice",
                    "/opt/homebrew/bin/soffice",
                    "/usr/local/bin/soffice",
                ],
            )
        })
        .ok_or_else(|| {
            "Cần LibreOffice để mở Word / PowerPoint. Tệp PDF có thể mở trực tiếp.".into()
        })
}

// Redirect to files so a noisy converter cannot deadlock on an unread pipe.
fn run(command: &mut Command, work: &Path, label: &str) -> Result<String> {
    let mut stdout = tempfile::tempfile_in(work).map_err(problem)?;
    let mut stderr = tempfile::tempfile_in(work).map_err(problem)?;
    let mut child = command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(stdout.try_clone().map_err(problem)?)
        .stderr(stderr.try_clone().map_err(problem)?)
        .spawn()
        .map_err(|error| format!("{label}: {error}"))?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(problem)? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} mất quá nhiều thời gian."));
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let read = |file: &mut fs::File, limit| -> Result<String> {
        use std::io::{Read, Seek};
        file.rewind().map_err(problem)?;
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes).map_err(problem)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    if !status.success() {
        let report = read(&mut stderr, 4096)?;
        let detail = report
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with("Fontconfig warning:"));
        return Err(match detail {
            Some(detail) => format!("{label}: {detail}"),
            None => format!("{label}: {status}"),
        });
    }
    read(&mut stdout, 16 * 1024 * 1024)
}

fn convert_office(source: &Path, work: &Path, filter: &str) -> Result<()> {
    let profile = tauri::Url::from_directory_path(work.join("office-profile"))
        .map_err(|_| "Không tạo được đường dẫn hồ sơ tạm cho LibreOffice.".to_string())?;
    let profile = format!("-env:UserInstallation={profile}");
    run(
        Command::new(soffice()?)
            .current_dir(work)
            .args([
                &profile,
                "--headless",
                "--norestore",
                "--convert-to",
                filter,
                "--outdir",
            ])
            .arg(work)
            .arg(source),
        work,
        "LibreOffice",
    )?;
    Ok(())
}

fn read_page_sizes(pdf: &Path, work: &Path) -> Result<Vec<PageSize>> {
    let tool = poppler("pdfinfo")?;
    let summary = run(Command::new(&tool).arg(pdf), work, "Đọc PDF")?;
    let count: usize = summary
        .lines()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|value| value.trim().parse().ok())
        .filter(|count| (1..=10000).contains(count))
        .ok_or_else(|| "PDF không có trang đọc được hoặc có quá 10.000 trang.".to_string())?;
    let report = run(
        Command::new(tool)
            .args(["-box", "-f", "1", "-l", &count.to_string()])
            .arg(pdf),
        work,
        "Đọc kích thước PDF",
    )?;
    parse_page_sizes(&report, count)
}

fn parse_page_sizes(report: &str, count: usize) -> Result<Vec<PageSize>> {
    let mut boxes = vec![None; count];
    let mut rotations = vec![0_i32; count];
    for line in report.lines() {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        let ["Page", number, label, values @ ..] = fields.as_slice() else {
            continue;
        };
        let Some(index) = number
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=count).contains(n))
        else {
            continue;
        };
        match (*label, values) {
            ("CropBox:", [x0, y0, x1, y1]) => {
                let edges: Vec<f64> = [x0, y0, x1, y1]
                    .into_iter()
                    .filter_map(|v| v.parse().ok())
                    .collect();
                if let [x0, y0, x1, y1] = edges.as_slice() {
                    boxes[index - 1] = Some(PageSize {
                        width: x1 - x0,
                        height: y1 - y0,
                    });
                }
            }
            ("rot:", [angle]) => rotations[index - 1] = angle.parse().unwrap_or(0),
            _ => {}
        }
    }
    boxes
        .into_iter()
        .zip(rotations)
        .map(|(size, angle)| {
            let mut size =
                size.ok_or_else(|| "Không đọc được khung hiển thị của trang PDF.".to_string())?;
            if angle.rem_euclid(180) == 90 {
                std::mem::swap(&mut size.width, &mut size.height);
            }
            Ok(size)
        })
        .collect()
}

fn prepare(path: &Path) -> Result<Document> {
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "pdf" | "doc" | "docx" | "ppt" | "pptx") {
        return Err("Chọn tệp PDF, DOC, DOCX, PPT hoặc PPTX.".into());
    }
    if !path.is_absolute() || !path.is_file() {
        return Err("Không tìm thấy tệp nguồn.".into());
    }
    let stem = path
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("Tai-lieu")
        .to_owned();
    let work = tempfile::Builder::new()
        .prefix("hs-document-")
        .tempdir()
        .map_err(problem)?;
    let source = work.path().join(format!("source.{extension}"));
    fs::copy(path, &source).map_err(problem)?;
    let pdf = work.path().join("source.pdf");
    let pages = (|| {
        match extension.as_str() {
            "doc" | "docx" => convert_office(&source, work.path(), "pdf:writer_pdf_Export")?,
            "ppt" | "pptx" => convert_office(&source, work.path(), "pdf:impress_pdf_Export:{\"ExportHiddenSlides\":{\"type\":\"boolean\",\"value\":\"true\"}}")?,
            _ => {}
        }
        if !pdf.is_file() {
            return Err("Không mở được tài liệu. Kiểm tra tệp và mật khẩu bảo vệ.".into());
        }
        read_page_sizes(&pdf, work.path())
    })();
    Ok(Document {
        work,
        source,
        stem,
        extension,
        pages,
        images: OnceLock::new(),
        media: OnceLock::new(),
    })
}

fn load_image(path: &Path) -> Result<DynamicImage> {
    let reader = image::ImageReader::open(path)
        .map_err(problem)?
        .with_guessed_format()
        .map_err(problem)?;
    let (width, height) = reader.into_dimensions().map_err(problem)?;
    PixelSize { width, height }.validate()?;
    image::ImageReader::open(path)
        .map_err(problem)?
        .with_guessed_format()
        .map_err(problem)?
        .decode()
        .map_err(problem)
}

fn page_image(
    document: &Document,
    index: usize,
    size: PixelSize,
    canvas: PixelSize,
) -> Result<DynamicImage> {
    let render = tempfile::Builder::new()
        .prefix("render-")
        .tempdir_in(document.work.path())
        .map_err(problem)?;
    let prefix = render.path().join("page");
    let number = (index + 1).to_string();
    let width = size.width.to_string();
    let height = size.height.to_string();
    run(
        Command::new(poppler("pdftoppm")?)
            .args([
                "-f",
                &number,
                "-l",
                &number,
                "-singlefile",
                "-cropbox",
                "-png",
                "-scale-dimension-before-rotation",
                "-scale-to-x",
                &width,
                "-scale-to-y",
                &height,
            ])
            .arg(document.pdf())
            .arg(&prefix),
        render.path(),
        "Render trang PDF",
    )?;
    let mut image = load_image(&prefix.with_extension("png"))?;
    if image.dimensions() != (size.width, size.height) {
        image = image.resize_exact(
            size.width,
            size.height,
            image::imageops::FilterType::Lanczos3,
        );
    }
    if size == canvas {
        return Ok(image);
    }
    let mut padded = RgbImage::new(canvas.width, canvas.height);
    image::imageops::replace(
        &mut padded,
        &image.to_rgb8(),
        i64::from((canvas.width - size.width) / 2),
        i64::from((canvas.height - size.height) / 2),
    );
    Ok(DynamicImage::ImageRgb8(padded))
}

fn preview(document: &Document, index: usize, settings: ExportSettings) -> Result<DocumentPreview> {
    let (size, image) = match settings.mode {
        DocumentMode::Pages => {
            let pages = document.pages.as_ref().map_err(Clone::clone)?;
            let page = *pages
                .get(index)
                .ok_or_else(|| "Không tìm thấy trang.".to_string())?;
            let size = settings.sizing.output(page)?;
            let content = settings.sizing.content(page)?;
            let scale = (720.0 / f64::from(size.width.max(size.height))).min(1.0);
            let shrink = |pixels: PixelSize| PixelSize {
                width: (f64::from(pixels.width) * scale).round().max(1.0) as u32,
                height: (f64::from(pixels.height) * scale).round().max(1.0) as u32,
            };
            (
                size,
                page_image(document, index, shrink(content), shrink(size))?,
            )
        }
        DocumentMode::Images => {
            let asset = document
                .images()?
                .get(index)
                .ok_or_else(|| "Không tìm thấy ảnh.".to_string())?;
            (asset.size, load_image(&asset.path)?.thumbnail(720, 720))
        }
        DocumentMode::Media => return Err("Chế độ media hiển thị thông tin tệp.".into()),
    };
    let mut encoded = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut encoded, ImageFormat::Png)
        .map_err(problem)?;
    Ok(DocumentPreview {
        size,
        url: format!(
            "data:image/png;base64,{}",
            STANDARD.encode(encoded.into_inner())
        ),
    })
}

fn export(
    document: &Document,
    settings: ExportSettings,
    directory: &Path,
    mut progress: impl FnMut(usize, usize),
) -> Result<ExportResult> {
    if !directory.is_absolute() || !directory.is_dir() {
        return Err("Chọn thư mục lưu hợp lệ.".into());
    }
    let pages = match settings.mode {
        DocumentMode::Pages => document.pages.as_ref().map_err(Clone::clone)?.as_slice(),
        _ => &[],
    };
    let images = match settings.mode {
        DocumentMode::Images => document.images()?,
        _ => &[],
    };
    let media = match settings.mode {
        DocumentMode::Media => Some(document.media()?),
        _ => None,
    };
    let count = pages.len() + images.len() + media.map_or(0, |archive| archive.items.len());
    if count == 0 {
        return Err(if media.is_some() {
            "Tệp không có video hoặc âm thanh nhúng có thể xuất.".into()
        } else {
            "Tệp không có ảnh nhúng có thể xuất.".into()
        });
    }
    // Validate every page before starting a batch of mixed page sizes.
    for &page in pages {
        settings.sizing.output(page)?;
        settings.sizing.content(page)?;
    }
    let staging = tempfile::Builder::new()
        .prefix(".hs-export-")
        .tempdir_in(directory)
        .map_err(problem)?;
    let stem: String = document.stem.trim_matches('.').chars().take(58).collect();
    let stem = if stem.trim().is_empty() {
        "Tai-lieu"
    } else {
        &stem
    };
    let digits = count.to_string().len().max(3);
    let target = |index: usize, ext: &str| {
        staging
            .path()
            .join(format!("{stem}_{index:0digits$}.{ext}"))
    };
    progress(0, count);
    for (index, &page) in pages.iter().enumerate() {
        page_image(
            document,
            index,
            settings.sizing.content(page)?,
            settings.sizing.output(page)?,
        )?
        .save_with_format(
            target(index + 1, settings.format.ext()),
            settings.format.image_format(),
        )
        .map_err(problem)?;
        progress(index + 1, count);
    }
    for (index, asset) in images.iter().enumerate() {
        fs::copy(&asset.path, target(index + 1, asset.extension)).map_err(problem)?;
        progress(index + 1, count);
    }
    if let Some(media) = media {
        media.write(target, &mut progress)?;
    }
    let mut suffix = 1;
    let directory = loop {
        let name = if suffix == 1 {
            stem.to_owned()
        } else {
            format!("{stem} ({suffix})")
        };
        let candidate = directory.join(name);
        match fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => suffix += 1,
            Err(error) => return Err(problem(error)),
        }
    };
    if let Err(error) = fs::rename(staging.path(), &directory) {
        let _ = fs::remove_dir(&directory);
        return Err(problem(error));
    }
    Ok(ExportResult {
        directory: directory.to_string_lossy().into_owned(),
        count,
    })
}

#[tauri::command]
pub async fn document_open(store: State<'_, DocumentStore>, path: String) -> Result<DocumentInfo> {
    let document = tauri::async_runtime::spawn_blocking(move || prepare(Path::new(&path)))
        .await
        .map_err(problem)??;
    let id = store.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    let info = DocumentInfo {
        id,
        pages: document.pages.as_ref().cloned().unwrap_or_default(),
        page_error: document.pages.as_ref().err().cloned(),
    };
    store
        .documents
        .lock()
        .map_err(problem)?
        .insert(id, Arc::new(document));
    Ok(info)
}

#[tauri::command]
pub async fn document_images_info(
    store: State<'_, DocumentStore>,
    id: u64,
) -> Result<Vec<PixelSize>> {
    let document = store.get(id)?;
    tauri::async_runtime::spawn_blocking(move || {
        Ok(document.images()?.iter().map(|asset| asset.size).collect())
    })
    .await
    .map_err(problem)?
}

#[tauri::command]
pub async fn document_media_info(
    store: State<'_, DocumentStore>,
    id: u64,
) -> Result<Vec<media::MediaItem>> {
    let document = store.get(id)?;
    tauri::async_runtime::spawn_blocking(move || Ok(document.media()?.items.clone()))
        .await
        .map_err(problem)?
}

#[tauri::command]
pub async fn document_preview(
    store: State<'_, DocumentStore>,
    id: u64,
    index: usize,
    settings: ExportSettings,
) -> Result<DocumentPreview> {
    let document = store.get(id)?;
    tauri::async_runtime::spawn_blocking(move || preview(&document, index, settings))
        .await
        .map_err(problem)?
}

#[tauri::command]
pub async fn document_export(
    app: AppHandle,
    store: State<'_, DocumentStore>,
    id: u64,
    settings: ExportSettings,
    directory: String,
) -> Result<ExportResult> {
    let document = store.get(id)?;
    tauri::async_runtime::spawn_blocking(move || {
        export(
            &document,
            settings,
            Path::new(&directory),
            |completed, total| {
                let _ = app.emit(
                    "document-image-progress",
                    ExportProgress {
                        id,
                        completed,
                        total,
                    },
                );
            },
        )
    })
    .await
    .map_err(problem)?
}

#[tauri::command]
pub fn document_close(store: State<'_, DocumentStore>, ids: Vec<u64>) -> Result<()> {
    let mut documents = store.documents.lock().map_err(problem)?;
    for id in ids {
        documents.remove(&id);
    }
    Ok(())
}

#[tauri::command]
pub fn document_reveal(directory: String) -> Result<()> {
    let path = Path::new(&directory);
    if !path.is_absolute() || !path.is_dir() {
        return Err("Không tìm thấy thư mục ảnh.".into());
    }
    super::convert::reveal_dir(&directory);
    Ok(())
}

#[cfg(test)]
mod tests;
