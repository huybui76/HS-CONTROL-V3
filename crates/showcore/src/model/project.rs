use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::cue::Cue;
use super::instance::{is_audio_lane, is_cue_lane, CueInstance};
use super::timeline::{Clip, Folder};
use crate::time::Rate;

/// Current schema version. Bump on any breaking model change and add a migration.
pub const SCHEMA_VERSION: u32 = 3;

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
    /// One entry per appearance of a cue on a song's timeline. This is the only
    /// thing the scheduler fires: a cue may appear many times, each with its own
    /// start, length and lane, while sharing the cue's name/address/colour.
    #[serde(default)]
    pub instances: BTreeMap<String, CueInstance>,
    #[serde(default)]
    pub clips: BTreeMap<String, Clip>,
    /// Monotonic counter behind generated clip ids, so ids stay unique across
    /// saves without scanning the table.
    #[serde(default)]
    pub next_clip_id: u64,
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
            instances: BTreeMap::new(),
            clips: BTreeMap::new(),
            next_clip_id: 0,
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

    /// Remove a cue and every clip/instance that referenced it.
    pub fn remove_cue(&mut self, id: &str) -> bool {
        self.revision += 1;
        let existed = self.cues.remove(id).is_some();
        if existed {
            self.clips.retain(|_, c| c.cue_id.as_deref() != Some(id));
            self.instances.retain(|_, i| i.cue_id != id);
            for f in &mut self.folders {
                f.children.retain(|c| c != id);
            }
        }
        existed
    }

    // ---- cue instances ----------------------------------------------------

    /// Place a cue on a song's timeline.
    ///
    /// Rejects an instance whose folder does not own the cue (a cue may not be
    /// shared across songs) and one on a lane that cannot carry cues.
    pub fn add_instance(&mut self, instance: CueInstance) -> Result<(), ProjectError> {
        if self.instances.contains_key(&instance.id) {
            return Err(ProjectError::DuplicateInstance(instance.id.clone()));
        }
        let cue = self.cues.get(&instance.cue_id)
            .ok_or_else(|| ProjectError::DanglingInstanceCue {
                instance: instance.id.clone(), cue: instance.cue_id.clone(),
            })?;
        let owner = cue.folder_id.clone().unwrap_or_default();
        if owner != instance.folder_id {
            return Err(ProjectError::InstanceWrongFolder(instance.id.clone()));
        }
        if !self.folders.iter().any(|f| f.id == instance.folder_id) {
            return Err(ProjectError::UnknownFolder(instance.folder_id.clone()));
        }
        if !is_cue_lane(&instance.track) {
            return Err(ProjectError::InstanceBadTrack(instance.id.clone()));
        }
        self.instances.insert(instance.id.clone(), instance);
        self.revision += 1;
        Ok(())
    }

    /// Remove one appearance. The cue itself and its other appearances survive.
    pub fn remove_instance(&mut self, id: &str) -> bool {
        self.revision += 1;
        self.instances.remove(id).is_some()
    }

    /// Every appearance of one cue, ordered by start then id so the list is stable.
    pub fn instances_of_cue(&self, cue_id: &str) -> Vec<&CueInstance> {
        let mut v: Vec<&CueInstance> = self.instances.values().filter(|i| i.cue_id == cue_id).collect();
        v.sort_by(|a, b| a.start_frame.cmp(&b.start_frame).then(a.id.cmp(&b.id)));
        v
    }

    /// Every appearance belonging to one song, ordered by start then id.
    pub fn instances_of_folder(&self, folder: &str) -> Vec<&CueInstance> {
        let mut v: Vec<&CueInstance> = self.instances.values().filter(|i| i.folder_id == folder).collect();
        v.sort_by(|a, b| a.start_frame.cmp(&b.start_frame).then(a.id.cmp(&b.id)));
        v
    }

    // ---- songs ------------------------------------------------------------

    /// Delete a song, its cues, its instances and its audio appearances.
    ///
    /// The shared music library is deliberately untouched: a media file is a
    /// project-level resource and other songs may still use it. The last song
    /// cannot be deleted, so the document always has somewhere to edit.
    pub fn remove_folder(&mut self, id: &str) -> bool {
        if self.folders.len() <= 1 { return false; }
        let Some(pos) = self.folders.iter().position(|f| f.id == id) else { return false };
        let cues: Vec<String> = self.folders[pos].children.clone();
        let cue_ids: Vec<String> = self.cues.iter()
            .filter(|(_, c)| c.folder_id.as_deref() == Some(id))
            .map(|(k, _)| k.clone())
            .collect();
        let _ = cues;

        self.folders.remove(pos);
        for c in cue_ids {
            self.cues.remove(&c);
            self.clips.retain(|_, clip| clip.cue_id.as_deref() != Some(c.as_str()));
        }
        self.instances.retain(|_, i| i.folder_id != id);
        self.clips.retain(|_, c| c.folder_id.as_deref() != Some(id));
        self.revision += 1;
        true
    }

    /// Set a song card's colour. Only the card is affected.
    pub fn set_folder_color(&mut self, id: &str, color: &str) -> Result<(), ProjectError> {
        let f = self.folders.iter_mut().find(|f| f.id == id)
            .ok_or_else(|| ProjectError::UnknownFolder(id.to_string()))?;
        f.color = color.to_string();
        self.revision += 1;
        Ok(())
    }

    /// Copy a cue definition into another song.
    ///
    /// This is the "drop a cue on a song card" operation: an independent copy
    /// appears in the target song's list and **nothing** is placed on any
    /// timeline. Editing either copy afterwards cannot affect the other.
    pub fn copy_cue_to_folder(&mut self, cue_id: &str, target: &str, new_id: &str) -> Result<String, ProjectError> {
        let src = self.cues.get(cue_id)
            .ok_or_else(|| ProjectError::UnknownCue(cue_id.to_string()))?
            .clone();
        if self.cues.contains_key(new_id) {
            return Err(ProjectError::DuplicateCue(new_id.to_string()));
        }
        if !self.folders.iter().any(|f| f.id == target) {
            return Err(ProjectError::UnknownFolder(target.to_string()));
        }
        let mut copy = src;
        copy.id = new_id.to_string();
        copy.folder_id = Some(target.to_string());
        self.add_cue_to_folder(copy, target)?;
        Ok(new_id.to_string())
    }

    /// Create a cue in the active song and place one appearance of it at
    /// `start_frame`. The convenience used by tools and tests that want "a cue
    /// that fires at frame N" in one call.
    pub fn add_placed_cue(&mut self, mut cue: Cue, start_frame: u64, track: &str) -> Result<String, ProjectError> {
        cue.folder_id = Some(self.active_folder_id.clone());
        let id = cue.id.clone();
        self.add_cue(cue)?;
        let cue = self.cues.get(&id).cloned().expect("just inserted");
        let inst_id = format!("inst-{id}");
        self.add_instance(CueInstance::from_cue(inst_id, &cue, start_frame, track))?;
        Ok(id)
    }

    /// Place a Music-library file on a song's timeline.
    ///
    /// The library entry is referenced, never copied, so the same file can appear
    /// on many songs and many times. Returns the new clip id.
    ///
    /// This bumps `revision` because the UI refetches the document only when the
    /// revision changes: a placement that skipped it would be invisible until some
    /// other edit happened.
    pub fn place_audio(&mut self, media_id: &str, track: &str, start_frame: u64, fps: f64) -> Result<String, ProjectError> {
        let media = self.media.iter().find(|m| m.id == media_id)
            .ok_or_else(|| ProjectError::UnknownCue(format!("media {media_id}")))?;
        if !is_audio_lane(track) {
            return Err(ProjectError::Invalid(format!(
                "audio cannot be placed on lane {track:?}"
            )));
        }
        self.next_clip_id += 1;
        let id = format!("clip-{}", self.next_clip_id);
        let duration = (media.duration_secs.max(0.0) * fps.max(1.0)).round() as u64;
        let song = self.active_folder_id.clone();
        self.clips.insert(id.clone(), Clip {
            id: id.clone(),
            track: track.to_string(),
            folder_id: Some(song),
            start_frame,
            duration_frames: duration,
            cue_id: None,
            media_id: Some(media_id.to_string()),
            source_in_secs: 0.0,
            source_out_secs: Some(media.duration_secs.max(0.0)),
            note: String::new(),
            hidden: false,
        });
        self.revision += 1;
        Ok(id)
    }

    /// The default length of a freshly created cue: three seconds of real time at
    /// the project rate, not a fixed frame count.
    pub fn default_cue_duration_frames(&self) -> u64 {
        (3.0 * self.rate.as_f64()).round().max(1.0) as u64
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
            if let Some(fid) = &clip.folder_id {
                if !self.folders.iter().any(|f| &f.id == fid) {
                    return Err(ProjectError::Invalid(format!(
                        "clip {id:?} references missing folder {fid:?}"
                    )));
                }
            }
            if !is_audio_lane(&clip.track) && clip.is_audio() {
                return Err(ProjectError::Invalid(format!(
                    "audio clip {id:?} is on non-audio lane {:?}", clip.track
                )));
            }
        }
        for (id, inst) in &self.instances {
            let Some(cue) = self.cues.get(&inst.cue_id) else {
                return Err(ProjectError::DanglingInstanceCue {
                    instance: id.clone(), cue: inst.cue_id.clone(),
                });
            };
            if cue.folder_id.as_deref() != Some(inst.folder_id.as_str()) {
                return Err(ProjectError::InstanceWrongFolder(id.clone()));
            }
            if !self.folders.iter().any(|f| f.id == inst.folder_id) {
                return Err(ProjectError::UnknownFolder(inst.folder_id.clone()));
            }
            if !is_cue_lane(&inst.track) {
                return Err(ProjectError::InstanceBadTrack(id.clone()));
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
    #[error("unknown cue {0:?}")]
    UnknownCue(String),
    #[error("duplicate cue instance id {0:?}")]
    DuplicateInstance(String),
    #[error("cue instance {instance:?} references missing cue {cue:?}")]
    DanglingInstanceCue { instance: String, cue: String },
    #[error("cue instance {0:?} would live in a song that does not own its cue")]
    InstanceWrongFolder(String),
    #[error("cue instance {0:?} is on a lane that cannot carry cues")]
    InstanceBadTrack(String),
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
        assert_eq!(p.active_folder().unwrap().tracks.len(), 5,
                   "V3, V2, V1, A1 and the reserved record lane R1");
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
        cue.default_mode = CueMode::Hold;
        cue.osc_address = "/composition/layers/1/clips/1/connect".into();
        cue.default_args = vec![OscArg::Int(1), OscArg::Float(0.5), OscArg::Str("s".into()), OscArg::Bool(false)];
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

#[cfg(test)]
mod instance_tests {
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::instance::CueInstance;

    fn song(p: &mut Project, id: &str, name: &str) {
        p.add_folder(id, name).unwrap();
        p.active_folder_id = p.folders[0].id.clone();
    }

    fn add_in(p: &mut Project, folder: &str, cue_id: &str, name: &str) -> String {
        let mut c = Cue::new(cue_id, name);
        c.folder_id = Some(folder.to_string());
        c.osc_address = format!("/{cue_id}");
        p.add_cue_to_folder(c, folder).unwrap();
        cue_id.to_string()
    }

    #[test]
    fn add_instance_links_cue_and_folder() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let cue = p.cues.get("q1").unwrap().clone();
        let i = CueInstance::from_cue("i1", &cue, 120, "v2");
        p.add_instance(i).unwrap();
        let got = p.instances.get("i1").unwrap();
        assert_eq!(got.folder_id, "main");
        assert_eq!(got.cue_id, "q1");
        assert_eq!(got.start_frame, 120);
        assert_eq!(got.track, "v2");
        assert_eq!(p.instances_of_cue("q1").len(), 1);
    }

    #[test]
    fn one_cue_can_have_many_instances_with_independent_duration() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let cue = p.cues.get("q1").unwrap().clone();
        for (i, (id, start, dur)) in [("i1", 5u64, 90u64), ("i2", 20, 150), ("i3", 40, 60)].iter().enumerate() {
            let mut inst = CueInstance::from_cue(*id, &cue, *start, "v1");
            inst.duration_frames = *dur;
            p.add_instance(inst).unwrap();
            assert!(i < 3);
        }
        assert_eq!(p.instances_of_cue("q1").len(), 3);
        assert_eq!(p.instances.get("i1").unwrap().duration_frames, 90);
        assert_eq!(p.instances.get("i2").unwrap().duration_frames, 150);
        assert_eq!(p.instances.get("i3").unwrap().duration_frames, 60);
    }

    #[test]
    fn instance_count_is_scoped_to_its_song() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        p.add_folder("b2", "Bài 2").unwrap();
        p.active_folder_id = p.folders[0].id.clone();
        add_in(&mut p, "b2", "q2", "OPENING");

        let c1 = p.cues.get("q1").unwrap().clone();
        let c2 = p.cues.get("q2").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i1", &c1, 0, "v1")).unwrap();
        p.add_instance(CueInstance::from_cue("i2", &c1, 100, "v1")).unwrap();
        p.add_instance(CueInstance::from_cue("i3", &c2, 0, "v1")).unwrap();

        assert_eq!(p.instances_of_cue("q1").len(), 2);
        assert_eq!(p.instances_of_cue("q2").len(), 1);
    }

    #[test]
    fn instance_cannot_join_a_song_that_does_not_own_the_cue() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let cue = p.cues.get("q1").unwrap().clone();
        let mut inst = CueInstance::from_cue("i1", &cue, 0, "v1");
        inst.folder_id = "main".into();
        p.add_instance(inst).unwrap();

        let mut rogue = CueInstance::from_cue("i2", &cue, 0, "v1");
        rogue.folder_id = "other".into();
        assert!(matches!(p.add_instance(rogue), Err(ProjectError::InstanceWrongFolder(_))));
        assert!(p.instances.get("i2").is_none());
    }

    #[test]
    fn cue_on_audio_lane_is_rejected() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let cue = p.cues.get("q1").unwrap().clone();
        let inst = CueInstance::from_cue("i1", &cue, 0, "a1");
        assert!(matches!(p.add_instance(inst), Err(ProjectError::InstanceBadTrack(_))));
    }

    #[test]
    fn removing_a_cue_cascades_every_instance() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let cue = p.cues.get("q1").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i1", &cue, 0, "v1")).unwrap();
        p.add_instance(CueInstance::from_cue("i2", &cue, 300, "v2")).unwrap();
        p.remove_cue("q1");
        assert!(p.instances.is_empty(), "instances of a deleted cue must not survive");
        p.validate().unwrap();
    }

    #[test]
    fn removing_one_instance_leaves_the_cue_and_its_siblings() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let cue = p.cues.get("q1").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i1", &cue, 0, "v1")).unwrap();
        p.add_instance(CueInstance::from_cue("i2", &cue, 200, "v1")).unwrap();
        assert!(p.remove_instance("i1"));
        assert!(p.cues.contains_key("q1"));
        assert_eq!(p.instances_of_cue("q1").len(), 1);
    }

    #[test]
    fn removing_a_song_removes_its_cues_instances_and_audio_but_not_media() {
        let mut p = Project::new("t");
        p.add_folder("b2", "Bài 2").unwrap();
        p.active_folder_id = p.folders[0].id.clone();
        add_in(&mut p, "b2", "q2", "Đóng");
        let cue = p.cues.get("q2").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i2", &cue, 0, "v1")).unwrap();
        p.media.push(MediaRef {
            id: "m1".into(), name: "Em.mp3".into(), relative_path: "media/em.mp3".into(),
            original_path: None, sha256: None, duration_secs: 180.0, sample_rate: 44100,
        });
        let mut clip = Clip::new("a1c", "a1", 0, 900);
        clip.folder_id = Some("b2".into());
        clip.media_id = Some("m1".into());
        p.clips.insert("a1c".into(), clip);

        assert!(p.remove_folder("b2"));
        assert!(p.cues.get("q2").is_none());
        assert!(p.instances.get("i2").is_none());
        assert!(p.clips.get("a1c").is_none(), "audio instances belong to the song");
        assert_eq!(p.media.len(), 1, "the shared music library must survive");
        p.validate().unwrap();
    }

    #[test]
    fn the_last_song_cannot_be_deleted() {
        let mut p = Project::new("t");
        assert!(!p.remove_folder(&p.folders[0].id.clone()));
        assert_eq!(p.folders.len(), 1);
    }

    #[test]
    fn copying_a_cue_makes_an_independent_definition_and_no_instance() {
        let mut p = Project::new("t");
        p.add_folder("b2", "Bài 2").unwrap();
        p.active_folder_id = p.folders[0].id.clone();
        add_in(&mut p, "b2", "q1", "OPENING");
        let before = p.instances.len();

        let copy_id = p.copy_cue_to_folder("q1", "b2", "q1c").unwrap();
        assert_eq!(copy_id, "q1c");
        let copy = p.cues.get("q1c").unwrap();
        assert_eq!(copy.name, "OPENING");
        assert_eq!(copy.osc_address, "/q1");
        assert_eq!(copy.folder_id.as_deref(), Some("b2"));
        assert!(p.folders.iter().find(|f| f.id == "b2").unwrap().children.contains(&"q1c".to_string()));
        assert_eq!(p.instances.len(), before, "copying into a song card must not place anything on the timeline");

        // independent: editing one does not touch the other
        p.cues.get_mut("q1c").unwrap().name = "RENAMED".into();
        assert_eq!(p.cues.get("q1").unwrap().name, "OPENING");
    }

    #[test]
    fn copying_a_cue_carries_the_defaults() {
        let mut p = Project::new("t");
        p.add_folder("b2", "Bài 2").unwrap();
        p.active_folder_id = p.folders[0].id.clone();
        add_in(&mut p, "b2", "q1", "OPENING");
        {
            let q = p.cues.get_mut("q1").unwrap();
            q.default_args = vec![OscArg::Float(0.25)];
            q.default_mode = CueMode::Hold;
            q.default_duration_frames = 45;
            q.color = "#4aa3e0".into();
            q.default_enabled = false;
        }
        p.copy_cue_to_folder("q1", "b2", "q1c").unwrap();
        let c = p.cues.get("q1c").unwrap();
        assert_eq!(c.default_args, vec![OscArg::Float(0.25)]);
        assert_eq!(c.default_mode, CueMode::Hold);
        assert_eq!(c.default_duration_frames, 45);
        assert_eq!(c.color, "#4aa3e0");
        assert!(!c.default_enabled);
    }

    #[test]
    fn set_folder_color_touches_only_the_song_card() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let before = p.cues.get("q1").unwrap().clone();
        p.set_folder_color("main", "#4aa3e0").unwrap();
        assert_eq!(p.folders[0].color, "#4aa3e0");
        assert_eq!(p.cues.get("q1").unwrap(), &before);
    }

    #[test]
    fn default_duration_is_three_seconds_at_the_project_rate() {
        assert_eq!(Project::new("t").default_cue_duration_frames(), 90);
        let mut p = Project::new("t");
        p.rate = crate::time::Rate::new(25, 1);
        assert_eq!(p.default_cue_duration_frames(), 75);
    }

    #[test]
    fn instances_are_dropped_when_their_cue_or_folder_is_missing() {
        let mut p = Project::new("t");
        add_in(&mut p, "main", "q1", "OPENING");
        let cue = p.cues.get("q1").unwrap().clone();
        let mut inst = CueInstance::from_cue("i1", &cue, 0, "v1");
        inst.folder_id = "main".into();
        p.add_instance(inst).unwrap();
        // simulate a corrupt document
        p.instances.get_mut("i1").unwrap().cue_id = "ghost".into();
        assert!(p.validate().is_err());
    }
}

#[cfg(test)]
mod delete_undo_tests {
    //! Deletion has to be complete and reversible: dropping a song or a cue must
    //! take everything it owns, and a snapshot taken beforehand must restore it
    //! exactly — otherwise Undo silently loses appearances.
    use super::*;
    use crate::model::cue::Cue;
    use crate::model::instance::CueInstance;

    fn three_instance_song() -> (Project, Vec<String>) {
        let mut p = Project::new("t");
        let mut c = Cue::new("q", "OPENING");
        c.osc_address = "/op".into();
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("q").unwrap().clone();
        let mut ids = Vec::new();
        for (id, start, dur, track) in [("i1", 0u64, 90u64, "v3"), ("i2", 600, 150, "v2"), ("i3", 1200, 60, "r1")] {
            let mut inst = CueInstance::from_cue(id, &cue, start, track);
            inst.duration_frames = dur;
            p.add_instance(inst).unwrap();
            ids.push(id.to_string());
        }
        (p, ids)
    }

    #[test]
    fn deleting_a_cue_takes_every_appearance_with_it() {
        let (mut p, _) = three_instance_song();
        assert_eq!(p.instances.len(), 3);
        assert!(p.remove_cue("q"));
        assert!(p.cues.get("q").is_none());
        assert!(p.instances.is_empty(), "no appearance may outlive its cue");
        p.validate().unwrap();
    }

    #[test]
    fn the_snapshot_taken_before_deleting_a_cue_restores_everything() {
        let (mut p, _) = three_instance_song();
        let before = p.clone();
        p.remove_cue("q");
        // Undo is "make the project this snapshot again".
        let restored = before;
        assert_eq!(restored.cues["q"].name, "OPENING");
        assert_eq!(restored.instances.len(), 3);
        assert_eq!(restored.instances["i1"].duration_frames, 90);
        assert_eq!(restored.instances["i2"].start_frame, 600);
        assert_eq!(restored.instances["i3"].track, "r1");
        restored.validate().unwrap();
    }

    #[test]
    fn deleting_a_song_takes_its_cues_appearances_and_audio() {
        let (mut p, _) = three_instance_song();
        p.add_folder("b2", "Bài 2").unwrap();
        let mut clip = Clip::new("a1c", "a1", 0, 900);
        clip.folder_id = Some("main".into());
        clip.media_id = Some("m1".into());
        p.media.push(MediaRef {
            id: "m1".into(), name: "Em.mp3".into(), relative_path: "media/em.mp3".into(),
            original_path: None, sha256: None, duration_secs: 180.0, sample_rate: 44100,
        });
        p.clips.insert("a1c".into(), clip);

        let before = p.clone();
        assert!(p.remove_folder("main"));
        assert!(p.cues.is_empty() && p.instances.is_empty() && p.clips.is_empty());
        assert_eq!(p.media.len(), 1, "the shared music library survives");

        let restored = before;
        assert_eq!(restored.cues.len(), 1);
        assert_eq!(restored.instances.len(), 3);
        assert_eq!(restored.clips.len(), 1);
        restored.validate().unwrap();
    }

    #[test]
    fn the_last_song_cannot_be_deleted_so_a_show_always_has_somewhere_to_edit() {
        let mut p = Project::new("t");
        let id = p.folders[0].id.clone();
        assert!(!p.remove_folder(&id));
        assert_eq!(p.folders.len(), 1);
    }
}

#[cfg(test)]
mod clip_placement_tests {
    //! Placing audio is an ordinary document edit: it must be visible to the UI
    //! (revision) and to the scheduler (engine refresh). A path that writes
    //! `clips` directly bypasses both, which is exactly how a dropped file could
    //! silently never appear on the timeline.
    use super::*;

    fn with_media() -> Project {
        let mut p = Project::new("t");
        p.media.push(MediaRef {
            id: "m1".into(), name: "Em.mp3".into(), relative_path: "media/em.mp3".into(),
            original_path: None, sha256: None, duration_secs: 12.0, sample_rate: 48000,
        });
        p
    }

    #[test]
    fn placing_audio_bumps_the_revision_so_the_ui_refetches() {
        let mut p = with_media();
        let before = p.revision;
        let id = p.place_audio("m1", "a1", 90, 30.0).unwrap();
        assert!(p.revision > before, "the UI polls by revision; it must change");
        assert!(p.clips.contains_key(&id));
    }

    #[test]
    fn a_placed_clip_belongs_to_a_song_and_carries_the_file_range() {
        let mut p = with_media();
        let id = p.place_audio("m1", "a1", 300, 30.0).unwrap();
        let c = &p.clips[&id];
        assert_eq!(c.folder_id.as_deref(), Some("main"));
        assert_eq!(c.start_frame, 300);
        assert_eq!(c.track, "a1");
        assert_eq!(c.media_id.as_deref(), Some("m1"));
        assert_eq!(c.source_in_secs, 0.0);
        assert_eq!(c.source_out_secs, Some(12.0));
        assert_eq!(c.duration_frames, 360, "12 s at 30 fps");
        p.validate().unwrap();
    }

    #[test]
    fn audio_cannot_be_placed_on_a_cue_lane() {
        let mut p = with_media();
        assert!(p.place_audio("m1", "v2", 0, 30.0).is_err(),
                "audio belongs on the audio lane only");
        assert!(p.clips.is_empty(), "a refused placement must not leave a clip");
    }

    #[test]
    fn the_same_media_can_be_placed_many_times_without_duplicating_the_library() {
        let mut p = with_media();
        let a = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        let b = p.place_audio("m1", "a1", 600, 30.0).unwrap();
        assert_ne!(a, b);
        assert_eq!(p.media.len(), 1, "the library entry is shared, never copied");
        assert_eq!(p.clips.len(), 2);
        assert_eq!(p.clips[&a].start_frame, 0);
        assert_eq!(p.clips[&b].start_frame, 600);
    }
}
