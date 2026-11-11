//! End-to-end media/persistence verification (brief items 16 & 17).
//!
//! 16. import -> save -> (simulated) quit -> reopen -> waveform available
//!     delete cache/peaks -> reopen -> cache regenerated, media unchanged
//! 17. import the same file twice -> one media object, one payload
//!     import a different file with the same filename -> different hash
use showcore::audio::peak::PeakPyramid;
use showcore::media;
use showcore::model::project::{MediaRef, Project};
use std::path::{Path, PathBuf};

fn analyze(p: &Path) -> Result<(PeakPyramid, u32, u16, f64), String> {
    use showcore::audio::decode::FileSource;
    use showcore::audio::source::AudioSource;
    let mut s = FileSource::open(p).map_err(|e| e.to_string())?;
    let info = s.info().clone();
    let ch = info.channels.max(1) as usize;
    let mut mono = Vec::new();
    let mut buf = vec![0.0f32; 8192 * ch];
    loop {
        let n = s.read(&mut buf, 8192);
        if n == 0 { break; }
        for i in 0..n {
            let mut acc = 0.0;
            for c in 0..ch { acc += buf[i * ch + c]; }
            mono.push(acc / ch as f32);
        }
        if mono.len() > 20_000_000 { break; }
    }
    let pyr = PeakPyramid::build(&mono, info.sample_rate, 8192);
    Ok((pyr, info.sample_rate, info.channels, info.duration_secs))
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("showcore-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn main() {
    let fixture = PathBuf::from("wavetest/fixture-30s.wav");
    if !fixture.exists() {
        println!("RESULT: fixture missing at {}", fixture.display());
        std::process::exit(2);
    }
    let mut failures = 0;
    macro_rules! check {
        ($name:expr, $cond:expr, $detail:expr) => {
            if $cond { println!("  PASS  {:<52} {}", $name, $detail); }
            else { println!("  FAIL  {:<52} {}", $name, $detail); failures += 1; }
        };
    }

    println!("=== 16. persistence round-trip ===");
    let pkg = tmp("persist");
    let mut project = Project::new("Media E2E");
    let r1 = media::import_file(&pkg, &fixture, analyze).expect("import");
    project.media.push(r1.media.clone());
    showcore::save_package(&pkg, &project).expect("save");
    check!("import reports not duplicated", !r1.deduplicated, "");
    check!("pyramid built on first import", r1.pyramid_built, "");
    check!("manifest exists", pkg.join("project.json").exists(), "");
    check!("media copied into package", pkg.join(&r1.media.relative_path).exists(),
           &r1.media.relative_path);
    check!("pyramid cache exists", media::peaks_path(&pkg, &r1.media.id).exists(), "");

    // "quit" = drop everything; "reopen" = load from disk
    let loaded = showcore::load_package(&pkg).expect("load");
    check!("reopened project keeps media", loaded.project.media.len() == 1,
           format!("{} entries", loaded.project.media.len()));
    let pyr = media::load_pyramid(&pkg, &r1.media.id);
    check!("waveform available after reopen", pyr.is_some(),
           pyr.as_ref().map(|p| format!("{} bins, {:.1}s", p.levels[0].len(), p.duration_secs()))
              .unwrap_or_default());

    // delete cache -> reopen -> regenerated, media unchanged
    let media_bytes_before = std::fs::read(pkg.join(&r1.media.relative_path)).unwrap();
    std::fs::remove_file(media::peaks_path(&pkg, &r1.media.id)).unwrap();
    check!("cache deleted for the test", !media::peaks_path(&pkg, &r1.media.id).exists(), "");
    let r2 = media::import_file(&pkg, &fixture, analyze).expect("re-import");
    check!("cache regenerated", r2.pyramid_built, "");
    check!("cache file present again", media::peaks_path(&pkg, &r1.media.id).exists(), "");
    let media_bytes_after = std::fs::read(pkg.join(&r1.media.relative_path)).unwrap();
    check!("media bytes unchanged", media_bytes_before == media_bytes_after,
           format!("{} bytes", media_bytes_after.len()));
    let loaded2 = showcore::load_package(&pkg).expect("reload");
    check!("project intact after cache loss", loaded2.project.media.len() == 1, "");

    println!("\n=== 17. hash / dedup regression ===");
    let r3 = media::import_file(&pkg, &fixture, analyze).expect("import same again");
    check!("same file -> same sha256", r3.media.id == r1.media.id, &r1.media.id[..16]);
    check!("same file -> deduplicated", r3.deduplicated, "");
    let files: Vec<_> = std::fs::read_dir(media::media_dir(&pkg)).unwrap()
        .filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    check!("only one payload in media/", files.len() == 1, format!("{} files", files.len()));
    let peaks: Vec<_> = std::fs::read_dir(media::peaks_dir(&pkg)).unwrap()
        .filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    check!("only one pyramid in cache/", peaks.len() == 1, format!("{} files", peaks.len()));

    // different content, same filename
    let other_dir = tmp("other");
    let other = other_dir.join("fixture-30s.wav");
    let mut bytes = std::fs::read(&fixture).unwrap();
    let n = bytes.len();
    for b in bytes[n / 2..n / 2 + 2000].iter_mut() { *b = b.wrapping_add(37); }
    std::fs::write(&other, &bytes).unwrap();
    let r4 = media::import_file(&pkg, &other, analyze).expect("import other");
    check!("same filename, different content -> different id", r4.media.id != r1.media.id,
           &r4.media.id[..16]);
    check!("same filename retained in the record", r4.media.name == "fixture-30s.wav",
           &r4.media.name);
    let files2 = std::fs::read_dir(media::media_dir(&pkg)).unwrap().count();
    check!("two distinct payloads now", files2 == 2, format!("{} files", files2));

    let _ = std::fs::remove_dir_all(&pkg);
    let _ = std::fs::remove_dir_all(&other_dir);
    println!("\nRESULT: {} failure(s)", failures);
    if failures > 0 { std::process::exit(1); }
}
