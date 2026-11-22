use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use zip::ZipArchive;

use super::{convert_office, problem, Document, Result};

#[derive(Clone, Serialize)]
pub struct MediaItem {
    pub name: String,
    pub bytes: u64,
    pub kind: &'static str,
    #[serde(skip)]
    index: usize,
    #[serde(skip)]
    extension: String,
}

pub(super) struct MediaArchive {
    path: PathBuf,
    pub items: Vec<MediaItem>,
}

impl MediaArchive {
    pub fn write(
        &self,
        target: impl Fn(usize, &str) -> PathBuf,
        mut progress: impl FnMut(usize, usize) -> Result<()>,
    ) -> Result<()> {
        let mut archive = open_archive(&self.path)?;
        for (offset, item) in self.items.iter().enumerate() {
            let mut source = archive.by_index(item.index).map_err(problem)?;
            let mut output = File::create(target(offset + 1, &item.extension)).map_err(problem)?;
            let written = io::copy(&mut source, &mut output).map_err(problem)?;
            if written != item.bytes {
                return Err(format!("Tệp nhúng {} không đọc được đầy đủ.", item.name));
            }
            progress(offset + 1, self.items.len())?;
        }
        Ok(())
    }
}

fn open_archive(path: &Path) -> Result<ZipArchive<File>> {
    ZipArchive::new(File::open(path).map_err(problem)?).map_err(problem)
}

fn classify(extension: &str) -> Option<&'static str> {
    match extension {
        "mp4" | "m4v" | "mov" | "avi" | "wmv" | "asf" | "mpg" | "mpeg" | "mpe" | "mkv" | "webm"
        | "3gp" | "3g2" | "ogv" | "mts" | "m2ts" | "flv" | "ts" => Some("video"),
        "mp3" | "wav" | "wave" | "m4a" | "aac" | "aif" | "aiff" | "aifc" | "wma" | "flac"
        | "ogg" | "oga" | "opus" | "mid" | "midi" | "au" | "snd" | "ac3" | "amr" => Some("audio"),
        _ => None,
    }
}

pub(super) fn collect(document: &Document) -> Result<MediaArchive> {
    let path = match document.extension.as_str() {
        "pptx" => document.source.clone(),
        "ppt" => {
            let path = document.work.path().join("source.pptx");
            convert_office(
                &document.source,
                document.work.path(),
                "pptx:Impress MS PowerPoint 2007 XML",
            )?;
            if !path.is_file() {
                return Err("Không chuyển được PPT cũ để đọc media. Hãy thử lưu lại dưới dạng PPTX trong PowerPoint.".into());
            }
            path
        }
        _ => {
            return Err("Chọn tệp PowerPoint (.ppt hoặc .pptx) để lấy video hoặc âm thanh.".into())
        }
    };

    let mut archive = open_archive(&path)?;
    let mut items = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(problem)?;
        let Some(name) = entry.name().strip_prefix("ppt/media/") else {
            continue;
        };
        if !entry.is_file() || name.contains(['/', '\\']) || entry.size() == 0 {
            continue;
        }
        let Some((_, extension)) = name.rsplit_once('.') else {
            continue;
        };
        let extension = extension.to_ascii_lowercase();
        let Some(kind) = classify(&extension) else {
            continue;
        };
        items.push(MediaItem {
            name: name.to_owned(),
            bytes: entry.size(),
            kind,
            index,
            extension,
        });
    }
    Ok(MediaArchive { path, items })
}
