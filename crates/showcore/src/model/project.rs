use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::cue::Cue;
use super::timeline::{Clip, Folder};
use crate::time::Rate;

/// Current schema version. Bump on any breaking model change and add a migration.
pub const SCHEMA_VERSION: u32 = 2;

/// A media reference. Media bytes never live in this document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    pub id: String,
    pub name: String,
    /// Path relative to the project package root. Canonical.
    pub relative_path: String,
    /// Absolute path from the authoring machine. Fallback only, never canonical.
    #[serde(default)]
    pub original_path: Option<String>,
    /// SHA-256 of the media bytes, for verification.
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub duration_secs: f64,
    #[serde(default)]
    pub sample_rate: u32,
}

/// OSC output target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OscTarget {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub enabled: bool,
}

impl OscTarget {
    pub fn new(id: impl Into<String>, name: impl Into<String>, host: impl Into<String>, port: u16) -> Self {
        OscTarget { id: id.into(), name: name.into(), host: host.into(), port, enabled: false }
    }
}

/// OSC input listener configuration. `enabled` is false by default and the
/// listener is NEVER started automatically on open (fixes the reference defect).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OscInput {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub enabled: bool,
}

impl OscInput {
    pub fn new(id: impl Into<String>, name: impl Into<String>, port: u16) -> Self {
        OscInput { id: id.into(), name: name.into(), host: "0.0.0.0".into(), port, enabled: false }
    }
}

/// Timecode input settings, stored with the show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LtcConfig {
    /// Input device name substring; empty means the system default input.
    #[serde(default)]
    pub device: String,
    /// Whether incoming timecode is allowed to move the transport.
    /// Defaults to false: opening a show must not arm chase by itself.
    #[serde(default)]
    pub chase: bool,
    /// Offset (frames) above which chase jumps instead of slewing.
    #[serde(default = "default_jump")]
    pub jump_threshold: f64,
    /// Offset (frames) inside which chase does nothing.
    #[serde(default = "default_lock")]
    pub lock_threshold: f64,
    /// Maximum rate deviation while slewing.
    #[serde(default = "default_slew")]
    pub max_slew: f64,
}

fn default_jump() -> f64 { 12.0 }
fn default_lock() -> f64 { 1.5 }
fn default_slew() -> f64 { 0.05 }

impl Default for LtcConfig {
    fn default() -> Self {
        LtcConfig {
            device: String::new(),
            chase: false,
            jump_threshold: default_jump(),
            lock_threshold: default_lock(),
            max_slew: default_slew(),
        }
    }
}


#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: u32,
    /// Bumped by every mutation. Lets the scheduler detect changes in O(1) instead
    /// of hashing the whole cue table on each tick.
    #[serde(default)]
    pub revision: u64,
    pub name: String,
    pub rate: Rate,
    #[serde(default)]
    pub drop_frame: bool,
    /// Global timecode offset applied to the transport.
    #[serde(default)]
    pub offset_frames: u64,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub active_folder_id: String,
    #[serde(default)]
    pub cues: BTreeMap<String, Cue>,
    #[serde(default)]
    pub clips: BTreeMap<String, Clip>,
    #[serde(default)]
    pub media: Vec<MediaRef>,
    #[serde(default)]
    pub osc_outputs: Vec<OscTarget>,
    #[serde(default)]
    pub osc_inputs: Vec<OscInput>,
    /// Timecode input configuration. Present in the file but never auto-started:
    /// opening a show must not begin listening to an audio device.
    #[serde(default)]
    pub ltc: LtcConfig,
    /// Unknown fields preserved verbatim for forward compatibility.
    #[serde(flatten, default)]
    pub unknown: BTreeMap<String, serde_json::Value>,
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        let folder = Folder::new("main", "Chính").with_default_tracks();
        Project {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            name: name.into(),
            rate: Rate::FPS_30,
            drop_frame: false,
            offset_frames: 0,
            active_folder_id: folder.id.clone(),
            folders: vec![folder],
            cues: BTreeMap::new(),
            clips: BTreeMap::new(),
            media: Vec::new(),
            osc_outputs: vec![OscTarget::new("out1", "OSC Out 1", "127.0.0.1", 7001)],
            ltc: LtcConfig::default(),
            osc_inputs: vec![OscInput::new("in1", "OSC In 1", 7000)],
            unknown: BTreeMap::new(),
        }
    }

    pub fn active_folder(&self) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == self.active_folder_id)
    }

    /// Insert a cue and append it to the active folder's ordered list.
    /// Create a new empty folder ("Bài") and make it active.
    pub fn add_folder(&mut self, id: &str, name: &str) -> Result<(), ProjectError> {
        if self.folders.iter().any(|f| f.id == id) {
            return Err(ProjectError::DuplicateFolder(id.to_string()));
        }
        let mut f = Folder::new(id, name);
        f.children.clear();
        self.folders.push(f);
        self.active_folder_id = id.to_string();
        self.revision += 1;
        Ok(())
    }

    /// Add a cue into a specific folder, regardless of which folder is active.
    pub fn add_cue_to_folder(&mut self, mut cue: Cue, folder_id: &str) -> Result<(), ProjectError> {
        if self.cues.contains_key(&cue.id) {
            return Err(ProjectError::DuplicateCue(cue.id.clone()));
        }
        let idx = self.folders.iter().position(|f| f.id == folder_id)
            .ok_or_else(|| ProjectError::UnknownFolder(folder_id.to_string()))?;
        let id = cue.id.clone();
        cue.folder_id = Some(folder_id.to_string());
        self.cues.insert(id.clone(), cue);
        self.folders[idx].children.push(id);
        self.revision += 1;
        Ok(())
    }

    pub fn add_cue(&mut self, cue: Cue) -> Result<(), ProjectError> {
        if self.cues.contains_key(&cue.id) {
            return Err(ProjectError::DuplicateCue(cue.id.clone()));
        }
        let id = cue.id.clone();
        self.cues.insert(id.clone(), cue);
        self.revision += 1;
        if let Some(idx) = self.folders.iter().position(|f| f.id == self.active_folder_id) {
            self.folders[idx].children.push(id);
        }
        Ok(())
    }

    /// Remove a cue and every clip that referenced it.
    pub fn remove_cue(&mut self, id: &str) -> bool {
        self.revision += 1;
        let existed = self.cues.remove(id).is_some();
        if existed {
            self.clips.retain(|_, c| c.cue_id.as_deref() != Some(id));
            for f in &mut self.folders {
                f.children.retain(|c| c != id);
            }
        }
        existed
    }

    /// Reorder a cue inside its folder's cue list.
    pub fn move_cue(&mut self, id: &str, delta: i32) -> bool {
        let Some(idx) = self.folders.iter().position(|f| f.id == self.active_folder_id) else { return false };
        let children = &mut self.folders[idx].children;
        let Some(pos) = children.iter().position(|c| c == id) else { return false };
        let target = (pos as i32 + delta).clamp(0, children.len() as i32 - 1) as usize;
        if target == pos { return false; }
        let v = children.remove(pos);
        children.insert(target, v);
        true
    }

    /// Validate internal consistency. Called after load and before save.
    pub fn validate(&self) -> Result<(), ProjectError> {
        self.rate.validate()?;
        if self.drop_frame && !self.rate.supports_drop_frame() {
            return Err(ProjectError::Invalid(format!(
                "drop-frame is not valid at {}", self.rate
            )));
        }
        if !self.folders.iter().any(|f| f.id == self.active_folder_id) {
            return Err(ProjectError::Invalid(format!(
                "active folder {:?} does not exist", self.active_folder_id
            )));
        }
        for f in &self.folders {
            for c in &f.children {
                if !self.cues.contains_key(c) {
                    return Err(ProjectError::DanglingCueRef(c.clone()));
                }
            }
        }
        for (id, clip) in &self.clips {
            if let Some(c) = &clip.cue_id {
                if !self.cues.contains_key(c) {
                    return Err(ProjectError::DanglingClipCue { clip: id.clone(), cue: c.clone() });
                }
            }
            if let Some(m) = &clip.media_id {
                if !self.media.iter().any(|x| &x.id == m) {
                    return Err(ProjectError::DanglingClipMedia { clip: id.clone(), media: m.clone() });
                }
            }
            if !clip.is_cue() && !clip.is_audio() {
                return Err(ProjectError::Invalid(format!(
                    "clip {id:?} references neither a cue nor media"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectError {
    #[error(transparent)]
    Time(#[from] crate::time::TimeError),
    #[error("duplicate cue id {0:?}")]
    DuplicateCue(String),
    #[error("folder references missing cue {0:?}")]
    DanglingCueRef(String),
    #[error("duplicate folder id {0:?}")]
    DuplicateFolder(String),
    #[error("unknown folder {0:?}")]
    UnknownFolder(String),
    #[error("clip {clip:?} references missing cue {cue:?}")]
    DanglingClipCue { clip: String, cue: String },
    #[error("clip {clip:?} references missing media {media:?}")]
    DanglingClipMedia { clip: String, media: String },
    #[error("invalid project: {0}")]
    Invalid(String),
    #[error("document schema version {found} is newer than supported {supported}")]
    SchemaTooNew { found: u32, supported: u32 },
    #[error("document schema version {found} could not be migrated")]
    MigrationFailed { found: u32 },
    #[error("malformed project document: {0}")]
    Malformed(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::{CueMode, OscArg};

    #[test]
    fn new_project_matches_reference_defaults() {
        let p = Project::new("Untitled");
        assert_eq!(p.rate, Rate::FPS_30);
        assert_eq!(p.schema_version, SCHEMA_VERSION);
        assert_eq!(p.osc_outputs[0].host, "127.0.0.1");
        assert_eq!(p.osc_outputs[0].port, 7001);
        assert!(!p.osc_outputs[0].enabled, "output must start disabled");
        assert_eq!(p.osc_inputs[0].port, 7000);
        assert!(!p.osc_inputs[0].enabled, "listener must start disabled");
        assert_eq!(p.active_folder().unwrap().tracks.len(), 4);
    }

    #[test]
    fn add_and_remove_cue_maintains_folder_order() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("a", "A")).unwrap();
        p.add_cue(Cue::new("b", "B")).unwrap();
        p.add_cue(Cue::new("c", "C")).unwrap();
        assert_eq!(p.active_folder().unwrap().children, vec!["a", "b", "c"]);
        assert!(p.remove_cue("b"));
        assert_eq!(p.active_folder().unwrap().children, vec!["a", "c"]);
        assert!(!p.remove_cue("b"));
    }

    #[test]
    fn duplicate_cue_rejected() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("a", "A")).unwrap();
        assert!(matches!(p.add_cue(Cue::new("a", "A2")), Err(ProjectError::DuplicateCue(_))));
    }

    #[test]
    fn removing_cue_removes_dependent_clips() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("a", "A")).unwrap();
        let mut clip = Clip::new("cl", "v1", 0, 50);
        clip.cue_id = Some("a".into());
        p.clips.insert("cl".into(), clip);
        p.validate().unwrap();
        p.remove_cue("a");
        assert!(p.clips.is_empty());
        p.validate().unwrap();
    }

    #[test]
    fn move_cue_respects_bounds() {
        let mut p = Project::new("t");
        for id in ["a", "b", "c"] { p.add_cue(Cue::new(id, id)).unwrap(); }
        assert!(p.move_cue("a", 1));
        assert_eq!(p.active_folder().unwrap().children, vec!["b", "a", "c"]);
        assert!(p.move_cue("c", -5));
        assert_eq!(p.active_folder().unwrap().children, vec!["c", "b", "a"]);
        assert!(!p.move_cue("c", -1), "already first");
    }

    #[test]
    fn validate_catches_dangling_refs() {
        let mut p = Project::new("t");
        p.folders[0].children.push("ghost".into());
        assert!(matches!(p.validate(), Err(ProjectError::DanglingCueRef(_))));
    }

    #[test]
    fn validate_rejects_drop_frame_at_30fps() {
        let mut p = Project::new("t");
        p.drop_frame = true;
        assert!(p.validate().is_err());
        p.rate = Rate::FPS_29_97;
        p.validate().unwrap();
    }

    #[test]
    fn validate_rejects_missing_active_folder() {
        let mut p = Project::new("t");
        p.active_folder_id = "nope".into();
        assert!(p.validate().is_err());
    }

    #[test]
    fn roundtrip_preserves_all_fields() {
        let mut p = Project::new("Round Trip");
        let mut cue = Cue::new("c1", "Cue 1");
        cue.mode = CueMode::Hold;
        cue.osc_address = "/composition/layers/1/clips/1/connect".into();
        cue.args = vec![OscArg::Int(1), OscArg::Float(0.5), OscArg::Str("s".into()), OscArg::Bool(false)];
        p.add_cue(cue).unwrap();
        let j = serde_json::to_string(&p).unwrap();
        let back: Project = serde_json::from_str(&j).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn unknown_fields_are_preserved() {
        let mut p = Project::new("t");
        p.unknown.insert("futureField".into(), serde_json::json!({"a": 1}));
        let j = serde_json::to_string(&p).unwrap();
        let back: Project = serde_json::from_str(&j).unwrap();
        assert_eq!(back.unknown.get("futureField").unwrap()["a"], 1);
    }
}

#[cfg(test)]
mod ltc_config_tests {
    use super::*;

    #[test]
    fn default_config_is_safe() {
        let c = LtcConfig::default();
        assert!(!c.chase, "chase must never be armed by default");
        assert!(c.device.is_empty(), "no device is preselected");
        assert_eq!(c.jump_threshold, 12.0);
        assert_eq!(c.lock_threshold, 1.5);
        assert_eq!(c.max_slew, 0.05);
    }

    #[test]
    fn config_survives_json_round_trip() {
        let mut p = Project::new("ltc");
        p.ltc = LtcConfig {
            device: "Loopback Audio".into(),
            chase: true,
            jump_threshold: 20.0,
            lock_threshold: 2.5,
            max_slew: 0.02,
        };
        let j = serde_json::to_string(&p).unwrap();
        let back: Project = serde_json::from_str(&j).unwrap();
        assert_eq!(back.ltc, p.ltc, "LTC settings must persist with the show");
    }

    #[test]
    fn an_old_project_without_ltc_still_loads() {
        // Forward/backward compatibility: files written before LTC existed must
        // still open, with safe defaults.
        let mut v = serde_json::to_value(Project::new("old")).unwrap();
        v.as_object_mut().unwrap().remove("ltc");
        let p: Project = serde_json::from_value(v).expect("old project must load");
        assert!(!p.ltc.chase);
        assert!(p.ltc.device.is_empty());
    }

    #[test]
    fn a_partial_ltc_block_fills_in_defaults() {
        let mut v = serde_json::to_value(Project::new("partial")).unwrap();
        v["ltc"] = serde_json::json!({ "chase": true });
        let p: Project = serde_json::from_value(v).unwrap();
        assert!(p.ltc.chase);
        assert_eq!(p.ltc.jump_threshold, 12.0, "missing fields take defaults");
    }
}
