//! Phase 46 — fault recovery.
//!
//! A show must survive things going wrong mid-performance: the audio device
//! disappearing, a corrupt project file, a cue pointing at media that is no longer
//! there. The rule throughout is **never panic, never lose the show**: report the
//! fault, keep the transport running, and offer a recovery step.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Something that went wrong and what the operator can do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub kind: FaultKind,
    pub detail: String,
    /// True when the show can keep running while this is unresolved.
    pub survivable: bool,
    pub remedy: Remedy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultKind {
    AudioDeviceLost,
    AudioUnderrun,
    MediaMissing,
    CueTargetUnknown,
    ProjectCorrupt,
    ProjectTooNew,
    OutputUnreachable,
}

impl fmt::Display for FaultKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::AudioDeviceLost => "audio device lost",
            Self::AudioUnderrun => "audio underrun",
            Self::MediaMissing => "media missing",
            Self::CueTargetUnknown => "cue target unknown",
            Self::ProjectCorrupt => "project corrupt",
            Self::ProjectTooNew => "project too new",
            Self::OutputUnreachable => "output unreachable",
        };
        f.write_str(s)
    }
}

/// What the operator (or the app) should do next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Remedy {
    None,
    RetryAudio { attempts: u32 },
    RelinkMedia { media: String },
    RepointCue { cue: String },
    RestoreBackup,
    UpdateApplication,
    CheckNetwork,
}

impl Fault {
    pub fn new(kind: FaultKind, detail: impl Into<String>, remedy: Remedy) -> Self {
        let survivable = !matches!(kind, FaultKind::ProjectCorrupt);
        Self { kind, detail: detail.into(), survivable, remedy }
    }

    /// A one-line message suitable for a status bar.
    pub fn summary(&self) -> String {
        format!("{}: {}", self.kind, self.detail)
    }
}

/// Tracks repeated failures so the app can stop retrying forever.
#[derive(Debug, Default)]
pub struct RetryPolicy {
    attempts: Vec<(FaultKind, u32)>,
    pub max_attempts: u32,
}

impl RetryPolicy {
    pub fn new(max_attempts: u32) -> Self { Self { attempts: Vec::new(), max_attempts } }

    /// Record a failure and decide whether to try again.
    ///
    /// Backoff is expressed in *attempts*, not seconds, so the policy is testable
    /// without sleeping.
    pub fn should_retry(&mut self, kind: FaultKind) -> bool {
        if let Some(e) = self.attempts.iter_mut().find(|(k, _)| *k == kind) {
            e.1 += 1;
            e.1 <= self.max_attempts
        } else {
            self.attempts.push((kind, 1));
            1 <= self.max_attempts
        }
    }

    pub fn count(&self, kind: FaultKind) -> u32 {
        self.attempts.iter().find(|(k, _)| *k == kind).map(|(_, n)| *n).unwrap_or(0)
    }

    /// A device that came back resets its counter, so a later fault gets a fresh
    /// budget instead of instantly giving up.
    pub fn recovered(&mut self, kind: FaultKind) {
        self.attempts.retain(|(k, _)| *k != kind);
    }
}

/// Validate a project and report every problem instead of stopping at the first.
///
/// A show with one missing media file should still run the cues that do not use it.
pub fn audit(project: &crate::model::project::Project) -> Vec<Fault> {
    let mut out = Vec::new();

    for clip in project.clips.values() {
        if let Some(m) = &clip.media_id {
            if !project.media.iter().any(|x| &x.id == m) {
                out.push(Fault::new(
                    FaultKind::MediaMissing,
                    format!("clip {} references media {} which is not in the project", clip.id, m),
                    Remedy::RelinkMedia { media: m.clone() },
                ));
            }
        }
        if let Some(c) = &clip.cue_id {
            if !project.cues.contains_key(c) {
                out.push(Fault::new(
                    FaultKind::CueTargetUnknown,
                    format!("clip {} references cue {} which does not exist", clip.id, c),
                    Remedy::RepointCue { cue: c.clone() },
                ));
            }
        }
    }

    for f in &project.folders {
        for child in &f.children {
            if !project.cues.contains_key(child) {
                out.push(Fault::new(
                    FaultKind::CueTargetUnknown,
                    format!("folder {} lists missing cue {}", f.id, child),
                    Remedy::RepointCue { cue: child.clone() },
                ));
            }
        }
    }

    out
}

/// Result of trying to load a project when the file may be damaged.
#[derive(Debug)]
pub enum LoadOutcome {
    Ok(crate::model::project::Project),
    /// The primary file failed but a backup loaded; the operator should be told.
    FromBackup { project: crate::model::project::Project, why: String },
    Failed(Fault),
}

/// Load a project, falling back to a `.bak` sibling when the main file is damaged.
pub fn load_with_recovery(path: &std::path::Path) -> LoadOutcome {
    match crate::load_package(path) {
        Ok(l) => LoadOutcome::Ok(l.project),
        Err(primary) => {
            let bak = path.with_extension("bak");
            if bak.exists() {
                match crate::load_package(&bak) {
                    Ok(l) => LoadOutcome::FromBackup {
                        project: l.project,
                        why: primary.to_string(),
                    },
                    Err(also) => LoadOutcome::Failed(Fault::new(
                        FaultKind::ProjectCorrupt,
                        format!("{primary}; backup also failed: {also}"),
                        Remedy::RestoreBackup,
                    )),
                }
            } else {
                let kind = if primary.to_string().contains("schema")
                    || primary.to_string().contains("newer") {
                    FaultKind::ProjectTooNew
                } else {
                    FaultKind::ProjectCorrupt
                };
                let remedy = if kind == FaultKind::ProjectTooNew {
                    Remedy::UpdateApplication
                } else {
                    Remedy::RestoreBackup
                };
                LoadOutcome::Failed(Fault::new(kind, primary.to_string(), remedy))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::Cue;
    use crate::model::project::{MediaRef, Project};
    use crate::model::timeline::Clip;
    use crate::time::Rate;

    fn project_with_media() -> Project {
        let mut p = Project::new("t");
        p.rate = Rate::FPS_30;
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/a.wav".into(),
            original_path: None, sha256: None, duration_secs: 10.0, sample_rate: 48_000,
        });
        p
    }

    #[test]
    fn a_healthy_project_has_no_faults() {
        let mut p = project_with_media();
        let mut c = Clip::new("clip-1", "a1", 0, 100);
        c.media_id = Some("m1".into());
        p.clips.insert("clip-1".into(), c);
        assert!(audit(&p).is_empty());
    }

    #[test]
    fn a_missing_media_file_is_reported_not_fatal() {
        let mut p = Project::new("t");
        let mut c = Clip::new("clip-1", "a1", 0, 100);
        c.media_id = Some("gone".into());
        p.clips.insert("clip-1".into(), c);
        let f = audit(&p);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].kind, FaultKind::MediaMissing);
        assert!(f[0].survivable, "the show must still run without that clip");
        assert_eq!(f[0].remedy, Remedy::RelinkMedia { media: "gone".into() });
    }

    #[test]
    fn a_clip_pointing_at_a_deleted_cue_is_reported() {
        let mut p = Project::new("t");
        let mut c = Clip::new("clip-1", "v1", 0, 0);
        c.cue_id = Some("nope".into());
        p.clips.insert("clip-1".into(), c);
        let f = audit(&p);
        assert!(f.iter().any(|x| x.kind == FaultKind::CueTargetUnknown));
    }

    #[test]
    fn audit_reports_every_problem_not_just_the_first() {
        let mut p = Project::new("t");
        for i in 0..5 {
            let mut c = Clip::new(&format!("clip-{i}"), "a1", 0, 10);
            c.media_id = Some(format!("missing-{i}"));
            p.clips.insert(format!("clip-{i}"), c);
        }
        assert_eq!(audit(&p).len(), 5, "all five must be listed so the operator sees the scale");
    }

    #[test]
    fn a_folder_listing_a_missing_cue_is_reported() {
        let mut p = Project::new("t");
        p.folders[0].children.push("ghost".into());
        assert!(audit(&p).iter().any(|f| f.kind == FaultKind::CueTargetUnknown));
    }

    #[test]
    fn retry_stops_after_the_budget() {
        let mut r = RetryPolicy::new(3);
        assert!(r.should_retry(FaultKind::AudioDeviceLost));
        assert!(r.should_retry(FaultKind::AudioDeviceLost));
        assert!(r.should_retry(FaultKind::AudioDeviceLost));
        assert!(!r.should_retry(FaultKind::AudioDeviceLost), "4th attempt must be refused");
        assert_eq!(r.count(FaultKind::AudioDeviceLost), 4);
    }

    #[test]
    fn a_recovery_resets_the_budget() {
        let mut r = RetryPolicy::new(2);
        r.should_retry(FaultKind::AudioDeviceLost);
        r.should_retry(FaultKind::AudioDeviceLost);
        assert!(!r.should_retry(FaultKind::AudioDeviceLost));
        r.recovered(FaultKind::AudioDeviceLost);
        assert!(r.should_retry(FaultKind::AudioDeviceLost),
                "after the device comes back, a new fault gets a fresh budget");
    }

    #[test]
    fn retry_budgets_are_per_fault_kind() {
        let mut r = RetryPolicy::new(1);
        assert!(r.should_retry(FaultKind::AudioDeviceLost));
        assert!(!r.should_retry(FaultKind::AudioDeviceLost));
        assert!(r.should_retry(FaultKind::OutputUnreachable),
                "exhausting one kind must not silence another");
    }

    #[test]
    fn a_corrupt_project_is_not_survivable_but_others_are() {
        let corrupt = Fault::new(FaultKind::ProjectCorrupt, "bad json", Remedy::RestoreBackup);
        assert!(!corrupt.survivable);
        let media = Fault::new(FaultKind::MediaMissing, "x", Remedy::RelinkMedia { media: "m".into() });
        assert!(media.survivable);
    }

    #[test]
    fn fault_summary_is_readable() {
        let f = Fault::new(FaultKind::AudioDeviceLost, "coreaudio -10875", Remedy::None);
        assert_eq!(f.summary(), "audio device lost: coreaudio -10875");
    }

    #[test]
    fn loading_a_missing_project_fails_without_panicking() {
        let out = load_with_recovery(std::path::Path::new("/nonexistent/nope.showproj"));
        match out {
            LoadOutcome::Failed(f) => {
                assert!(matches!(f.kind, FaultKind::ProjectCorrupt | FaultKind::ProjectTooNew));
                assert_eq!(f.remedy, Remedy::RestoreBackup);
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn recovery_uses_a_backup_when_the_main_file_is_damaged() {
        let dir = std::env::temp_dir().join("phase46-backup.showproj");
        let _ = std::fs::remove_dir_all(&dir);
        let mut p = Project::new("recovered");
        p.rate = Rate::FPS_30;
        p.add_cue(Cue::new("c1", "C1")).unwrap();
        crate::save_package(&dir, &p).expect("save");
        // make the backup, then damage the primary
        let bak = dir.with_extension("bak");
        let _ = std::fs::remove_dir_all(&bak);
        crate::save_package(&bak, &p).expect("save bak");
        std::fs::write(dir.join("project.json"), b"{ this is not json").unwrap();

        match load_with_recovery(&dir) {
            LoadOutcome::FromBackup { project, why } => {
                assert_eq!(project.cues.len(), 1);
                assert!(!why.is_empty(), "the reason the primary failed must be reported");
            }
            other => panic!("expected backup recovery, got {other:?}"),
        }
    }

    #[test]
    fn a_damaged_project_with_no_backup_reports_a_restore_step() {
        let dir = std::env::temp_dir().join("phase46-nobackup.showproj");
        let _ = std::fs::remove_dir_all(&dir);
        let mut p = Project::new("x");
        p.rate = Rate::FPS_30;
        crate::save_package(&dir, &p).expect("save");
        let _ = std::fs::remove_dir_all(dir.with_extension("bak"));
        std::fs::write(dir.join("project.json"), b"garbage").unwrap();

        match load_with_recovery(&dir) {
            LoadOutcome::Failed(f) => {
                assert_eq!(f.kind, FaultKind::ProjectCorrupt);
                assert_eq!(f.remedy, Remedy::RestoreBackup);
            }
            other => panic!("expected failure, got {other:?}"),
        }
    }
}
