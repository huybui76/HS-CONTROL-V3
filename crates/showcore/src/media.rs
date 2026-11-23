//! Media library: importing audio into a project package, building waveform
//! pyramids once, and resolving media portably.
//!
//! Layout decisions (from Phase 2 measurement):
//!   * media bytes are copied into `<package>/media/<sha256>.<ext>` and the
//!     document stores a relative path; the import source is provenance only;
//!   * the waveform pyramid is cached in `<package>/cache/peaks/<sha256>.json`
//!     and is always regenerable, so it is never part of the canonical document;
//!   * identical content is imported once (content addressing).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::audio::peak::PeakPyramid;
use crate::model::project::MediaRef;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    #[error("cannot read {path}: {err}")]
    Io { path: String, err: String },
    #[error("unsupported or corrupt audio: {0}")]
    Decode(String),
    #[error("no such media: {0}")]
    NotFound(String),
}

/// Result of importing one file.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub media: MediaRef,
    /// True when this content was already in the package.
    pub deduplicated: bool,
    pub pyramid_built: bool,
}

fn sha256_hex(bytes: &[u8]) -> String {
    // Small, dependency-free SHA-256 so the core keeps a tiny dependency set.
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = bytes.to_vec();
    let bitlen = (bytes.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&bitlen.to_be_bytes());

    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a); h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c); h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e); h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g); h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

/// Directory helpers for a project package.
pub fn media_dir(package: &Path) -> PathBuf { package.join("media") }
pub fn peaks_dir(package: &Path) -> PathBuf { package.join("cache").join("peaks") }
pub fn peaks_path(package: &Path, sha: &str) -> PathBuf { peaks_dir(package).join(format!("{sha}.json")) }

/// Import one file into the package. Builds the waveform cache if missing.
///
/// `decode` is injectable so tests (and platforms without a decoder) can supply
/// a synthetic analysis without touching the file system format.
pub fn import_file<F>(
    package: &Path,
    source: &Path,
    analyze: F,
) -> Result<Imported, MediaError>
where
    F: Fn(&Path) -> Result<(PeakPyramid, u32, u16, f64), String>,
{
    let mut f = std::fs::File::open(source).map_err(|e| MediaError::Io {
        path: source.display().to_string(),
        err: e.to_string(),
    })?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(|e| MediaError::Io {
        path: source.display().to_string(),
        err: e.to_string(),
    })?;

    let sha = sha256_hex(&bytes);
    let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("bin").to_lowercase();
    let file_name = format!("{sha}.{ext}");
    let dest = media_dir(package).join(&file_name);
    std::fs::create_dir_all(media_dir(package)).map_err(|e| MediaError::Io {
        path: media_dir(package).display().to_string(),
        err: e.to_string(),
    })?;

    let relative_path = format!("media/{file_name}");
    let io_error = |error: std::io::Error| MediaError::Io {
        path: dest.display().to_string(),
        err: error.to_string(),
    };
    let mut deduplicated = checked_package_media(package, &relative_path).map_err(io_error)?.is_some();
    if !deduplicated {
        let mut temp = tempfile::NamedTempFile::new_in(media_dir(package)).map_err(io_error)?;
        temp.write_all(&bytes).and_then(|()| temp.as_file().sync_all()).map_err(io_error)?;
        match temp.persist_noclobber(&dest) {
            Ok(_) => {}
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                deduplicated = true;
            }
            Err(error) => return Err(io_error(error.error)),
        }
    }
    let dest = checked_package_media(package, &relative_path).map_err(io_error)?
        .ok_or_else(|| MediaError::NotFound(relative_path.clone()))?;

    let cached = cached_pyramid(package, &sha, &dest, 0);
    let pyramid_built = cached.is_none();
    let (duration, sample_rate) = match cached {
        Some(pyramid) => (pyramid.duration_secs(), pyramid.sample_rate),
        None => {
            let (pyramid, rate, _, duration) = analyze(&dest).map_err(MediaError::Decode)?;
            store_pyramid(package, &sha, &pyramid);
            (duration, rate)
        }
    };

    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&file_name)
        .to_string();

    Ok(Imported {
        media: MediaRef {
            id: sha.clone(),
            name,
            relative_path,
            original_path: Some(source.display().to_string()),
            sha256: Some(sha),
            duration_secs: duration,
            sample_rate,
        },
        deduplicated,
        pyramid_built,
    })
}

/// Publish a validated import from staging on the destination volume. Only
/// metadata operations are needed once the caller has revalidated its document.
pub fn publish_prepared(staging: &Path, package: &Path, media: &MediaRef) -> Result<(), MediaError> {
    use std::io::ErrorKind;
    let path = package.join(&media.relative_path);
    let error = |err: std::io::Error| MediaError::Io {
        path: path.display().to_string(), err: err.to_string(),
    };
    let source = resolve(staging, media).ok_or_else(|| MediaError::NotFound(media.relative_path.clone()))?;
    std::fs::create_dir_all(media_dir(package)).map_err(error)?;
    if checked_package_media(package, &media.relative_path).map_err(error)?.is_none() {
        match crate::persist::publish_package(&source, &path) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                checked_package_media(package, &media.relative_path).map_err(error)?
                    .ok_or_else(|| MediaError::NotFound(media.relative_path.clone()))?;
            }
            Err(err) => return Err(error(err)),
        }
    }
    if let (Some(sha), Some(cache)) = (media.sha256.as_deref(), cache_directory(package, true)) {
        let temporary = peaks_path(staging, sha);
        let _ = crate::persist::publish_package(&temporary, &cache.join(format!("{sha}.json")));
    }
    Ok(())
}

fn cache_directory(package: &Path, create: bool) -> Option<PathBuf> {
    let mut directory = package.canonicalize().ok()?;
    for component in ["cache", "peaks"] {
        directory.push(component);
        if create {
            match std::fs::create_dir(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
        }
        let meta = directory.symlink_metadata().ok()?;
        if !meta.is_dir() || meta.is_symlink() { return None; }
    }
    Some(directory)
}

fn peak_file(package: &Path, sha: &str) -> Option<PathBuf> {
    if sha.len() != 64 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) { return None; }
    let directory = cache_directory(package, false)?;
    let path = directory.join(format!("{sha}.json")).canonicalize().ok()?;
    (path.starts_with(directory) && path.is_file()).then_some(path)
}

fn read_pyramid(path: &Path) -> Option<PeakPyramid> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn load_pyramid(package: &Path, sha: &str) -> Option<PeakPyramid> {
    read_pyramid(&peak_file(package, sha)?)
}

fn cached_pyramid(package: &Path, sha: &str, source: &Path, rate: u32) -> Option<PeakPyramid> {
    let cache = peak_file(package, sha)?;
    if cache.metadata().ok()?.modified().ok()? < source.metadata().ok()?.modified().ok()? {
        return None;
    }
    let pyramid = read_pyramid(&cache)?;
    (rate == 0 || pyramid.sample_rate == rate).then_some(pyramid)
}

fn store_pyramid(package: &Path, sha: &str, pyramid: &PeakPyramid) {
    if let (Some(dir), Ok(json)) = (cache_directory(package, true), serde_json::to_vec(pyramid)) {
        let _ = crate::persist::write_atomic(&dir.join(format!("{sha}.json")), &json);
    }
}

pub fn load_or_build_pyramid<F>(
    package: &Path, media: &MediaRef, analyze: F,
) -> Result<Option<PeakPyramid>, MediaError>
where F: Fn(&Path) -> Result<(PeakPyramid, u32, u16, f64), String>,
{
    let Some(source) = resolve(package, media) else { return Ok(None) };
    let sha = media.sha256.as_deref()
        .filter(|sha| sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(str::to_owned)
        .unwrap_or_else(|| sha256_hex(media.relative_path.as_bytes()));
    if let Some(pyramid) = cached_pyramid(package, &sha, &source, media.sample_rate) {
        return Ok(Some(pyramid));
    }
    let (pyramid, _, _, _) = analyze(&source).map_err(MediaError::Decode)?;
    store_pyramid(package, &sha, &pyramid);
    Ok(Some(pyramid))
}

/// Serialized package paths use slash separators on every platform.
pub(crate) fn valid_package_media_path(path: &str) -> bool {
    let Some(relative) = path.strip_prefix("media/") else { return false };
    relative.split('/').all(|part| {
        !matches!(part, "" | "." | "..") && !part.contains(['\\', ':', '\0'])
    })
}

/// Missing media can be relinked. A path that resolves outside the media tree
/// cannot be used, even if it was supplied in a manifest rather than by import.
pub(crate) fn checked_package_media(package: &Path, path: &str) -> std::io::Result<Option<PathBuf>> {
    use std::io::{Error, ErrorKind};
    let invalid = || Error::new(ErrorKind::InvalidData, format!("unsafe media path: {path:?}"));
    if !valid_package_media_path(path) { return Err(invalid()); }
    let root = media_dir(package);
    match std::fs::symlink_metadata(&root) {
        Ok(meta) if !meta.is_dir() || meta.is_symlink() => return Err(invalid()),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let root = root.canonicalize()?;
    match package.join(path).canonicalize() {
        Ok(file) if file.starts_with(&root) && file.is_file() => Ok(Some(file)),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Relink copies an explicitly picked file into the package. A saved
/// original_path is provenance and never grants access to an external source.
pub fn resolve(package: &Path, media: &MediaRef) -> Option<PathBuf> {
    checked_package_media(package, &media.relative_path).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("showcore-media-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn fake_analyze(_p: &Path) -> Result<(PeakPyramid, u32, u16, f64), String> {
        let mut samples = vec![0.0f32; 4800];
        for (i, s) in samples.iter_mut().enumerate() {
            *s = ((i as f32) / 4800.0 * std::f32::consts::TAU).sin() * 0.8;
        }
        let p = PeakPyramid::build(&samples, 48_000, 512);
        Ok((p, 48_000, 2, 0.1))
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn import_copies_media_and_builds_cache() {
        let pkg = tmp("imp");
        let src = tmp("src");
        let f = src.join("clip.wav");
        std::fs::write(&f, b"RIFFfakewavedata").unwrap();

        let r = import_file(&pkg, &f, fake_analyze).unwrap();
        assert!(!r.deduplicated);
        assert!(r.pyramid_built);
        assert!(r.media.relative_path.starts_with("media/"));
        assert!(pkg.join(&r.media.relative_path).exists(), "media must be copied into the package");
        assert!(peaks_path(&pkg, &r.media.id).exists(), "pyramid cache must exist");
        assert_eq!(r.media.sha256.as_deref(), Some(r.media.id.as_str()));
        std::fs::remove_dir_all(&pkg).ok();
        std::fs::remove_dir_all(&src).ok();
    }

    #[test]
    fn importing_same_content_deduplicates() {
        let pkg = tmp("dedup");
        let src = tmp("dsrc");
        let f = src.join("a.wav");
        std::fs::write(&f, b"same-bytes").unwrap();
        let first = import_file(&pkg, &f, fake_analyze).unwrap();
        let second = import_file(&pkg, &f, fake_analyze).unwrap();
        assert!(!first.deduplicated);
        assert!(second.deduplicated, "identical content must not be copied twice");
        assert_eq!(first.media.id, second.media.id);
        std::fs::remove_dir_all(&pkg).ok();
        std::fs::remove_dir_all(&src).ok();
    }

    #[test]
    fn pyramid_roundtrips_through_cache() {
        let pkg = tmp("peak");
        let src = tmp("psrc");
        let f = src.join("b.wav");
        std::fs::write(&f, b"xyz").unwrap();
        let r = import_file(&pkg, &f, fake_analyze).unwrap();
        let p = load_pyramid(&pkg, &r.media.id).expect("cached pyramid");
        assert_eq!(p.sample_rate, 48_000);
        assert!(p.duration_secs() > 0.0);
        std::fs::remove_dir_all(&pkg).ok();
        std::fs::remove_dir_all(&src).ok();
    }

    #[test]
    fn b15_rebuilds_missing_corrupt_and_older_peaks() {
        let package = tmp("regen-wave");
        let src = tmp("regen-source");
        let file = src.join("track.wav");
        std::fs::write(&file, b"synthetic").unwrap();
        let item = import_file(&package, &file, fake_analyze).unwrap().media;
        let path = peaks_path(&package, &item.id);
        let rebuilds = std::cell::Cell::new(0);
        let check = || {
            let p = load_or_build_pyramid(&package, &item, |path| {
                rebuilds.set(rebuilds.get() + 1);
                fake_analyze(path)
            }).unwrap().unwrap();
            assert!(p.total_frames() > 0);
        };
        check();
        std::fs::remove_file(&path).unwrap();
        check();
        std::fs::write(&path, b"invalid json").unwrap();
        check();
        std::fs::File::open(&path).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        check();
        assert_eq!(rebuilds.get(), 3);
        std::fs::remove_dir_all(&package).unwrap();
        std::fs::remove_dir_all(&src).unwrap();
    }

    #[test]
    fn resolve_prefers_package_copy() {
        let pkg = tmp("res");
        let src = tmp("rsrc");
        let f = src.join("c.wav");
        std::fs::write(&f, b"abc").unwrap();
        let r = import_file(&pkg, &f, fake_analyze).unwrap();
        let got = resolve(&pkg, &r.media).expect("resolve");
        assert!(got.starts_with(pkg.canonicalize().unwrap()), "must resolve to the package copy");
        std::fs::remove_dir_all(&pkg).ok();
        std::fs::remove_dir_all(&src).ok();
    }

    #[test]
    fn missing_source_reports_io_error() {
        let pkg = tmp("miss");
        let e = import_file(&pkg, Path::new("/no/such/file.wav"), fake_analyze);
        assert!(matches!(e, Err(MediaError::Io { .. })));
        std::fs::remove_dir_all(&pkg).ok();
    }
}

/// Whether the media file for this reference can still be found.
///
/// A missing file must be *reported*, never silently dropped: the project keeps
/// the library entry and every audio appearance that uses it, so the operator can
/// point at a replacement.
pub fn is_missing(package: &Path, media: &MediaRef) -> bool {
    resolve(package, media).is_none()
}

#[cfg(test)]
mod missing_tests {
    use super::*;

    fn pkg(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hs-missing-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("media")).unwrap();
        d
    }

    fn reference(rel: &str) -> MediaRef {
        MediaRef {
            id: "m1".into(), name: "Em.mp3".into(), relative_path: rel.into(),
            original_path: None, sha256: None, duration_secs: 180.0, sample_rate: 44100,
        }
    }

    #[test]
    fn a_present_file_is_not_missing() {
        let d = pkg("present");
        std::fs::write(d.join("media/em.mp3"), b"x").unwrap();
        assert!(!is_missing(&d, &reference("media/em.mp3")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_absent_file_is_missing_even_though_the_reference_survives() {
        let d = pkg("absent");
        assert!(is_missing(&d, &reference("media/em.mp3")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn b17_import_provenance_does_not_grant_external_access() {
        let d = pkg("fallback");
        let elsewhere = d.join("elsewhere.mp3");
        std::fs::write(&elsewhere, b"x").unwrap();
        let mut m = reference("media/em.mp3");
        m.original_path = Some(elsewhere.display().to_string());
        assert!(is_missing(&d, &m));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod relink_tests {
    //! Relinking must change only the file behind a media id.
    //!
    //! Everything that refers to the id — every audio appearance, with its
    //! position and trim — has to survive untouched. This is the model-level
    //! half of that promise; the command layer only rewrites the library entry.
    use super::*;
    use crate::model::project::Project;
    use crate::model::timeline::Clip;

    fn pkg(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hs-relink-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("media")).unwrap();
        d
    }

    /// Each test needs its own directory: the suite runs tests in parallel and a
    /// shared path made two of them delete each other's files.
    fn ctx(tag: &str) -> (Project, PathBuf) {
        let d = pkg(tag);
        let mut p = Project::new("t");
        p.media.push(MediaRef {
            id: "m1".into(), name: "Em.mp3".into(), relative_path: "media/gone.mp3".into(),
            original_path: None, sha256: None, duration_secs: 180.0, sample_rate: 44100,
        });
        for (id, start, dur, in_s, out) in [
            ("c1", 0u64, 900u64, 0.0f64, Some(30.0f64)),
            ("c2", 300, 600, 30.0, Some(60.0)),
        ] {
            let mut c = Clip::new(id, "a1", start, dur);
            c.media_id = Some("m1".into());
            c.folder_id = Some("main".into());
            c.source_in_secs = in_s;
            c.source_out_secs = out;
            p.clips.insert(id.into(), c);
        }
        (p, d)
    }

    #[test]
    fn a_missing_file_is_reported_while_the_appearances_survive() {
        let (p, d) = ctx("missing");
        assert!(is_missing(&d, &p.media[0]));
        assert_eq!(p.clips.len(), 2, "a missing file must never drop appearances");
    }

    #[test]
    fn restoring_the_file_makes_it_present_again_without_touching_clips() {
        let (p, d) = ctx("restore");
        // "Relink": the file becomes reachable again under the same relative path.
        std::fs::write(d.join("media/gone.mp3"), b"audio").unwrap();
        assert!(!is_missing(&d, &p.media[0]));
        assert_eq!(p.clips["c1"].source_in_secs, 0.0);
        assert_eq!(p.clips["c1"].source_out_secs, Some(30.0));
        assert_eq!(p.clips["c2"].start_frame, 300);
        assert_eq!(p.clips["c2"].source_in_secs, 30.0);
    }

    #[test]
    fn the_media_id_is_the_stable_link() {
        let (mut p, d) = ctx("stable");
        // A relink rewrites the path/sha/duration but keeps the id.
        let before_ids: Vec<String> = p.clips.values().filter_map(|c| c.media_id.clone()).collect();
        std::fs::write(d.join("media/gone.mp3"), b"new audio").unwrap();
        let m = p.media.get_mut(0).unwrap();
        m.duration_secs = 200.0;
        m.sha256 = Some("abc".into());
        let after_ids: Vec<String> = p.clips.values().filter_map(|c| c.media_id.clone()).collect();
        assert_eq!(before_ids, after_ids, "appearances point at the id, which never changes");
        assert!(p.clips.values().all(|c| c.media_id.is_some()));
    }
}
