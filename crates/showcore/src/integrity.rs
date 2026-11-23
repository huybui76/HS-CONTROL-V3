//! Phase 47 — data integrity.
//!
//! Media is stored content-addressed (`media/<sha256>.wav`), but nothing verified
//! that the bytes on disk still hash to that name. A file edited, truncated or
//! silently replaced would load and play garbled audio with no warning.
//!
//! Everything here is read-only and cheap enough to run on project open.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntegrityIssue {
    /// The file named by the hash is not there.
    MediaMissing { media: String, path: String },
    /// The file is there but its bytes hash to something else.
    MediaCorrupt { media: String, expected: String, actual: String },
    /// The project references a media id that has no entry.
    MediaUnreferenced { clip: String, media: String },
    /// The project file itself changed since it was written.
    ProjectChanged { expected: String, actual: String },
}

impl IntegrityIssue {
    pub fn is_fatal(&self) -> bool {
        matches!(self, Self::ProjectChanged { .. })
    }
    pub fn describe(&self) -> String {
        match self {
            Self::MediaMissing { media, path } => format!("thiếu file nhạc cho {media} ({path})"),
            Self::MediaCorrupt { media, .. } => format!("file nhạc của {media} đã bị thay đổi"),
            Self::MediaUnreferenced { clip, media } => {
                format!("clip {clip} trỏ tới media {media} không tồn tại")
            }
            Self::ProjectChanged { .. } => "file project đã bị thay đổi ngoài ứng dụng".into(),
        }
    }
}

/// SHA-256 of a byte slice, hex-encoded.
///
/// A tiny local implementation keeps this module dependency-free; correctness is
/// pinned by the NIST test vectors in the tests below.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hash = SHA256_INITIAL;
    let mut blocks = data.chunks_exact(64);
    for block in &mut blocks { sha256_block(&mut hash, block); }
    sha256_finish(&mut hash, blocks.remainder(), data.len() as u64)
}

const SHA256_INITIAL: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

/// Read, hash and copy the same bytes without holding a complete media file.
pub(crate) fn copy_and_sha256(
    mut input: impl std::io::Read, mut output: impl std::io::Write,
) -> std::io::Result<String> {
    let mut buffer = [0u8; 64 * 1024];
    let mut hash = SHA256_INITIAL;
    let mut total = 0u64;
    let mut tail = 0;
    loop {
        let count = match input.read(&mut buffer[tail..]) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let end = tail + count;
        total += count as u64;
        output.write_all(&buffer[tail..end])?;
        let mut blocks = buffer[..end].chunks_exact(64);
        for block in &mut blocks { sha256_block(&mut hash, block); }
        tail = blocks.remainder().len();
        buffer.copy_within(end - tail..end, 0);
    }
    Ok(sha256_finish(&mut hash, &buffer[..tail], total))
}

fn sha256_finish(hash: &mut [u32; 8], tail: &[u8], bytes: u64) -> String {
    let mut padding = [0u8; 128];
    padding[..tail.len()].copy_from_slice(tail);
    padding[tail.len()] = 0x80;
    let end = if tail.len() < 56 { 64 } else { 128 };
    padding[end - 8..end].copy_from_slice(&bytes.wrapping_mul(8).to_be_bytes());
    for block in padding[..end].chunks_exact(64) { sha256_block(hash, block); }
    hash.iter().map(|x| format!("{x:08x}")).collect()
}

fn sha256_block(h: &mut [u32; 8], chunk: &[u8]) {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3],
        ]);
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

/// SHA-256 of a file, or None when it cannot be read.
pub fn file_sha256(path: &Path) -> Option<String> {
    copy_and_sha256(std::fs::File::open(path).ok()?, std::io::sink()).ok()
}

/// Verify every media file a project references.
///
/// Returns one issue per problem; an empty vector means everything checks out.
pub fn verify_media(root: &Path, project: &crate::model::project::Project) -> Vec<IntegrityIssue> {
    let mut out = Vec::new();

    for m in &project.media {
        let Some(expected) = &m.sha256 else { continue };
        match crate::media::resolve(root, m).and_then(|path| file_sha256(&path)) {
            None => out.push(IntegrityIssue::MediaMissing {
                media: m.id.clone(),
                path: m.relative_path.clone(),
            }),
            Some(actual) if &actual != expected => out.push(IntegrityIssue::MediaCorrupt {
                media: m.id.clone(),
                expected: expected.clone(),
                actual,
            }),
            Some(_) => {}
        }
    }

    for clip in project.clips.values() {
        if let Some(m) = &clip.media_id {
            if !project.media.iter().any(|x| &x.id == m) {
                out.push(IntegrityIssue::MediaUnreferenced {
                    clip: clip.id.clone(), media: m.clone(),
                });
            }
        }
    }
    out
}

/// A manifest written next to the project so a later open can detect tampering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    /// SHA-256 of project.json as written.
    pub project_sha256: String,
    /// sha256 -> byte length, for every media file the project uses.
    pub media: Vec<(String, u64)>,
}

impl Manifest {
    pub fn build(root: &Path, project_json: &[u8]) -> Self {
        let mut media = Vec::new();
        for entry in std::fs::read_dir(root.join("media")).into_iter().flatten().flatten() {
            let p = entry.path();
            if p.is_file() {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if let Some(name) = p.file_stem().and_then(|s| s.to_str()) {
                    media.push((name.to_string(), len));
                }
            }
        }
        media.sort();
        Self { schema: 1, project_sha256: sha256_hex(project_json), media }
    }

    pub fn write(&self, root: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(root.join("manifest.json"), json)
    }

    pub fn read(root: &Path) -> Option<Self> {
        let b = std::fs::read(root.join("manifest.json")).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// Compare the recorded project hash against the current bytes.
    pub fn check_project(&self, current: &[u8]) -> Option<IntegrityIssue> {
        let actual = sha256_hex(current);
        if actual != self.project_sha256 {
            Some(IntegrityIssue::ProjectChanged {
                expected: self.project_sha256.clone(),
                actual,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::project::{MediaRef, Project};
    use crate::model::timeline::Clip;
    use crate::time::Rate;

    #[test]
    fn streaming_hash_copies_full_content_and_matches_slice_hash() {
        let source = (0..140_000).map(|index| (index % 251) as u8).collect::<Vec<_>>();
        let mut copy = Vec::new();
        let streamed = copy_and_sha256(source.as_slice(), &mut copy).unwrap();
        assert_eq!(copy, source);
        assert_eq!(streamed, sha256_hex(&source));
    }

    #[test]
    fn sha256_matches_the_nist_empty_vector() {
        // the canonical "SHA-256 of the empty string"
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn sha256_matches_the_nist_abc_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_matches_the_two_block_vector() {
        // 896 bits - exercises the padding boundary
        let msg = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(
            sha256_hex(msg),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn sha256_of_a_million_a() {
        // the standard long vector, cheap enough to include
        let msg = vec![b'a'; 1_000_000];
        assert_eq!(
            sha256_hex(&msg),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    fn project_with_media(sha: &str) -> Project {
        let mut p = Project::new("t");
        p.rate = Rate::FPS_30;
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/m1.wav".into(),
            original_path: None, sha256: Some(sha.into()),
            duration_secs: 1.0, sample_rate: 48_000,
        });
        p
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("media")).unwrap();
        d
    }

    #[test]
    fn an_matching_media_file_verifies() {
        let root = scratch("p47-ok");
        std::fs::write(root.join("media/m1.wav"), b"hello").unwrap();
        let p = project_with_media(&sha256_hex(b"hello"));
        assert!(verify_media(&root, &p).is_empty());
    }

    #[test]
    fn a_missing_media_file_is_reported() {
        let root = scratch("p47-missing");
        let p = project_with_media(&sha256_hex(b"hello"));
        let issues = verify_media(&root, &p);
        assert_eq!(issues.len(), 1);
        assert!(matches!(issues[0], IntegrityIssue::MediaMissing { .. }));
        assert!(!issues[0].is_fatal(), "a missing file must not block the project opening");
    }

    #[test]
    fn a_tampered_media_file_is_detected() {
        let root = scratch("p47-corrupt");
        std::fs::write(root.join("media/m1.wav"), b"tampered").unwrap();
        let p = project_with_media(&sha256_hex(b"hello"));
        let issues = verify_media(&root, &p);
        assert_eq!(issues.len(), 1);
        match &issues[0] {
            IntegrityIssue::MediaCorrupt { expected, actual, .. } => {
                assert_ne!(expected, actual);
                assert_eq!(actual, &sha256_hex(b"tampered"));
            }
            other => panic!("expected corruption, got {other:?}"),
        }
    }

    #[test]
    fn a_clip_pointing_at_unknown_media_is_reported() {
        let root = scratch("p47-unref");
        let mut p = Project::new("t");
        let mut c = Clip::new("clip-1", "a1", 0, 10);
        c.media_id = Some("ghost".into());
        p.clips.insert("clip-1".into(), c);
        assert!(verify_media(&root, &p)
            .iter().any(|i| matches!(i, IntegrityIssue::MediaUnreferenced { .. })));
    }

    #[test]
    fn the_manifest_detects_a_changed_project_file() {
        let root = scratch("p47-manifest");
        let original = br#"{"schema_version":1}"#;
        let m = Manifest::build(&root, original);
        m.write(&root).unwrap();
        assert!(m.check_project(original).is_none());

        let changed = br#"{"schema_version":1,"extra":true}"#;
        let issue = m.check_project(changed).expect("change must be detected");
        assert!(issue.is_fatal(), "a rewritten project blocks the open");
    }

    #[test]
    fn the_manifest_round_trips_through_disk() {
        let root = scratch("p47-roundtrip");
        std::fs::write(root.join("media/deadbeef.wav"), vec![0u8; 42]).unwrap();
        let m = Manifest::build(&root, b"{}");
        m.write(&root).unwrap();
        let back = Manifest::read(&root).expect("manifest must read back");
        assert_eq!(back, m);
        assert_eq!(back.media[0].0, "deadbeef");
        assert_eq!(back.media[0].1, 42);
    }

    #[test]
    fn a_media_ref_without_a_hash_is_skipped_not_failed() {
        // old projects may predate content addressing; they must still open
        let root = scratch("p47-nohash");
        let mut p = Project::new("t");
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/m1.wav".into(),
            original_path: None, sha256: None, duration_secs: 1.0, sample_rate: 48_000,
        });
        assert!(verify_media(&root, &p).is_empty());
    }

    #[test]
    fn issues_describe_themselves_for_the_operator() {
        let i = IntegrityIssue::MediaMissing { media: "m1".into(), path: "media/m1.wav".into() };
        assert!(i.describe().contains("m1"));
        let c = IntegrityIssue::MediaCorrupt {
            media: "m1".into(), expected: "a".into(), actual: "b".into(),
        };
        assert!(c.describe().contains("thay đổi"));
    }
}
