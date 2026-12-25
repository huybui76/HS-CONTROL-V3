use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::cue::{Cue, CueMode, OscArg};
use super::instance::{is_audio_lane, is_cue_lane, CueInstance};
use super::timeline::{Clip, Folder, TrackKind};
use crate::time::Rate;

/// Current schema version. Bump on any breaking model change and add a migration.
pub const SCHEMA_VERSION: u32 = 8;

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


#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MidiOscBinding {
    key: crate::model::MidiControlKey,
    address: String,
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
    /// Monotonic counter behind generated song ids. `folders.len() + 1` reused an
    /// id after a delete, which would attach the old song's data to a new one.
    #[serde(default)]
    pub next_folder_id: u64,
    #[serde(default)]
    pub media: Vec<MediaRef>,
    #[serde(default)]
    pub osc_outputs: Vec<OscTarget>,
    #[serde(default)]
    pub osc_inputs: Vec<OscInput>,
    /// MIDI input ports the operator armed, plus the record lanes they produced.
    /// Both are empty by default: a show never starts listening to a keyboard on
    /// its own, and a lane only exists once a control has actually been played.
    #[serde(default)]
    pub midi: crate::model::midi_capture::MidiConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    midi_osc_bindings: Vec<MidiOscBinding>,
    #[serde(default)]
    pub midi_lanes: Vec<crate::model::midi_capture::MidiLane>,
    #[serde(default)]
    pub midi_captures: Vec<crate::model::midi_capture::MidiCapture>,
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
            next_folder_id: 0,
            media: Vec::new(),
            osc_outputs: vec![OscTarget::new("out1", "OSC Out 1", "127.0.0.1", 7001)],
            ltc: LtcConfig::default(),
            osc_inputs: vec![OscInput::new("in1", "OSC In 1", 7000)],
            midi: crate::model::midi_capture::MidiConfig::default(),
            midi_osc_bindings: Vec::new(),
            midi_lanes: Vec::new(),
            midi_captures: Vec::new(),
            unknown: BTreeMap::new(),
        }
    }

    pub fn song_locked(&self, id: &str) -> bool {
        self.folders.iter().any(|f| f.edit_locked && f.id == id)
    }

    pub fn cue_locked(&self, id: &str) -> bool {
        self.cues.get(id).and_then(|c| c.folder_id.as_deref()).is_some_and(|song| self.song_locked(song))
    }

    /// Compare just protected song contents. Selection, transport and changes to
    /// unrelated songs remain available, even when a different song is locked.
    pub fn preserves_locks(&self, before: &Self) -> bool {
        let locked: std::collections::HashSet<_> = before.folders.iter()
            .filter(|f| f.edit_locked).map(|f| f.id.as_str()).collect();
        if locked.is_empty() { return true; }
        for old in before.folders.iter().filter(|f| f.edit_locked) {
            let Some(new) = self.folders.iter().find(|f| f.id == old.id) else { return false };
            let mut normalized = old.clone();
            normalized.offset_frames = new.offset_frames;
            if new != &normalized || old.timecode_offset(before.offset_frames) != new.timecode_offset(self.offset_frames) {
                return false;
            }
        }
        let protected = |id: Option<&str>| id.is_some_and(|id| locked.contains(id));
        let cue = |entry: &(&String,&Cue)| protected(entry.1.folder_id.as_deref());
        let item = |entry: &(&String,&CueInstance)| locked.contains(entry.1.folder_id.as_str());
        let clip = |entry: &(&String,&Clip)| protected(entry.1.folder_id.as_deref().or(Some(&before.active_folder_id)));
        self.cues.iter().filter(cue).eq(before.cues.iter().filter(cue))
            && self.instances.iter().filter(item).eq(before.instances.iter().filter(item))
            && self.clips.iter().filter(clip).eq(before.clips.iter().filter(clip))
    }


    pub fn active_folder(&self) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == self.active_folder_id)
    }

    pub fn song_offset(&self, id: &str) -> u64 {
        self.folders.iter().find(|folder| folder.id == id)
            .map_or(self.offset_frames, |folder| folder.timecode_offset(self.offset_frames))
    }

    /// Create a new folder ("Bài") and make it active.
    ///
    /// A song always starts with the reference lane layout. `add_folder` used to
    /// leave `tracks` empty; the timeline then drew the five fallback lanes while
    /// the model had none, so the first +V replaced the fallback with a single
    /// lane and every default lane appeared to vanish.
    pub fn add_folder(&mut self, id: &str, name: &str) -> Result<(), ProjectError> {
        if self.folders.iter().any(|f| f.id == id) {
            return Err(ProjectError::DuplicateFolder(id.to_string()));
        }
        let mut f = Folder::new(id, name).with_default_tracks();
        f.children.clear();
        self.folders.push(f);
        self.active_folder_id = id.to_string();
        self.revision += 1;
        Ok(())
    }

    /// A display name that is not used by another song in this project.
    ///
    /// Names are labels, not keys: two songs may legitimately be called the same
    /// thing, and the second one is shown with ` (2)`, ` (3)`, … The suffix is
    /// chosen against the *whole* project so reload cannot produce a collision.
    pub fn unique_folder_name(&self, base: &str) -> String {
        let base = base.trim();
        let base = if base.is_empty() { "Bài" } else { base };
        let taken = |n: &str| self.folders.iter().any(|f| f.name == n);
        if !taken(base) { return base.to_string(); }
        let mut i = 2u32;
        loop {
            let candidate = format!("{base} ({i})");
            if !taken(&candidate) { return candidate; }
            i += 1;
        }
    }

    /// Create a song with a fresh id, a unique display name and the default lanes.
    ///
    /// Used by the UI so that "Bài 2" can exist twice: the id is monotonic and the
    /// name gets a suffix. Returns the id, which is the identity everywhere else.
    pub fn create_folder(&mut self, base_name: &str) -> Result<String, ProjectError> {
        // A document written before the counter existed rebuilds it from the ids
        // it already has, so the first new song cannot reuse one of them.
        if self.next_folder_id == 0 {
            self.next_folder_id = self.folders.iter()
                .filter_map(|f| f.id.strip_prefix("folder-")?.parse::<u64>().ok())
                .max()
                .unwrap_or(0);
        }
        let id = loop {
            self.next_folder_id += 1;
            let candidate = format!("folder-{}", self.next_folder_id);
            if !self.folders.iter().any(|f| f.id == candidate) {
                break candidate;
            }
        };
        let name = self.unique_folder_name(base_name);
        // Build the folder directly: `add_folder` must not reset the counter.
        self.add_folder(&id, &name)?;
        Ok(id)
    }

    /// Give every folder that has no lanes the reference layout.
    ///
    /// Loaded documents can be missing lanes (they were written while
    /// `add_folder` forgot them). The timeline's fallback would draw lanes the
    /// model does not have, so normalise on load rather than let the two disagree.
    /// Strip the control name older builds wrote into a record lane's header.
    ///
    /// A lane header is its row id ("R3"); the control belongs to the cue. Shows
    /// saved by an earlier build carry "R3 E0", which reads as noise next to the
    /// block that already names the key.
    pub fn normalise_record_lane_names(&mut self) -> bool {
        let mut changed = false;
        for f in &mut self.folders {
            for t in &mut f.tracks {
                if t.kind == crate::model::TrackKind::Record && !t.name.starts_with("FX · ") && t.name.trim() != t.id.to_uppercase() {
                    let want = t.id.to_uppercase();
                    if t.name != want { t.name = want; changed = true; }
                }
            }
        }
        changed
    }

    pub fn ensure_default_lanes(&mut self) -> bool {
        let template = Folder::new("_", "_").with_default_tracks().tracks;
        let mut changed = false;
        for f in &mut self.folders {
            if f.tracks.is_empty() {
                f.tracks = template.clone();
                changed = true;
            }
        }
        if changed { self.revision += 1; }
        changed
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

    // ---- lanes -----------------------------------------------------------

    /// Remove a lane and every item that lives on it, scoped to one song.
    ///
    /// Lane ids are per song (`v1` in song A is a different lane from `v1` in
    /// song B), so the deletion must name its song. The old version removed the
    /// id from every folder and every clip table at once, which silently deleted
    /// another song's lane and its audio.
    ///
    /// Cue *definitions* stay in the sidebar (they are the operator's cue list,
    /// not the timeline) and the shared music library is untouched, so anything
    /// can be dragged back later. A locked lane is refused: its contents are
    /// explicitly protected.
    pub fn remove_lane_in(&mut self, song: &str, lane: &str) -> bool {
        let Some(f) = self.folders.iter_mut().find(|f| f.id == song) else { return false };
        if f.is_lane_locked(lane) { return false; }
        if !f.remove_lane(lane) { return false; }
        // A MIDI cue whose row disappeared must forget it, or the next press writes
        // a block onto a lane that no longer exists. The spec's rule is explicit:
        // no instances left means `midi_track` becomes None and the next press
        // recreates the row.
        for c in self.cues.values_mut() {
            if c.folder_id.as_deref() == Some(song)
                && c.midi_track.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(lane))
            {
                c.midi_track = None;
            }
        }
        let song = song.to_string();
        self.instances.retain(|_, i| {
            if !i.track.eq_ignore_ascii_case(lane) { return true; }
            i.folder_id != song
        });
        self.clips.retain(|_, c| {
            if !c.track.eq_ignore_ascii_case(lane) { return true; }
            c.folder_id.as_deref().unwrap_or(&song) != song
        });
        self.revision += 1;
        true
    }

    /// IDs and display names, in timeline order. Include hidden/disabled blocks
    /// and legacy clips with no folder, just as the timeline does.
    pub fn empty_lanes(&self, song: &str) -> Vec<(String, String)> {
        let Some(folder) = self.folders.iter().find(|f| f.id == song) else { return vec![] };
        let defaults = Folder::new("_", "_").with_default_tracks();
        let protected: std::collections::HashSet<_> = defaults.tracks.iter().map(|t| t.id.as_str())
            .chain(self.instances.values().filter(|i| i.folder_id == song).map(|i| i.track.as_str()))
            .chain(self.clips.values().filter(|c| c.folder_id.as_deref().unwrap_or(song) == song)
                .map(|c| c.track.as_str()))
            .chain(self.midi_lanes.iter().filter(|l| l.folder_id == song).map(|l| l.track.as_str()))
            .map(str::to_ascii_lowercase).collect();
        folder.tracks.iter().filter(|t| !t.locked && !protected.contains(&t.id.to_ascii_lowercase()))
            .take(folder.tracks.len().saturating_sub(1))
            .map(|t| (t.id.clone(), t.name.clone())).collect()
    }

    /// Recheck under the project lock. A new recording or a song switch while
    /// the dialog is open must invalidate the whole operation.
    pub fn clean_empty_lanes(&mut self, song: &str, confirmed: &[(String,String)]) -> Result<(), String> {
        if song != self.active_folder_id || confirmed.is_empty() || self.empty_lanes(song) != confirmed {
            return Err("Bài hoặc danh sách lane đã thay đổi. Hãy mở lại Dọn lane.".into());
        }
        let ids: std::collections::HashSet<_> = confirmed.iter().map(|(id,_)| id.to_ascii_lowercase()).collect();
        let folder = self.folders.iter_mut().find(|f| f.id == song).ok_or("Không tìm thấy bài")?;
        folder.tracks.retain(|t| !ids.contains(&t.id.to_ascii_lowercase()));
        // Clear only the old row assignment. Keep the binding and cue intact.
        for c in self.cues.values_mut().filter(|c| c.folder_id.as_deref() == Some(song)) {
            if c.midi_track.as_ref().is_some_and(|id| ids.contains(&id.to_ascii_lowercase())) {
                c.midi_track = None;
            }
        }
        self.revision += 1;
        Ok(())
    }

    /// Remove a lane from the active song.
    pub fn remove_lane(&mut self, lane: &str) -> bool {
        let song = self.active_folder_id.clone();
        self.remove_lane_in(&song, lane)
    }

    /// Lock or unlock one lane of one song.
    ///
    /// Lane ids repeat across songs: `v1` exists in every song and is a
    /// *different* lane in each. Locking by id alone used to lock `v1` in every
    /// song at once, which made an unrelated song read-only.
    pub fn set_lane_locked_in(&mut self, song: &str, lane: &str, locked: bool) -> bool {
        let Some(f) = self.folders.iter_mut().find(|f| f.id == song) else { return false };
        let ok = f.set_lane_locked(lane, locked);
        if ok { self.revision += 1; }
        ok
    }

    /// Lock or unlock a lane of the active song.
    pub fn set_lane_locked(&mut self, lane: &str, locked: bool) -> bool {
        let song = self.active_folder_id.clone();
        self.set_lane_locked_in(&song, lane, locked)
    }

    pub fn lane_locked_in(&self, song: &str, lane: &str) -> bool {
        self.folders.iter().find(|f| f.id == song)
            .map(|f| f.edit_locked || f.is_lane_locked(lane))
            .unwrap_or(false)
    }

    /// Lock state of a lane in the active song.
    pub fn lane_locked(&self, lane: &str) -> bool {
        self.lane_locked_in(&self.active_folder_id, lane)
    }

    // ---- MIDI capture ------------------------------------------------------

    /// Find the record lane for a control, creating it the first time it is seen.
    ///
    /// One lane per distinct control, which is the operator's rule: a key, fader
    /// or knob gets a lane of its own, and pressing the same key again reuses it.
    /// The lane is appended to the song's lane list as a real `r{N}` track so the
    /// timeline draws it like any other lane and the operator can lock it.
    pub fn midi_lane_for(
        &mut self,
        song: &str,
        key: &crate::model::midi_capture::MidiControlKey,
    ) -> Result<String, ProjectError> {
        if let Some(l) = self.midi_lanes.iter().find(|l| l.folder_id == song && &l.key == key) {
            return Ok(l.id.clone());
        }
        let next = self.midi_lanes.iter().filter(|l| l.folder_id == song).count() + 1;
        let id = format!("ml-{song}-{next}");
        let lane_id = {
            let folder = self.folders.iter_mut().find(|f| f.id == song)
                .ok_or_else(|| ProjectError::UnknownFolder(song.to_string()))?;
            folder.add_lane(crate::model::TrackKind::Record)
                .map_err(|e| ProjectError::Invalid(e))?
        };
        let mut lane = crate::model::midi_capture::MidiLane {
            id: id.clone(),
            folder_id: song.to_string(),
            track: lane_id.clone(),
            key: key.clone(),
        };
        // The lane header is the control, not "R4": an operator looking at the
        // timeline needs to know which key a block belongs to.
        if let Some(f) = self.folders.iter_mut().find(|f| f.id == song) {
            if let Some(t) = f.tracks.iter_mut().find(|t| t.id == lane_id) {
                t.name = format!("{} {}", lane_id.to_uppercase(), key.short());
            }
        }
        lane.id = id.clone();
        self.midi_lanes.push(lane);
        Ok(id)
    }

    /// Append one recorded gesture. The caller has already resolved the lane.
    pub fn add_midi_capture(&mut self, cap: crate::model::midi_capture::MidiCapture) {
        self.midi_captures.push(cap);
    }

    /// The document with the MIDI **performance layer** removed.
    ///
    /// Recorded cues, recorded blocks and the rows they own are performance data:
    /// undo must never delete or resurrect them. The snapshot machinery stores this
    /// view, and [`Project::absorb_performance`] merges the live layer back after a
    /// restore.
    ///
    /// A row that also carries a hand-placed block is *not* removed: the operator
    /// put something there on purpose, and dropping the row would delete it.
    pub fn performance_view(&self) -> Project {
        let mut view = self.clone();
        view.midi_osc_bindings.clear();
        let perf_cues: Vec<String> = view.cues.values()
            .filter(|c| c.is_performance())
            .map(|c| c.id.clone())
            .collect();
        if perf_cues.is_empty() { return view; }
        let perf_tracks: Vec<String> = view.cues.values()
            .filter_map(|c| c.midi_track.clone())
            .collect();
        for id in &perf_cues {
            view.cues.remove(id);
        }
        for f in &mut view.folders {
            f.children.retain(|c| !perf_cues.iter().any(|p| p == c));
            f.tracks.retain(|t| {
                if !perf_tracks.iter().any(|p| p.eq_ignore_ascii_case(&t.id)) { return true; }
                // Keep it if a non-recorded block lives on it.
                view.instances.values().any(|i| {
                    !i.recorded && i.folder_id == f.id && i.track.eq_ignore_ascii_case(&t.id)
                })
            });
        }
        // A block of a performance cue is part of the performance layer too: the
        // cue itself is stripped here, so leaving its hand-placed block behind
        // restored an instance pointing at a cue that no longer existed.
        view.instances.retain(|_, i| {
            !i.recorded && !perf_cues.iter().any(|p| p == &i.cue_id)
        });
        view
    }

    /// Merge a live performance layer into `self`.
    ///
    /// Used after undo/redo: the snapshot is a structural document, so every
    /// recorded cue, its row and its blocks have to be carried across from the
    /// live document. Missing pieces are inserted; nothing else is touched.
    pub fn absorb_performance(&mut self, live: &Project) {
        let mut changed = self.midi_osc_bindings != live.midi_osc_bindings;
        self.midi_osc_bindings.clone_from(&live.midi_osc_bindings);
        for cue in live.cues.values().filter(|c| c.is_performance()) {
            if !self.cues.contains_key(&cue.id) {
                self.cues.insert(cue.id.clone(), cue.clone());
                changed = true;
            }
            if let (Some(song), Some(track)) = (cue.folder_id.clone(), cue.midi_track.clone()) {
                if let Some(f) = self.folders.iter_mut().find(|f| f.id == song) {
                    if !f.children.iter().any(|c| c == &cue.id) {
                        f.children.push(cue.id.clone());
                    }
                    if !f.tracks.iter().any(|t| t.id.eq_ignore_ascii_case(&track)) {
                        if let Some(src) = live.folders.iter()
                            .find(|lf| lf.id == song)
                            .and_then(|lf| lf.tracks.iter().find(|t| t.id.eq_ignore_ascii_case(&track)))
                        {
                            f.tracks.push(src.clone());
                        }
                    }
                }
            }
        }
        for inst in live.instances.values() {
            let perf_cue = live.cues.get(&inst.cue_id).map(|c| c.is_performance()).unwrap_or(false);
            if !(inst.recorded || perf_cue) { continue; }
            if self.cues.contains_key(&inst.cue_id) {
                if self.instances.get(&inst.id) != Some(inst) {
                    self.instances.insert(inst.id.clone(), inst.clone());
                    changed = true;
                }
            }
        }
        self.sync_midi_osc_addresses();
        if changed { self.revision += 1; }
    }

    /// The record row a control should use, creating it if the song has no free one.
    ///
    /// The operator's rule is one row per control. The default document already
    /// reserves an empty `R1`, so the first control adopts it instead of appending
    /// an `R2` below an empty row; later controls get fresh rows in creation order.
    /// The row's header is renamed after the control so the timeline says which key
    /// a block belongs to.
    /// The record row a cue that has no control should use.
    ///
    /// A cue created from an inbound `connect` has no key, so it cannot use
    /// `midi_row_for`: that function is about controls. It still records blocks,
    /// and those blocks belong on a record lane, so this claims a free one (or
    /// appends a new row) exactly the way a keyed cue does.
    /// The record row a **specific cue** records on, allocating one if it has none.
    ///
    /// Per cue, not per control: one key may drive several addresses, and each of
    /// those cues needs its own row. Resolving by control would hand every cue of
    /// that key the same row, which is how three faders' blocks collapsed onto one
    /// lane.
    pub fn ensure_row_for_cue(&mut self, cue_id: &str) -> Result<String, ProjectError> {
        let song = match self.cues.get(cue_id) {
            Some(c) => c.folder_id.clone().unwrap_or_default(),
            None => return Err(ProjectError::UnknownFolder(cue_id.to_string())),
        };
        let existing = self.cues.get(cue_id).and_then(|c| c.midi_track.clone());
        if let Some(t) = existing {
            if !t.is_empty()
                && self.folders.iter().any(|f| f.id == song && f.tracks.iter().any(|x| x.id == t))
            {
                return Ok(t);
            }
        }
        let track = self.claim_free_record_row(&song)?;
        if let Some(c) = self.cues.get_mut(cue_id) { c.midi_track = Some(track.clone()); }
        self.revision += 1;
        Ok(track)
    }

    /// A free record row in this song, appending one when every row is spoken for.
    fn claim_free_record_row(&mut self, song: &str) -> Result<String, ProjectError> {
        let owned: Vec<String> = self.cues.values()
            .filter(|c| c.folder_id.as_deref() == Some(song))
            .filter_map(|c| c.midi_track.clone())
            .collect();
        let free = self.folders.iter().find(|f| f.id == song).and_then(|f| {
            f.tracks.iter()
                .find(|t| t.kind == crate::model::TrackKind::Record
                    && !owned.iter().any(|o| o.eq_ignore_ascii_case(&t.id))
                    && !self.instances.values().any(|i| i.folder_id == song && i.track.eq_ignore_ascii_case(&t.id)))
                .map(|t| t.id.clone())
        });
        let track = match free {
            Some(t) => t,
            None => self.folders.iter_mut().find(|f| f.id == song)
                .ok_or_else(|| ProjectError::UnknownFolder(song.to_string()))?
                .add_lane(crate::model::TrackKind::Record)
                .map_err(ProjectError::Invalid)?,
        };
        self.revision += 1;
        Ok(track)
    }

    pub fn record_row_for(
        &mut self,
        song: &str,
        key: Option<&crate::model::midi_capture::MidiControlKey>,
    ) -> Result<String, ProjectError> {
        if let Some(key) = key { return self.midi_row_for(song, key); }
        let owned: Vec<String> = self.cues.values()
            .filter(|c| c.folder_id.as_deref() == Some(song))
            .filter_map(|c| c.midi_track.clone())
            .collect();
        let free = self.folders.iter().find(|f| f.id == song).and_then(|f| {
            f.tracks.iter()
                .find(|t| t.kind == crate::model::TrackKind::Record
                    && !owned.iter().any(|o| o.eq_ignore_ascii_case(&t.id))
                    && !self.instances.values().any(|i| i.folder_id == song && i.track.eq_ignore_ascii_case(&t.id)))
                .map(|t| t.id.clone())
        });
        let track = match free {
            Some(t) => t,
            None => self.folders.iter_mut().find(|f| f.id == song)
                .ok_or_else(|| ProjectError::UnknownFolder(song.to_string()))?
                .add_lane(crate::model::TrackKind::Record)
                .map_err(ProjectError::Invalid)?,
        };
        self.revision += 1;
        Ok(track)
    }

    pub fn midi_row_for(&mut self, song: &str, key: &crate::model::midi_capture::MidiControlKey) -> Result<String, ProjectError> {
        // A cue already owning a row keeps it.
        if let Some(c) = self.cues.values().find(|c| {
            c.folder_id.as_deref() == Some(song) && c.midi_key.as_ref() == Some(key)
        }) {
            if let Some(t) = c.midi_track.clone() {
                if self.folders.iter().any(|f| f.id == song && f.tracks.iter().any(|x| x.id == t)) {
                    return Ok(t);
                }
            }
        }
        // Only this song's cues and blocks claim its rows. Without the folder
        // filter a lane id like "r1" looks taken by another song's cue, so the
        // second song created by the operator could reuse a row that already had
        // blocks on it and new takes landed on top of old ones.
        let owned: Vec<String> = self.cues.values()
            .filter(|c| c.folder_id.as_deref() == Some(song))
            .filter_map(|c| c.midi_track.clone())
            .collect();
        let free = self.folders.iter().find(|f| f.id == song).and_then(|f| {
            f.tracks.iter()
                .find(|t| t.kind == crate::model::TrackKind::Record
                    && !owned.iter().any(|o| o.eq_ignore_ascii_case(&t.id))
                    && !self.instances.values().any(|i| i.folder_id == song && i.track.eq_ignore_ascii_case(&t.id)))
                .map(|t| t.id.clone())
        });
        let track = match free {
            Some(t) => t,
            None => self.folders.iter_mut().find(|f| f.id == song)
                .ok_or_else(|| ProjectError::UnknownFolder(song.to_string()))?
                .add_lane(crate::model::TrackKind::Record)
                .map_err(ProjectError::Invalid)?,
        };
        // The lane header is the row id alone ("R3"). The control that owns the
        // row is named on its cue and drawn inside the blocks, so repeating it in
        // the header only made the header longer than the row is wide.
        let _ = key;
        self.revision += 1;
        Ok(track)
    }

    /// The cue that already answers to `address`, whatever created it.
    ///
    /// When Resolume reports a clip being connected and that clip was already
    /// taught to a key, the block that lands on the timeline belongs to *that*
    /// cue: the operator pressed a clip, not a key, but it is the same clip and
    /// the same take. Creating a second cue for it would split one clip's history
    /// across two rows and leave the key's lane empty.
    pub fn cue_for_address(&self, address: &str) -> Option<&crate::model::Cue> {
        let address = address.trim();
        if address.is_empty() { return None; }
        self.cues.values().find(|c| c.osc_address.trim() == address)
    }

    /// The cue in one song that answers to `address`.
    ///
    /// Several songs may each hold a cue for the same clip: a bind belongs to the
    /// show, but the *cue* belongs to a song, and pressing a clip while Bài 2 is
    /// open must land on Bài 2's cue rather than reach back into Bài 1.
    pub fn cue_for_address_in(&self, song: &str, address: &str) -> Option<&crate::model::Cue> {
        let address = address.trim();
        if address.is_empty() { return None; }
        self.cues.values().find(|c| {
            c.folder_id.as_deref() == Some(song) && c.osc_address.trim() == address
        })
    }

    /// Every cue in one song driven by the same control.
    ///
    /// One key may be mapped to several controls in Resolume — a single CC moving
    /// three layers' opacity — and the operator's rule is one cue per address, all
    /// sharing the key. A press therefore records on every cue of that key, which
    /// is why this returns a list rather than an `Option`.
    pub fn cues_of_key_in(&self, song: &str, key: &crate::model::midi_capture::MidiControlKey)
        -> Vec<&crate::model::Cue>
    {
        self.cues.values()
            .filter(|c| c.folder_id.as_deref() == Some(song) && c.midi_key.as_ref() == Some(key))
            .collect()
    }

    /// The show-wide target of a control. Lane ownership is keyed separately.
    pub fn midi_osc_address(&self, key: &crate::model::MidiControlKey) -> Option<&str> {
        self.midi_osc_bindings.iter().find(|binding| &binding.key == key)
            .map(|binding| binding.address.as_str())
    }

    /// Update the binding and the cue addresses consumed by playback and the UI.
    /// Returns every affected cue so callers can update learned metadata too.
    pub fn set_cue_osc_address(&mut self, id: &str, address: &str) -> Result<Vec<String>, ProjectError> {
        if self.cue_locked(id) { return Err(ProjectError::Invalid("Bài đang khóa".into())); }
        let address = address.trim();
        if !address.is_empty() && !address.starts_with('/') {
            return Err(ProjectError::Invalid(format!("OSC address must start with '/': {address:?}")));
        }
        let key = self.cues.get(id).ok_or_else(|| ProjectError::Invalid(format!("no cue {id}")))?
            .midi_key.clone();
        if let Some(key) = &key {
            self.midi_osc_bindings.retain(|binding| &binding.key != key);
            if !address.is_empty() {
                self.midi_osc_bindings.push(MidiOscBinding { key: key.clone(), address: address.to_owned() });
                self.midi_osc_bindings.sort_by(|a, b| a.key.cmp(&b.key));
            }
        }
        let mut changed = Vec::new();
        for cue in self.cues.values_mut() {
            if self.folders.iter().any(|f| f.edit_locked && cue.folder_id.as_ref() == Some(&f.id)) { continue; }
            if cue.id == id || key.as_ref().is_some_and(|key| cue.midi_key.as_ref() == Some(key)) {
                if cue.osc_address != address {
                    use crate::model::cue::{CueMode, ModeSource};
                    if matches!(cue.mode_source, ModeSource::Resolume | ModeSource::ResolumeLive | ModeSource::MidiLearn) {
                        cue.default_mode = CueMode::Trigger;
                        cue.mode_source = ModeSource::Default;
                        cue.mode_observation = None;
                    }
                    cue.rename_after_clip(address);
                    cue.osc_address = address.to_owned();
                }
                changed.push(cue.id.clone());
            }
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(changed)
    }

    /// Earlier shows stored the address only on each cue. Prefer the first
    /// song in document order, then the first bound cue ID in that song.
    pub(crate) fn load_midi_osc_bindings(&mut self, legacy: bool) {
        if legacy {
            let mut cues: Vec<_> = self.cues.values()
                .filter(|cue| cue.midi_key.is_some() && !cue.osc_address.trim().is_empty())
                .collect();
            let order = |cue: &crate::model::Cue| self.folders.iter()
                .position(|song| Some(song.id.as_str()) == cue.folder_id.as_deref())
                .unwrap_or(usize::MAX);
            cues.sort_by(|a, b| order(a).cmp(&order(b)).then(a.id.cmp(&b.id)));
            let mut bindings = BTreeMap::new();
            for cue in cues {
                if let Some(key) = &cue.midi_key {
                    bindings.entry(key.clone()).or_insert_with(|| cue.osc_address.trim().to_owned());
                }
            }
            self.midi_osc_bindings = bindings.into_iter()
                .map(|(key, address)| MidiOscBinding { key, address }).collect();
        }
        self.sync_midi_osc_addresses();
    }

    fn sync_midi_osc_addresses(&mut self) {
        for cue in self.cues.values_mut() {
            if self.folders.iter().any(|f| f.edit_locked && cue.folder_id.as_ref() == Some(&f.id)) { continue; }
            if let Some(binding) = self.midi_osc_bindings.iter()
                .find(|binding| cue.midi_key.as_ref() == Some(&binding.key))
            {
                cue.osc_address.clone_from(&binding.address);
            }
        }
    }

    /// The cue that owns a control anywhere in the show, if any.
    ///
    /// One key drives one clip for the whole show: a second song reusing the same
    /// key must reuse the binding, not teach a different clip to the same key.
    pub fn cue_for_key_anywhere(
        &self,
        key: &crate::model::midi_capture::MidiControlKey,
    ) -> Option<&crate::model::Cue> {
        self.cues.values().find(|c| {
            c.midi_key.as_ref() == Some(key) && !c.osc_address.trim().is_empty()
        })
    }

    /// The cue recorded for one control in one song, if any.
    pub fn midi_cue_in(&self, song: &str, key: &crate::model::midi_capture::MidiControlKey) -> Option<&crate::model::Cue> {
        self.cues.values().find(|c| {
            c.folder_id.as_deref() == Some(song) && c.midi_key.as_ref() == Some(key)
        })
    }

    /// Delete the stand-alone cue that inbound-connect auto-creation made for
    /// `address`, once that address turns out to belong to a keyed cue.
    ///
    /// `cue_for_inbound_connect` runs on every echo and has no idea a key is being
    /// taught, so a clip heard while learning produces both the keyed cue and an
    /// auto cue. When the bind lands, the auto cue is a duplicate of the keyed one:
    /// same address, no key, no row. It is removed here, along with its appearances
    /// and its place in the song's list, unless it is also the target of anything
    /// else (which it cannot be, since addresses are unique per cue).
    pub fn drop_auto_cue_for_address(&mut self, keep_cue_id: &str, address: &str) -> Option<String> {
        let address = address.trim();
        // A stand-alone parameter cue may own real takes. Clip auto-discovery
        // duplicates are disposable; parameter recordings are not.
        if crate::osc_in::ResolumeOpacity::from_address(address).is_some()
            || crate::resolume_shortcuts::EffectControl::from_address(address).is_some()
        { return None; }
        let song = self.cues.get(keep_cue_id)?.folder_id.as_deref();
        // `auto_created` is the discriminator, and it is exact: a cue this app made
        // for an echo is a recording cue, while anything the operator placed on a V
        // lane was made by hand and is never flagged. Their cue may legitimately
        // share the address, so it is left where they put it.
        let doomed = self.cues.values().find(|c| {
            c.id != keep_cue_id && c.folder_id.as_deref() == song && c.auto_created && c.midi_key.is_none()
                && c.osc_address.trim() == address
        }).map(|c| c.id.clone())?;
        self.cues.remove(&doomed);
        self.instances.retain(|_, i| i.cue_id != doomed);
        for f in self.folders.iter_mut() { f.children.retain(|c| c != &doomed); }
        self.revision += 1;
        Some(doomed)
    }

    /// The cue for `key` in `song` that still needs an address, if any.
    ///
    /// This is the rule that stops a re-press from remapping a cue: a press only
    /// arms learning when the control's cue has no address yet, and a cue gains an
    /// address exactly once (or when the operator clears it with "Bỏ gán"). Without
    /// the emptiness test, pressing a working key would put it back into learning
    /// and let the next clip the operator happens to click steal the binding.
    pub fn cue_needing_learn(
        &self,
        song: &str,
        key: &crate::model::midi_capture::MidiControlKey,
    ) -> Option<&crate::model::Cue> {
        self.cues.values().find(|c| {
            c.folder_id.as_deref() == Some(song)
                && c.midi_key.as_ref() == Some(key)
                && c.osc_address.trim().is_empty()
        })
    }

    /// The cue that already speaks for an inbound `connect` address, or a new one.
    ///
    /// The operator's rule: the first time Resolume reports a clip or column being
    /// connected, a real cue appears in the song's list — colour bar, icon, name,
    /// address underneath — and later echoes of the same address reuse it. Two keys
    /// may share one address without being merged, so the search covers *every* cue
    /// and a second inbound message never adds a duplicate row.
    ///
    /// Fader samples are handled by the recorder while REC is armed.
    pub fn cue_for_inbound_connect(
        &mut self,
        song: &str,
        address: &str,
        name: Option<&str>,
    ) -> Option<String> {
        if self.song_locked(song) { return None; }
        let address = address.trim();
        let is_clip = address.starts_with('/') && address.ends_with("/connect")
            && clip_position_label(address).is_some();
        let is_command = is_command_address(address);
        if !is_clip && !is_command { return None; }
        if let Some(c) = self.cue_for_address_in(song, address) {
            return Some(c.id.clone());
        }
        // The name is the clip's position in Resolume's own vocabulary. A clip
        // name from the .avc file is metadata for the Inspector, not the label on
        // the cue list: two clips can share a file name, and a lane full of film
        // titles is unreadable on stage.
        let _ = name;
        let label = command_address_label(address)
            .unwrap_or_else(|| name_from_address(address));
        self.add_inbound_osc_cue(song, address, label, CueMode::Trigger, vec![OscArg::Int(1)])
    }

    pub fn cue_for_inbound_opacity(&mut self, song: &str, address: &str, value: u16) -> Option<String> {
        if self.song_locked(song) { return None; }
        let target = crate::osc_in::ResolumeOpacity::from_address(address)?;
        if let Some(cue) = self.cue_for_address_in(song, address) {
            return Some(cue.id.clone());
        }
        self.add_inbound_osc_cue(song, address.trim(), target.label(), CueMode::Float,
            vec![OscArg::Float(f32::from(value) / 1000.0)])
    }

    pub fn cue_for_inbound_effect_button(&mut self, song: &str, address: &str, args: &[OscArg]) -> Option<String> {
        if self.song_locked(song) { return None; }
        if let Some(cue) = self.cue_for_address_in(song, address) {
            return Some(cue.id.clone());
        }
        let target = crate::resolume_shortcuts::EffectControl::from_address(address)?;
        self.add_inbound_osc_cue(song, address.trim(), target.label(), CueMode::Trigger, args.to_vec())
    }

    fn add_inbound_osc_cue(
        &mut self, song: &str, address: &str, label: String, mode: CueMode, args: Vec<OscArg>,
    ) -> Option<String> {
        let mut n = self.cues.len() + 1;
        let id = loop {
            let candidate = format!("osc-cue-{n}");
            if !self.cues.contains_key(&candidate) { break candidate; }
            n += 1;
        };
        const PALETTE: [&str; 6] = ["#46f0b0", "#e0492f", "#e07b2f", "#3fbf6a", "#4aa3e0", "#b06fe0"];
        let mut cue = crate::model::Cue::new(id.clone(), label);
        cue.osc_address = address.to_string();
        cue.auto_created = true;
        cue.default_mode = mode;
        cue.default_args = args;
        cue.default_duration_frames = self.rate.nominal().max(1) as u64;
        cue.color = PALETTE[self.cues.len() % PALETTE.len()].to_string();
        self.add_cue_to_folder(cue, song).ok()?;
        Some(id)
    }

    /// Convert legacy `midi_captures` into real cues and recorded instances.
    ///
    /// Runs once, on load of a document written before captures became cues. The
    /// old tables are left in the type system so an older build can still read the
    /// file, but this project stops writing them and clears its own copy, so a
    /// second run is a no-op.
    ///
    /// One cue per lane (the operator's rule: one control, one row), one recorded
    /// instance per capture on that lane's track. A capture whose lane is missing
    /// is skipped rather than guessed at: there is nowhere to draw it.
    pub fn migrate_midi_captures(&mut self) {
        if self.midi_captures.is_empty() { return; }
        let captures = std::mem::take(&mut self.midi_captures);
        let lanes = self.midi_lanes.clone();
        // lane id -> cue id created for it
        let mut cue_for_lane: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut added = 0u64;

        for cap in captures {
            let Some(lane) = lanes.iter().find(|l| l.id == cap.lane_id) else { continue };
            let cue_id = match cue_for_lane.get(&lane.id) {
                Some(id) => id.clone(),
                None => {
                    added += 1;
                    let mut id = format!("midi-cue-{}-{added}", lane.id);
                    while self.cues.contains_key(&id) { added += 1; id = format!("midi-cue-{}-{added}", lane.id); }
                    let mut cue = crate::model::Cue::new(id.clone(), lane.key.cue_name());
                    cue.folder_id = Some(lane.folder_id.clone());
                    cue.default_duration_frames = self.rate.nominal().max(1) as u64;
                    cue.default_mode = if lane.key.kind == crate::model::MidiControlKind::ControlChange {
                        crate::model::CueMode::Float
                    } else {
                        crate::model::CueMode::Trigger
                    };
                    cue.midi_key = Some(lane.key.clone());
                    cue.midi_track = Some(lane.track.clone());
                    self.cues.insert(id.clone(), cue);
                    if let Some(f) = self.folders.iter_mut().find(|f| f.id == lane.folder_id) {
                        f.children.push(id.clone());
                    }
                    cue_for_lane.insert(lane.id.clone(), id.clone());
                    id
                }
            };
            let cue = match self.cues.get(&cue_id) { Some(c) => c.clone(), None => continue };
            let mut inst = crate::model::CueInstance::from_cue(
                format!("midi-inst-{}-{}", cap.id, added), &cue, cap.start_frame, &lane.track);
            inst.duration_frames = cap.duration_frames.max(1);
            inst.recorded = true;
            if lane.key.kind == crate::model::MidiControlKind::ControlChange {
                inst.envelope = vec![
                    crate::model::EnvPoint::clamped(0, milli_of(cap.value_start)),
                    crate::model::EnvPoint::clamped(inst.duration_frames, milli_of(cap.value_end)),
                ];
            }
            self.instances.insert(inst.id.clone(), inst);
        }
        self.midi_captures.clear();
        if added > 0 { self.revision += 1; }
    }

    /// The capture lane ids of a song, in creation order.
    pub fn midi_lane_ids(&self, song: &str) -> Vec<String> {
        self.midi_lanes.iter().filter(|l| l.folder_id == song).map(|l| l.id.clone()).collect()
    }

    /// Whether this lane of `song` may receive new items.
    pub fn lane_accepts_in(&self, song: &str, lane: &str) -> bool {
        self.folders.iter().find(|f| f.id == song)
            .map(|f| f.tracks.iter().any(|t| t.id.eq_ignore_ascii_case(lane)))
            .unwrap_or(false)
            && !self.lane_locked_in(song, lane)
    }

    /// Whether a lane of the active song may receive new items.
    pub fn lane_accepts(&self, lane: &str) -> bool {
        self.lane_accepts_in(&self.active_folder_id, lane)
    }

    /// Whether the item on `lane` may be edited. Selection and inspection are
    /// always allowed; only mutations are blocked. The check is scoped to the
    /// item's own song so a lock elsewhere cannot freeze this timeline.
    /// Move a group of appearances by the same delta, as one edit.
    ///
    /// Each block moves independently: a block on a locked lane (or one whose target
    /// lane would not accept it) simply stays where it is, so a locked lane cannot
    /// block a whole selection. The vertical delta is expressed in cue lanes, so a
    /// group that spans V1..R1 keeps its spacing.
    ///
    /// Returns how many appearances moved.
    pub fn nudge_instances(&mut self, ids: &[String], d_frames: i64, d_lanes: i64) -> usize {
        let lane_order: Vec<String> = self
            .folders.iter()
            .find(|f| f.id == self.active_folder_id)
            .map(|f| f.tracks.iter().filter(|t| matches!(t.kind, TrackKind::Video | TrackKind::Record))
                 .map(|t| t.id.clone()).collect())
            .unwrap_or_default();
        let mut moved = 0usize;
        for id in ids {
            let Some(inst) = self.instances.get(id) else { continue };
            if !self.can_edit_instance(id) { continue; }
            let folder = inst.folder_id.clone();
            let next_frame = if d_frames == 0 { inst.start_frame } else {
                (inst.start_frame as i64 + d_frames).max(0) as u64
            };
            let next_track = if d_lanes == 0 { inst.track.clone() } else {
                match lane_order.iter().position(|t| *t == inst.track) {
                    Some(pos) => {
                        let want = (pos as i64 + d_lanes).clamp(0, lane_order.len() as i64 - 1) as usize;
                        let id = lane_order[want].clone();
                        if self.lane_accepts_in(&folder, &id) { id } else { inst.track.clone() }
                    }
                    None => inst.track.clone(),
                }
            };
            if next_frame == inst.start_frame && next_track == inst.track { continue; }
            if let Some(inst) = self.instances.get_mut(id) {
                inst.start_frame = next_frame;
                inst.track = next_track;
                moved += 1;
            }
        }
        if moved > 0 { self.revision += 1; }
        moved
    }

    /// Set the per-block colour of several appearances at once.
    ///
    /// `None` clears the override so the blocks follow their cue's colour again.
    /// Returns how many changed. Audio clips are not instances and never match.
    pub fn set_instances_color(&mut self, ids: &[String], color: Option<&str>) -> usize {
        let normalized = color.map(|c| {
            let hex = c.trim().trim_start_matches('#').to_lowercase();
            format!("#{hex}")
        });
        let mut n = 0usize;
        for id in ids {
            let Some(inst) = self.instances.get_mut(id) else { continue };
            if inst.color.as_deref() == normalized.as_deref() { continue; }
            inst.color = normalized.clone();
            n += 1;
        }
        if n > 0 { self.revision += 1; }
        n
    }

    pub fn can_edit_instance(&self, instance_id: &str) -> bool {
        match self.instances.get(instance_id) {
            Some(i) => !self.lane_locked_in(&i.folder_id, &i.track),
            None => false,
        }
    }

    pub fn can_edit_clip(&self, clip_id: &str) -> bool {
        match self.clips.get(clip_id) {
            Some(c) => {
                let song = c.folder_id.as_deref().unwrap_or(self.active_folder_id.as_str());
                !self.lane_locked_in(song, &c.track)
            }
            None => false,
        }
    }

    /// Rename a song. The id, its cues and its timeline are untouched.
    ///
    /// Duplicate names are allowed on purpose: a name is a label the operator
    /// reads, not a key the code uses. Every lookup goes through `folder_id`.
    pub fn rename_folder(&mut self, id: &str, name: &str) -> Result<(), ProjectError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ProjectError::Invalid("a song needs a name".into()));
        }
        if !self.folders.iter().any(|f| f.id == id) {
            return Err(ProjectError::UnknownFolder(id.to_string()));
        }
        // The name is a label, so renaming onto another song's name is allowed;
        // the label is disambiguated instead of rejected. Without this two cards
        // could read "Bài 2" and the operator could not tell them apart.
        let unique = {
            let taken: Vec<&str> = self.folders.iter()
                .filter(|f| f.id != id)
                .map(|f| f.name.as_str())
                .collect();
            if !taken.iter().any(|n| *n == trimmed) {
                trimmed.to_string()
            } else {
                let mut i = 2u32;
                loop {
                    let candidate = format!("{trimmed} ({i})");
                    if !taken.iter().any(|n| *n == candidate) { break candidate; }
                    i += 1;
                }
            }
        };
        let f = self.folders.iter_mut().find(|f| f.id == id)
            .ok_or_else(|| ProjectError::UnknownFolder(id.to_string()))?;
        f.name = unique;
        self.revision += 1;
        Ok(())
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
        let copy = self.cues.get(cue_id)
            .ok_or_else(|| ProjectError::UnknownCue(cue_id.to_string()))?
            .clone();
        self.add_cue_copy(copy, target, new_id)
    }

    pub fn add_cue_copy(&mut self, mut copy: Cue, target: &str, new_id: &str) -> Result<String, ProjectError> {
        if self.cues.contains_key(new_id) {
            return Err(ProjectError::DuplicateCue(new_id.to_string()));
        }
        if !self.folders.iter().any(|f| f.id == target) {
            return Err(ProjectError::UnknownFolder(target.to_string()));
        }
        copy.id = new_id.to_string();
        copy.folder_id = Some(target.to_string());
        // A copy is a plain cue. Keeping `midi_key` would make it co-own the
        // control with the original, so pressing the key in either song would
        // silently edit the other one's row; the spec's rule is that a duplicate
        // can never own a control. The same goes for the row it borrowed.
        copy.midi_key = None;
        copy.midi_track = None;
        copy.auto_created = false;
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
        let duration = (media.duration_secs.max(0.0) * fps.max(1.0)).round() as u64;
        // One lane cannot carry two sounding clips: refuse before mutating, so a
        // rejected placement leaves the document exactly as it was.
        if let Some(other) = self.audio_collides(track, start_frame, duration, None) {
            return Err(ProjectError::AudioOverlap {
                track: track.to_string(), with: other.id.clone(),
            });
        }
        self.next_clip_id += 1;
        let id = format!("clip-{}", self.next_clip_id);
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
            gain_db: 0.0,
            source_out_secs: Some(media.duration_secs.max(0.0)),
            note: String::new(),
            hidden: false,
        });
        self.revision += 1;
        Ok(id)
    }

    /// Seconds a newly created cue lasts. Real time, not a frame count, so the
    /// same show reads the same at 25 and at 60 fps.
    pub const DEFAULT_CUE_SECONDS: f64 = 2.0;

    /// True when `[start, start+dur)` on `track` collides with another clip.
    ///
    /// `ignore` is the clip being moved or trimmed: without it, a no-op move would
    /// collide with its own previous position.
    pub fn audio_collides(&self, track: &str, start: u64, duration: u64, ignore: Option<&str>) -> Option<&Clip> {
        self.audio_collides_in(&self.active_folder_id.clone(), track, start, duration, ignore)
    }

    /// Overlap check scoped to an explicit song.
    pub fn audio_collides_in(&self, song: &str, track: &str, start: u64, duration: u64, ignore: Option<&str>) -> Option<&Clip> {
        let end = start.saturating_add(duration);
        // Lanes are per song: `a1` in one song is a different lane from `a1` in
        // another, so the comparison is scoped to the clip's own song.
        self.clips.values().find(|c| {
            if Some(c.id.as_str()) == ignore { return false; }
            if !c.track.eq_ignore_ascii_case(track) { return false; }
            if c.folder_id.as_deref().unwrap_or(song) != song { return false; }
            if c.media_id.is_none() { return false; }           // cue clips are not audio
            let c_end = c.end_frame();
            // Touching edges are fine; only real overlap is a collision.
            start < c_end && c.start_frame < end
        })
    }

    /// Move an audio clip along its lane, refusing anything that would overlap.
    pub fn move_audio(&mut self, id: &str, start_frame: u64) -> Result<(), ProjectError> {
        let clip = self.clips.get(id)
            .ok_or_else(|| ProjectError::Invalid(format!("unknown clip {id:?}")))?;
        let (track, dur) = (clip.track.clone(), clip.duration_frames);
        let song = clip.folder_id.clone().unwrap_or_else(|| self.active_folder_id.clone());
        if let Some(other) = self.audio_collides_in(&song, &track, start_frame, dur, Some(id)) {
            return Err(ProjectError::AudioOverlap {
                track, with: other.id.clone(),
            });
        }
        let c = self.clips.get_mut(id).expect("checked above");
        c.start_frame = start_frame;
        self.revision += 1;
        Ok(())
    }

    /// Change a clip's timeline window (start + length), refusing overlaps.
    ///
    /// Trim uses this: extending either edge must not swallow a neighbour.
    pub fn retime_audio(&mut self, id: &str, start_frame: u64, duration_frames: u64) -> Result<(), ProjectError> {
        let clip = self.clips.get(id)
            .ok_or_else(|| ProjectError::Invalid(format!("unknown clip {id:?}")))?;
        let track = clip.track.clone();
        let song = clip.folder_id.clone().unwrap_or_else(|| self.active_folder_id.clone());
        if let Some(other) = self.audio_collides_in(&song, &track, start_frame, duration_frames, Some(id)) {
            return Err(ProjectError::AudioOverlap { track, with: other.id.clone() });
        }
        let c = self.clips.get_mut(id).expect("checked above");
        c.start_frame = start_frame;
        c.duration_frames = duration_frames.max(1);
        self.revision += 1;
        Ok(())
    }

    /// The default length of a freshly created cue: two seconds of real time at
    /// the project rate, not a fixed frame count.
    pub fn default_cue_duration_frames(&self) -> u64 {
        (Self::DEFAULT_CUE_SECONDS * self.rate.as_f64()).round().max(1.0) as u64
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

    /// Move a cue to an explicit slot in the list of the folder that owns it.
    ///
    /// The list is the operator's order, not the cue definition: moving a cue here
    /// changes nothing on any timeline. The folder is found from the cue itself so
    /// a drag in a non-active song still lands in the right list.
    pub fn move_cue_to(&mut self, id: &str, index: usize) -> bool {
        let Some(folder) = self.folders.iter_mut().find(|f| f.children.iter().any(|c| c == id)) else {
            return false;
        };
        let Some(pos) = folder.children.iter().position(|c| c == id) else { return false };
        let target = index.min(folder.children.len().saturating_sub(1));
        if target == pos { return false; }
        let v = folder.children.remove(pos);
        folder.children.insert(target, v);
        true
    }

    /// Move a Bài to an explicit slot in the folder list.
    pub fn move_folder_to(&mut self, id: &str, index: usize) -> bool {
        let Some(pos) = self.folders.iter().position(|f| f.id == id) else { return false };
        let target = index.min(self.folders.len().saturating_sub(1));
        if target == pos { return false; }
        let f = self.folders.remove(pos);
        self.folders.insert(target, f);
        true
    }

    /// Validate internal consistency. Called after load and before save.
    pub fn validate(&self) -> Result<(), ProjectError> {
        self.rate.validate()?;
        // Thresholds are hand-editable in the project file, and a zero-width window
        // would silently classify nothing. Checked here rather than clamped, so a
        // document that was edited to nonsense is reported instead of quietly
        // rewritten behind the operator's back.
        if self.midi.learn_window_ms < 80 || self.midi.learn_window_ms > 600 {
            return Err(ProjectError::Invalid(format!(
                "learn_window_ms {} is outside 80-600", self.midi.learn_window_ms)));
        }
        if self.midi.state_ring_capacity < 64 {
            return Err(ProjectError::Invalid(format!(
                "state_ring_capacity {} is too small", self.midi.state_ring_capacity)));
        }
        if self.midi.consistent_observations == 0 {
            return Err(ProjectError::Invalid(
                "consistent_observations must be at least 1".into()));
        }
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
        for media in &self.media {
            if !crate::media::valid_package_media_path(&media.relative_path) {
                return Err(ProjectError::Invalid(format!("unsafe media path: {:?}", media.relative_path)));
            }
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
    #[error("audio on lane {track:?} would overlap clip {with:?}")]
    AudioOverlap { track: String, with: String },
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


/// A 7-bit MIDI value as an envelope value in thousandths.
fn milli_of(v: u8) -> u16 {
    ((v as u32 * 1000) / 127).min(1000) as u16
}


/// Fixed Arena targets only. A /connected status or selected alias is not a press.
pub fn group_or_column_label(address: &str) -> Option<String> {
    fn index(s: &str) -> Option<u32> {
        if !s.bytes().all(|b| b.is_ascii_digit()) { return None; }
        s.parse().ok().filter(|n| *n > 0)
    }
    let mut parts = address.trim().strip_prefix("/composition/")?.split('/');
    let label = match parts.next()? {
        "columns" => {
            let column = index(parts.next()?)?;
            if parts.next()? != "connect" { return None; }
            format!("Column {column}")
        }
        "groups" => {
            let group = index(parts.next()?)?;
            match parts.next()? {
                "disconnectlayers" => format!("Group {group} · Ngắt group"),
                "columns" => {
                    let column = index(parts.next()?)?;
                    if parts.next()? != "connect" { return None; }
                    format!("Group {group} · Column {column}")
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    parts.next().is_none().then_some(label)
}

pub fn command_address_label(address: &str) -> Option<String> {
    let a = address.trim();
    if let Some(label) = group_or_column_label(a) { return Some(label); }
    if a == "/composition/disconnectall" {
        return Some("Ngắt tất cả clip".to_string());
    }
    let rest = a.strip_prefix("/composition/layers/")?;
    let mut parts = rest.split('/');
    let layer: u32 = parts.next()?.parse().ok()?;
    match parts.next()? {
        "clear" => return Some(format!("Layer {layer} · Xoá layer")),
        "connect" => return Some(format!("Layer {layer} · Nối layer")),
        "disconnect" => return Some(format!("Layer {layer} · Ngắt layer")),
        _ => None,
    }
}

/// True when this address is one Resolume reports as an action rather than a
/// clip, and that should therefore become a cue when it is heard.
pub fn is_command_address(address: &str) -> bool {
    command_address_label(address).is_some()
}

/// A clip's index is its column, so a clip label needs only layer and clip.
pub fn clip_position_label(address: &str) -> Option<String> {
    let parts: Vec<&str> = address.trim().split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 5 || parts[0] != "composition" || parts[1] != "layers" || parts[3] != "clips" {
        return None;
    }
    let layer: u32 = parts[2].parse().ok()?;
    let column: u32 = parts[4].parse().ok()?;
    Some(format!("Layer {layer} · Clip {column}"))
}

/// A readable name for a Resolume address, used when the `.avc` table has none.
///
/// `/composition/layers/1/clips/2/connect` → `Layer 1 · Clip 2`; a column address
/// becomes `Column 3`. Anything unrecognised keeps its last two meaningful parts
/// rather than showing the operator a raw path.
fn name_from_address(address: &str) -> String {
    if let Some(label) = clip_position_label(address) { return label; }
    let parts: Vec<&str> = address.trim().split('/').filter(|p| !p.is_empty()).collect();
    let cols = parts.iter().position(|p| *p == "columns");
    if let Some(i) = cols {
        if let Some(n) = parts.get(i + 1) {
            return format!("Column {n}");
        }
    }
    parts.iter().rev().nth(1).map(|s| s.to_string()).unwrap_or_else(|| address.to_string())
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
    fn move_cue_to_places_the_cue_at_the_requested_slot() {
        let mut p = Project::new("t");
        for id in ["a", "b", "c", "d"] { p.add_cue(Cue::new(id, id)).unwrap(); }
        assert!(p.move_cue_to("a", 2));
        assert_eq!(p.active_folder().unwrap().children, vec!["b", "c", "a", "d"]);
        // A drop at the very end clamps to the last slot instead of panicking.
        assert!(p.move_cue_to("b", 99));
        assert_eq!(p.active_folder().unwrap().children, vec!["c", "a", "d", "b"]);
        assert!(!p.move_cue_to("c", 0), "already there");
        assert!(!p.move_cue_to("ghost", 0), "unknown cue");
    }

    #[test]
    fn move_cue_to_works_for_a_folder_that_is_not_active() {
        let mut p = Project::new("t");
        p.add_folder("second", "Bài 2").unwrap();
        for id in ["x", "y"] { p.add_cue_to_folder(Cue::new(id, id), "second").unwrap(); }
        assert!(p.move_cue_to("x", 1), "found from the cue, not from active_folder");
        assert_eq!(p.folders.iter().find(|f| f.id == "second").unwrap().children, vec!["y", "x"]);
    }

    #[test]
    fn move_folder_to_reorders_the_song_list() {
        let mut p = Project::new("t");
        p.add_folder("b2", "Bài 2").unwrap();
        p.add_folder("b3", "Bài 3").unwrap();
        let ids: Vec<String> = p.folders.iter().map(|f| f.id.clone()).collect();
        assert!(p.move_folder_to(&ids[2], 0));
        assert_eq!(p.folders[0].id, "b3");
        assert!(p.move_folder_to("b3", 99));
        assert_eq!(p.folders.last().unwrap().id, "b3");
        assert!(!p.move_folder_to("ghost", 0));
        assert!(p.validate().is_ok());
    }

    /// Mint an appearance the way the app does, for the bulk-operation tests.
    fn place(p: &mut Project, cue_id: &str, frame: u64, track: &str) -> String {
        use crate::model::CueInstance;
        let mut cue = p.cues.get(cue_id).unwrap().clone();
        // A cue created through `Cue::new` carries no folder; the document assigns
        // one when it is added, which is what an instance validates against.
        cue.folder_id = Some(p.active_folder_id.clone());
        p.cues.insert(cue_id.to_string(), cue.clone());
        let id = format!("i{}", p.instances.len() + 1);
        p.add_instance(CueInstance::from_cue(&id, &cue, frame, track)).unwrap();
        id
    }

    #[test]
    fn a_group_keeps_its_lane_spacing_when_nudged() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("q1", "Cue 1")).unwrap();
        // Lanes run V3, V2, V1, R1 top to bottom, so -1 is one lane UP.
        let i1 = place(&mut p, "q1", 30, "v1");
        let i2 = place(&mut p, "q1", 60, "v2");
        let moved = p.nudge_instances(&[i1.clone(), i2.clone()], 15, -1);
        assert_eq!(moved, 2);
        assert_eq!(p.instances[&i1].start_frame, 45);
        assert_eq!(p.instances[&i1].track, "v2");
        assert_eq!(p.instances[&i2].start_frame, 75);
        assert_eq!(p.instances[&i2].track, "v3", "relative spacing is preserved");
    }

    #[test]
    fn a_group_clamps_at_the_first_lane_instead_of_going_negative() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("q1", "Cue 1")).unwrap();
        // The default order is v3, v2, v1, r1: v3 is the first cue lane.
        let i1 = place(&mut p, "q1", 0, "v2");
        let i2 = place(&mut p, "q1", 10, "v3");
        p.nudge_instances(&[i1.clone(), i2.clone()], 0, -5);
        assert_eq!(p.instances[&i1].track, "v3");
        assert_eq!(p.instances[&i2].track, "v3", "clamped, not wrapped");
    }

    #[test]
    fn a_locked_lane_blocks_only_its_own_blocks() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("q1", "Cue 1")).unwrap();
        let free = place(&mut p, "q1", 0, "v1");
        let locked = place(&mut p, "q1", 0, "v2");
        p.folders[0].set_lane_locked("v2", true);
        let moved = p.nudge_instances(&[free.clone(), locked.clone()], 30, 0);
        assert_eq!(moved, 1);
        assert_eq!(p.instances[&free].start_frame, 30);
        assert_eq!(p.instances[&locked].start_frame, 0, "locked block stays put");
    }

    #[test]
    fn frame_nudge_never_goes_below_zero() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("q1", "Cue 1")).unwrap();
        let i = place(&mut p, "q1", 5, "v1");
        assert_eq!(p.nudge_instances(&[i.clone()], -100, 0), 1);
        assert_eq!(p.instances[&i].start_frame, 0);
    }

    #[test]
    fn group_colour_lands_on_appearances_not_on_the_cue() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("q1", "Cue 1")).unwrap();
        let a = place(&mut p, "q1", 0, "v1");
        let b = place(&mut p, "q1", 60, "v2");
        let c = place(&mut p, "q1", 120, "v3");
        assert_eq!(p.set_instances_color(&[a.clone(), b.clone()], Some("#FF0000")), 2);
        assert_eq!(p.instances[&a].color.as_deref(), Some("#ff0000"));
        assert_eq!(p.instances[&b].color.as_deref(), Some("#ff0000"));
        assert_eq!(p.instances[&c].color, None, "unselected block untouched");
        assert_eq!(p.cues["q1"].color, "#46f0b0", "the cue definition keeps its colour");
        // Clearing returns the blocks to the cue colour.
        assert_eq!(p.set_instances_color(&[a.clone()], None), 1);
        assert_eq!(p.instances[&a].color, None);
    }

    #[test]
    fn setting_the_same_colour_again_is_not_an_edit() {
        let mut p = Project::new("t");
        p.add_cue(Cue::new("q1", "Cue 1")).unwrap();
        let a = place(&mut p, "q1", 0, "v1");
        assert_eq!(p.set_instances_color(&[a.clone()], Some("#123456")), 1);
        assert_eq!(p.set_instances_color(&[a.clone()], Some("#123456")), 0);
    }

    #[test]
    fn validate_rejects_a_window_that_would_classify_nothing() {
        let mut p = Project::new("t");
        p.midi.learn_window_ms = 0;
        assert!(matches!(p.validate(), Err(ProjectError::Invalid(_))));
        p.midi.learn_window_ms = 200;
        assert!(p.validate().is_ok());
    }

    #[test]
    fn validate_rejects_a_zero_observation_threshold() {
        let mut p = Project::new("t");
        p.midi.consistent_observations = 0;
        assert!(matches!(p.validate(), Err(ProjectError::Invalid(_))));
    }

    #[test]
    fn a_fresh_project_starts_with_the_measured_thresholds() {
        let p = Project::new("t");
        assert_eq!(p.midi.state_lookback_ms, 100);
        assert_eq!(p.midi.post_release_window_ms, 300);
        assert_eq!(p.midi.learn_window_ms, 200);
        assert_eq!(p.midi.release_grace_ms, 30);
        assert_eq!(p.midi.end_of_clip_margin_ms, 300);
        assert_eq!(p.midi.state_ring_capacity, 2000);
        assert_eq!(p.midi.state_max_age_secs, 30.0);
        assert_eq!(p.midi.consistent_observations, 2);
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
    fn a_copied_midi_cue_stops_owning_the_control() {
        let mut p = Project::new("t");
        p.add_folder("b2", "Bài 2").unwrap();
        let song = p.active_folder_id.clone();
        let key = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 60);
        let mut orig = crate::model::Cue::new("m", "MIDI C4 (60)");
        orig.folder_id = Some(song.clone());
        orig.midi_key = Some(key);
        orig.midi_track = Some("r1".into());
        p.add_cue_to_folder(orig.clone(), &song).unwrap();
        let copy = p.copy_cue_to_folder(&orig.id, "b2", "m-copy").unwrap();
        let c = p.cues.get(&copy).unwrap();
        assert!(c.midi_key.is_none(), "a copy must not co-own a control");
        assert!(c.midi_track.is_none(), "nor borrow the original's row");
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
        // 2 seconds of real time at the project rate.
        assert_eq!(Project::new("t").default_cue_duration_frames(), 60);
        let mut p = Project::new("t");
        p.rate = crate::time::Rate::new(25, 1);
        assert_eq!(p.default_cue_duration_frames(), 50);
        p.rate = crate::time::Rate::new(50, 1);
        assert_eq!(p.default_cue_duration_frames(), 100);
        p.rate = crate::time::Rate::new(60, 1);
        assert_eq!(p.default_cue_duration_frames(), 120);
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

#[cfg(test)]
mod audio_overlap_tests {
    //! Two audio clips on the SAME lane must never sound at once: summing two
    //! uncorrelated files on one lane is what made the mix rattle. Different lanes
    //! are allowed to overlap, because that is how a show layers music.
    use super::*;

    fn song() -> Project {
        let mut p = Project::new("t");
        p.rate = crate::time::Rate::FPS_30;
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/a.wav".into(),
            original_path: None, sha256: None, duration_secs: 60.0, sample_rate: 48000,
        });
        p
    }

    fn place(p: &mut Project, lane: &str, start: u64, fps: f64) -> String {
        p.place_audio("m1", lane, start, fps).unwrap()
    }

    #[test]
    fn two_clips_that_overlap_on_one_lane_are_refused() {
        let mut p = song();
        let fps = 30.0;
        // 0..60s then 40s..100s on the same lane: 40..60 overlaps.
        place(&mut p, "a1", 0, fps);
        let err = p.place_audio("m1", "a1", 40 * 30, fps);
        assert!(err.is_err(), "overlapping audio on one lane must be refused");
        assert_eq!(p.clips.len(), 1, "a refused placement must not add a clip");
    }

    #[test]
    fn duplicate_audio_source_does_not_create_unintended_overlapping_voices() {
        // The operator added the same track several times. On one lane the model
        // must keep exactly one appearance per time range, so the scheduler can
        // never build two decoders of the same source on top of each other.
        let mut p = song();
        let fps = 30.0;
        assert!(p.place_audio("m1", "a1", 0, fps).is_ok());
        for _ in 0..4 {
            assert!(p.place_audio("m1", "a1", 0, fps).is_err(),
                    "a duplicate at the same position is an overlap");
        }
        assert_eq!(p.clips.len(), 1);
        let windows = crate::audio::schedule::windows_for(&p);
        assert_eq!(windows.len(), 1, "one clip means one voice window");
        assert_eq!(windows[0].media_id, "m1");
    }

    #[test]
    fn clips_that_touch_but_do_not_overlap_are_allowed() {
        let mut p = song();
        let fps = 30.0;
        let first = place(&mut p, "a1", 0, fps);          // 0..60s
        let end = p.clips[&first].end_frame();
        let second = p.place_audio("m1", "a1", end, fps);
        assert!(second.is_ok(), "back-to-back clips are not an overlap");
    }

    #[test]
    fn overlapping_on_different_lanes_is_allowed() {
        let mut p = song();
        let fps = 30.0;
        place(&mut p, "a1", 0, fps);
        let second = p.place_audio("m1", "a2", 10 * 30, fps);
        assert!(second.is_ok(), "layering across lanes is the point of having lanes");
        assert_eq!(p.clips.len(), 2);
    }

    #[test]
    fn moving_a_clip_into_an_overlap_is_refused_and_changes_nothing() {
        let mut p = song();
        let fps = 30.0;
        let a = place(&mut p, "a1", 0, fps);              // 0..60
        let b = place(&mut p, "a1", 90 * 30, fps);        // 90..150
        let before = p.clips[&b].clone();
        let moved = p.move_audio(&b, 30 * 30);            // would land on top of a
        assert!(moved.is_err(), "a move into an overlap must be refused");
        let after = &p.clips[&b];
        assert_eq!(after.start_frame, before.start_frame, "position must not change");
        assert_eq!(after.source_in_secs, before.source_in_secs);
        assert_eq!(after.source_out_secs, before.source_out_secs);
        let _ = a;
    }

    #[test]
    fn trimming_into_an_overlap_is_refused() {
        let mut p = song();
        let fps = 30.0;
        place(&mut p, "a1", 0, fps);                      // 0..60
        let b = place(&mut p, "a1", 70 * 30, fps);        // 70..130
        let before = p.clips[&b].clone();
        // Extending b leftwards would make it start before a ends.
        assert!(p.retime_audio(&b, 50 * 30, before.duration_frames).is_err());
        assert_eq!(p.clips[&b].start_frame, before.start_frame);
    }

    #[test]
    fn a_clip_may_overlap_itself_only_after_it_is_removed() {
        // Sanity: the check must ignore the clip being moved, or a no-op move would
        // falsely collide with its own old position.
        let mut p = song();
        let fps = 30.0;
        let a = place(&mut p, "a1", 0, fps);
        assert!(p.move_audio(&a, 5 * 30).is_ok(), "moving within itself is fine");
        assert_eq!(p.clips[&a].start_frame, 5 * 30);
    }
}

#[cfg(test)]
mod song_name_tests {
    //! A song's name is a label, not an identity. Several songs may be created
    //! from the same base name — a show has many "Opening" sections — and every
    //! operation must key on `folder_id`, so renaming one never touches another.
    //! The display label gets a ` (2)`, ` (3)`, … suffix so the sidebar remains
    //! unambiguous, while the id never changes.
    use super::*;

    #[test]
    fn a_song_can_be_renamed_without_changing_its_id() {
        let mut p = Project::new("t");
        let id = p.folders[0].id.clone();
        p.rename_folder(&id, "Opening Show").unwrap();
        assert_eq!(p.folders[0].name, "Opening Show");
        assert_eq!(p.folders[0].id, id, "the id must never change");
    }

    #[test]
    fn duplicate_song_names_are_allowed() {
        let mut p = Project::new("t");
        let id = p.folders[0].id.clone();
        p.add_folder("f2", "Bài 2").unwrap();
        p.rename_folder(&id, "Opening").unwrap();
        p.rename_folder("f2", "Opening").unwrap();
        // Both renames succeed; the second is displayed with a suffix rather than
        // failing or overwriting the first.
        assert_eq!(p.folders.iter().find(|f| f.id == id).unwrap().name, "Opening");
        assert_eq!(p.folders.iter().find(|f| f.id == "f2").unwrap().name, "Opening (2)");
        assert_eq!(p.folders.iter().filter(|f| f.name.starts_with("Opening")).count(), 2);
        p.validate().unwrap();
    }

    #[test]
    fn renaming_one_of_two_same_named_songs_leaves_the_other_alone() {
        let mut p = Project::new("t");
        let a = p.folders[0].id.clone();
        p.add_folder("b", "Opening").unwrap();
        p.rename_folder(&a, "Opening").unwrap();
        p.rename_folder("b", "Finale").unwrap();
        assert_eq!(p.folders.iter().find(|f| f.id == a).unwrap().name, "Opening (2)");
        assert_eq!(p.folders.iter().find(|f| f.id == "b").unwrap().name, "Finale");
    }

    #[test]
    fn rename_keeps_cues_instances_and_timeline_intact() {
        let mut p = Project::new("t");
        let id = p.folders[0].id.clone();
        let mut c = Cue::new("q1", "OPENING");
        c.folder_id = Some(id.clone());
        p.add_cue_to_folder(c, &id).unwrap();
        let cue = p.cues.get("q1").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i1", &cue, 120, "v1")).unwrap();
        p.rename_folder(&id, "Renamed").unwrap();
        assert!(p.cues.contains_key("q1"), "cues stay with the song");
        assert_eq!(p.instances["i1"].start_frame, 120, "timeline is untouched");
        p.validate().unwrap();
    }

    #[test]
    fn renaming_an_unknown_song_is_an_error() {
        let mut p = Project::new("t");
        assert!(p.rename_folder("nope", "x").is_err());
    }

    #[test]
    fn an_empty_name_is_refused_rather_than_creating_an_unlabelled_song() {
        let mut p = Project::new("t");
        let id = p.folders[0].id.clone();
        assert!(p.rename_folder(&id, "   ").is_err());
        assert_eq!(p.folders[0].name, "Chính");
    }
}

#[cfg(test)]
mod lane_ops_tests {
    //! Deleting or locking a lane touches only that lane's items, and never the
    //! shared music library or the cue definitions in the sidebar.
    use super::*;
    use crate::model::cue::Cue;
    use crate::model::instance::CueInstance;

    fn project() -> Project {
        let mut p = Project::new("t");
        p.rate = crate::time::Rate::FPS_30;
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/a.wav".into(),
            original_path: None, sha256: None, duration_secs: 20.0, sample_rate: 48000,
        });
        let mut c = Cue::new("q1", "OPENING");
        c.osc_address = "/x".into();
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("q1").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i-v3", &cue, 0, "v3")).unwrap();
        p.add_instance(CueInstance::from_cue("i-v2", &cue, 120, "v2")).unwrap();
        p
    }

    #[test]
    fn cleanup_only_removes_confirmed_empty_extra_lanes() {
        let mut p = project();
        p.add_folder("other", "Other").unwrap();
        for f in &mut p.folders {
            for k in [TrackKind::Video, TrackKind::Audio, TrackKind::Record, TrackKind::Record] {
                f.add_lane(k).unwrap();
            }
        }
        p.set_lane_locked_in("main","r3",true);
        let mut clip = Clip::new("audio","A2",0,20);
        clip.folder_id = Some("main".into());
        p.clips.insert(clip.id.clone(),clip);
        p.cues.get_mut("q1").unwrap().midi_track = Some("r2".into());
        let expected = p.empty_lanes("main");
        assert_eq!(expected, vec![("v4".into(),"V4".into()), ("r2".into(),"R2".into())]);
        assert!(p.clean_empty_lanes("main",&expected).is_err());
        p.active_folder_id = "main".into();
        let other = p.folders[1].clone();
        let before = p.clone();
        assert!(p.clean_empty_lanes("other", &expected).is_err());
        assert!(p.clean_empty_lanes("main",&expected[..1]).is_err());
        assert_eq!(p, before);
        let block = p.instances.get_mut("i-v2").unwrap();
        block.track = "V4".into();
        block.hidden = true;
        block.enabled = false;
        assert!(p.clean_empty_lanes("main",&expected).is_err());
        assert_eq!(p.empty_lanes("main"),expected[1..]);
        p.instances.get_mut("i-v2").unwrap().track = "v2".into();
        let instances = p.instances.clone();
        p.clean_empty_lanes("main",&expected).unwrap();
        assert_eq!(p.instances,instances);
        assert_eq!(p.clips,before.clips);
        assert_eq!(p.folders[1],other);
        assert_eq!(p.folders[0].tracks.len(),7);
        assert!(p.cues["q1"].midi_track.is_none());
        assert!(p.empty_lanes("main").is_empty());
    }

    #[test]
    fn deleting_a_cue_lane_removes_only_its_instances() {
        let mut p = project();
        assert!(p.remove_lane("v2"));
        assert!(p.instances.get("i-v2").is_none(), "instances on the lane go");
        assert!(p.instances.get("i-v3").is_some(), "instances on other lanes stay");
        assert!(p.cues.contains_key("q1"), "the cue definition is untouched");
    }

    #[test]
    fn deleting_an_audio_lane_removes_clips_but_keeps_the_library() {
        let mut p = project();
        let clip = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        assert!(p.remove_lane("a1"));
        assert!(p.clips.get(&clip).is_none(), "clips on the lane go");
        assert_eq!(p.media.len(), 1, "the shared music library survives");
    }

    #[test]
    fn deleting_a_lane_does_not_touch_items_on_other_audio_lanes() {
        let mut p = project();
        p.folders[0].add_lane(crate::model::timeline::TrackKind::Audio).unwrap();
        let a1 = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        let a2 = p.place_audio("m1", "a2", 0, 30.0).unwrap();
        assert!(p.remove_lane("a1"));
        assert!(p.clips.get(&a1).is_none());
        assert!(p.clips.get(&a2).is_some(), "another audio lane keeps its clips");
    }

    #[test]
    fn the_last_lane_cannot_be_removed() {
        let mut p = Project::new("t");
        while p.folders[0].tracks.len() > 1 {
            let id = p.folders[0].tracks[0].id.clone();
            p.remove_lane(&id);
        }
        let last = p.folders[0].tracks[0].id.clone();
        assert!(!p.remove_lane(&last), "a timeline needs at least one lane");
        assert_eq!(p.folders[0].tracks.len(), 1);
    }

    #[test]
    fn locking_a_lane_blocks_edits_to_its_items() {
        let mut p = project();
        p.set_lane_locked("v2", true);
        assert!(p.lane_locked("v2"));
        assert!(!p.can_edit_instance("i-v2"), "an instance on a locked lane is read-only");
        assert!(p.can_edit_instance("i-v3"), "another lane stays editable");
    }

    #[test]
    fn unlocking_restores_editing() {
        let mut p = project();
        p.set_lane_locked("v2", true);
        p.set_lane_locked("v2", false);
        assert!(p.can_edit_instance("i-v2"));
    }

    #[test]
    fn a_locked_lane_is_not_a_place_to_drop() {
        let mut p = project();
        p.set_lane_locked("v1", true);
        assert!(!p.lane_accepts("v1"), "a locked lane refuses drops");
        assert!(p.lane_accepts("v3"));
    }

    #[test]
    fn locking_does_not_stop_existing_items_from_playing() {
        // Lock is an editing guard, not a mute control.
        let mut p = project();
        p.set_lane_locked("v3", true);
        assert!(p.instances.get("i-v3").is_some());
        assert!(p.instances["i-v3"].enabled, "playback state is unchanged by a lock");
    }
}

#[cfg(test)]
mod song_identity_tests {
    //! A song's identity is its id. The name is a label the operator reads, so
    //! repeating it is allowed and the model disambiguates the display.
    use super::*;
    use crate::model::timeline::TrackKind;

    fn media(p: &mut Project) {
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/a.wav".into(),
            original_path: None, sha256: None, duration_secs: 20.0, sample_rate: 48_000,
        });
    }

    #[test]
    fn create_duplicate_song_name_succeeds() {
        let mut p = Project::new("t");
        assert!(p.create_folder("Bài 2").is_ok());
        assert!(p.create_folder("Bài 2").is_ok(), "a repeated name must not fail");
        assert!(p.create_folder("Bài 2").is_ok());
        assert_eq!(p.folders.len(), 4);
    }

    #[test]
    fn duplicate_song_names_receive_unique_display_suffix() {
        let mut p = Project::new("t");
        p.create_folder("Bài 2").unwrap();
        p.create_folder("Bài 2").unwrap();
        p.create_folder("Bài 2").unwrap();
        let names: Vec<&str> = p.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["Chính", "Bài 2", "Bài 2 (2)", "Bài 2 (3)"]);
    }

    #[test]
    fn a_name_with_spaces_or_an_existing_suffix_still_gets_the_next_number() {
        let mut p = Project::new("t");
        p.create_folder("  Bài 1  ").unwrap();
        p.create_folder("Bài 1 (2)").unwrap();
        p.create_folder("Bài 1 (2)").unwrap();
        let names: Vec<&str> = p.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["Chính", "Bài 1", "Bài 1 (2)", "Bài 1 (2) (2)"]);
        assert!(names.iter().filter(|n| **n == "Bài 1 (2)").count() == 1,
                "no two songs may share a display name");
    }

    #[test]
    fn duplicate_songs_have_distinct_ids() {
        let mut p = Project::new("t");
        let a = p.create_folder("Bài 1").unwrap();
        let b = p.create_folder("Bài 1").unwrap();
        assert_ne!(a, b);
        assert_eq!(p.folders.iter().filter(|f| f.id == a).count(), 1);
        assert_eq!(p.folders.iter().filter(|f| f.id == b).count(), 1);
    }

    #[test]
    fn an_id_is_never_reused_after_a_delete() {
        let mut p = Project::new("t");
        let a = p.create_folder("Bài 2").unwrap();
        p.remove_folder(&a);
        let b = p.create_folder("Bài 2").unwrap();
        assert_ne!(a, b, "reusing the id would attach old data to the new song");
        assert!(p.folders.iter().any(|f| f.id == b));
    }

    #[test]
    fn a_new_song_starts_with_the_five_default_lanes() {
        let mut p = Project::new("t");
        let id = p.create_folder("Bài 2").unwrap();
        let f = p.folders.iter().find(|f| f.id == id).unwrap();
        let names: Vec<&str> = f.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["V3", "V2", "V1", "A1", "R1"]);
    }

    #[test]
    fn adding_each_lane_kind_keeps_every_default_lane() {
        let mut p = Project::new("t");
        let id = p.create_folder("Bài 2").unwrap();
        let lane = |p: &mut Project, k: TrackKind| -> String {
            let f = p.folders.iter_mut().find(|f| f.id == id).unwrap();
            f.add_lane(k).unwrap()
        };
        lane(&mut p, TrackKind::Video);
        assert_eq!(p.folders.iter().find(|f| f.id == id).unwrap().tracks.len(), 6);
        lane(&mut p, TrackKind::Audio);
        assert_eq!(p.folders.iter().find(|f| f.id == id).unwrap().tracks.len(), 7);
        lane(&mut p, TrackKind::Record);
        let f = p.folders.iter().find(|f| f.id == id).unwrap();
        assert_eq!(f.tracks.len(), 8);
        for want in ["V3", "V2", "V1", "A1", "R1"] {
            assert!(f.tracks.iter().any(|t| t.name == want),
                    "the default lane {want} disappeared");
        }
    }

    #[test]
    fn multiple_lanes_of_one_kind_can_be_added() {
        let mut p = Project::new("t");
        for _ in 0..3 {
            p.folders[0].add_lane(TrackKind::Video).unwrap();
            p.folders[0].add_lane(TrackKind::Audio).unwrap();
            p.folders[0].add_lane(TrackKind::Record).unwrap();
        }
        let count = |k: TrackKind| p.folders[0].tracks.iter().filter(|t| t.kind == k).count();
        assert_eq!(count(TrackKind::Video), 6);
        assert_eq!(count(TrackKind::Audio), 4);
        assert_eq!(count(TrackKind::Record), 4);
    }

    #[test]
    fn deleting_a_lane_only_touches_the_song_that_owns_it() {
        let mut p = Project::new("t");
        media(&mut p);
        let a = p.active_folder_id.clone();
        let clip_a = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        // Creating B makes it active; its a1 is a different lane from A's.
        let b = p.create_folder("Bài 2").unwrap();
        let clip_b = p.place_audio("m1", "a1", 0, 30.0).unwrap();

        assert!(p.remove_lane_in(&b, "a1"));
        assert!(p.clips.get(&clip_b).is_none(), "the deleted lane's clip goes");
        assert!(p.clips.get(&clip_a).is_some(), "the other song keeps its audio");
        assert!(p.folders.iter().find(|f| f.id == a).unwrap().tracks.iter().any(|t| t.id == "a1"),
                "the other song still has its A1 lane");
        assert!(!p.folders.iter().find(|f| f.id == b).unwrap().tracks.iter().any(|t| t.id == "a1"));
    }

    #[test]
    fn deleting_a_lane_leaves_the_other_lanes_in_order() {
        let mut p = Project::new("t");
        let before: Vec<String> = p.folders[0].tracks.iter().map(|t| t.id.clone()).collect();
        assert!(p.remove_lane("v2"));
        let after: Vec<String> = p.folders[0].tracks.iter().map(|t| t.id.clone()).collect();
        let want: Vec<String> = before.into_iter().filter(|id| id != "v2").collect();
        assert_eq!(after, want);
    }

    #[test]
    fn a_locked_lane_cannot_be_deleted() {
        let mut p = Project::new("t");
        p.set_lane_locked("v2", true);
        assert!(!p.remove_lane_in("main", "v2"), "a locked lane is protected");
        assert!(p.folders[0].tracks.iter().any(|t| t.id == "v2"));
    }

    #[test]
    fn lock_and_unlock_control_editing_of_audio_and_cues() {
        let mut p = Project::new("t");
        media(&mut p);
        let clip = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        assert!(p.can_edit_clip(&clip));
        p.set_lane_locked("a1", true);
        assert!(!p.can_edit_clip(&clip), "a locked lane blocks clip edits");
        assert!(!p.lane_accepts("a1"), "and blocks new drops");
        p.set_lane_locked("a1", false);
        assert!(p.can_edit_clip(&clip), "unlocking restores editing");
        assert!(p.lane_accepts("a1"));
    }

    #[test]
    fn locking_a_lane_only_locks_that_song() {
        // Lane ids repeat across songs: `a1` in song A is not `a1` in song B.
        let mut p = Project::new("t");
        media(&mut p);
        let a_clip = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        let b = p.create_folder("Bài 2").unwrap();
        let b_clip = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        p.set_lane_locked_in(&b, "a1", true);
        assert!(!p.can_edit_clip(&b_clip), "B's A1 is locked");
        assert!(p.can_edit_clip(&a_clip), "A's A1 must stay editable");
        // The active song is B, so the default lookup is B's lane.
        assert!(p.lane_locked("a1"));
        p.set_lane_locked_in("main", "a1", true);
        p.set_lane_locked_in(&b, "a1", false);
        assert!(p.can_edit_clip(&b_clip), "B's A1 is unlocked");
        assert!(!p.can_edit_clip(&a_clip), "A's A1 is still locked");
    }

    #[test]
    fn renaming_onto_another_songs_name_keeps_the_labels_unique() {
        let mut p = Project::new("t");
        let a = p.create_folder("Bài 1").unwrap();
        let b = p.create_folder("Bài 1").unwrap();
        assert_eq!(p.folders.iter().find(|f| f.id == a).unwrap().name, "Bài 1");
        assert_eq!(p.folders.iter().find(|f| f.id == b).unwrap().name, "Bài 1 (2)");

        p.rename_folder(&b, "Bài 1").unwrap();
        assert_eq!(p.folders.iter().find(|f| f.id == b).unwrap().name, "Bài 1 (2)",
                   "an occupied label is suffixed, not refused");
        // "Bài 1 (2)" is now free (b itself released it), so it is reused before
        // jumping to (3): the smallest free suffix always wins.
        p.rename_folder(&b, "Bài 1").unwrap();
        assert_eq!(p.folders.iter().find(|f| f.id == b).unwrap().name, "Bài 1 (2)");
        let names: Vec<&str> = p.folders.iter().map(|f| f.name.as_str()).collect();
        let mut sorted = names.clone(); sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "no two songs may share a label");
        assert_eq!(p.folders.iter().find(|f| f.id == b).unwrap().id, b,
                   "the id must survive a rename");
    }

    #[test]
    fn ensure_default_lanes_repairs_a_document_written_without_lanes() {
        let mut p = Project::new("t");
        p.folders[0].tracks.clear();
        assert!(p.ensure_default_lanes());
        assert_eq!(p.folders[0].tracks.len(), 5);
        assert!(!p.ensure_default_lanes(), "a second pass is a no-op");
    }
    #[test]
    fn each_distinct_control_gets_its_own_record_lane() {
        use crate::model::midi_capture::{MidiControlKey, MidiControlKind};
        let mut p = Project::new("t");
        let c4 = MidiControlKey::new("Launchkey", 1, MidiControlKind::Note, 60);
        let d4 = MidiControlKey::new("Launchkey", 1, MidiControlKind::Note, 62);

        let a = p.midi_lane_for("main", &c4).unwrap();
        let b = p.midi_lane_for("main", &d4).unwrap();
        assert_ne!(a, b, "two keys are two lanes");

        // Pressing the same key again must reuse its lane, not make a third.
        let again = p.midi_lane_for("main", &c4).unwrap();
        assert_eq!(a, again);
        assert_eq!(p.midi_lanes.iter().filter(|l| l.folder_id == "main").count(), 2);
    }

    #[test]
    fn the_same_key_on_two_ports_gets_two_lanes() {
        use crate::model::midi_capture::{MidiControlKey, MidiControlKind};
        let mut p = Project::new("t");
        let k1 = MidiControlKey::new("Launchkey", 1, MidiControlKind::Note, 60);
        let k2 = MidiControlKey::new("APC40", 1, MidiControlKind::Note, 60);
        assert_ne!(p.midi_lane_for("main", &k1).unwrap(), p.midi_lane_for("main", &k2).unwrap());
    }

    #[test]
    fn a_midi_lane_is_a_real_record_track_named_after_its_control() {
        use crate::model::midi_capture::{MidiControlKey, MidiControlKind};
        let mut p = Project::new("t");
        let before = p.folders[0].tracks.len();
        let lane_id = p.midi_lane_for(
            "main",
            &MidiControlKey::new("Launchkey", 1, MidiControlKind::Note, 60),
        ).unwrap();
        assert_eq!(p.folders[0].tracks.len(), before + 1, "a row is added");
        let lane = p.midi_lanes.iter().find(|l| l.id == lane_id).unwrap();
        let track = p.folders[0].tracks.iter().find(|t| t.id == lane.track).unwrap();
        assert_eq!(track.kind, crate::model::TrackKind::Record);
        assert!(track.name.contains("C4"), "header names the control: {}", track.name);
    }

    /// Bug 3: a second song must not be blocked by the first song's binding.
    #[test]
    fn binding_a_fader_renames_only_automatic_names_across_songs() {
        let mut p = Project::new("Fader");
        p.add_folder("second", "Second").unwrap();
        let key = crate::model::MidiControlKey::new("K", 1, crate::model::MidiControlKind::ControlChange, 7);
        for (id, song, name) in [("a", "main", key.cue_name()), ("b", "second", "My fader".into())] {
            let mut cue = crate::model::Cue::new(id, name);
            cue.midi_key = Some(key.clone());
            p.add_cue_to_folder(cue, song).unwrap();
        }
        for (address, name) in [
            ("/composition/layers/2/video/opacity", "Layer 2 · Opacity"),
            ("/composition/layers/16/clips/1/connect", "Layer 16 · Clip 1"),
            ("", "MIDI CC7 (7) · ch1"),
        ] {
            p.set_cue_osc_address("a", address).unwrap();
            assert_eq!(p.cues["a"].name, name);
            assert_eq!(p.cues["b"].name, "My fader");
            assert_eq!(p.cues["b"].osc_address, address);
        }
    }

    #[test]
    fn a_key_bound_in_one_song_is_found_for_the_next_song() {
        let mut p = Project::new("t");
        let key = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 16);
        let mut cue = crate::model::Cue::new("c1", "Layer 1 · Column 2 · Clip 2");
        cue.folder_id = Some(p.active_folder_id.clone());
        cue.midi_key = Some(key.clone());
        cue.osc_address = "/composition/layers/1/clips/2/connect".into();
        p.cues.insert("c1".into(), cue);
        assert_eq!(p.cue_for_key_anywhere(&key).map(|c| c.osc_address.as_str()),
                   Some("/composition/layers/1/clips/2/connect"));
        // A key nobody has bound is not inherited.
        let other = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 20);
        assert!(p.cue_for_key_anywhere(&other).is_none());
    }

    /// Bug 3, second half: an address lookup for one song never reaches into another.
    #[test]
    fn two_songs_may_each_hold_a_cue_for_the_same_clip() {
        let mut p = Project::new("t");
        let song_a = p.active_folder_id.clone();
        let song_b = p.create_folder("Bài 2").unwrap();
        p.active_folder_id = song_b.clone();
        let a = p.cue_for_inbound_connect(
            &song_a, "/composition/layers/1/clips/2/connect", None).unwrap();
        let b = p.cue_for_inbound_connect(
            &song_b, "/composition/layers/1/clips/2/connect", None).unwrap();
        assert_ne!(a, b, "each song keeps its own cue for the clip");
        assert_eq!(p.cue_for_address_in(&song_a, "/composition/layers/1/clips/2/connect")
                       .map(|c| c.id.clone()), Some(a));
        assert_eq!(p.cue_for_address_in(&song_b, "/composition/layers/1/clips/2/connect")
                       .map(|c| c.id.clone()), Some(b));
    }

    /// Bug 3's timeline half: a new song's record lanes are free even though the
    /// first song already uses r1.
    #[test]
    fn a_new_song_gets_its_own_free_record_row() {
        let mut p = Project::new("t");
        let song_a = p.active_folder_id.clone();
        let key_a = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 16);
        let row_a = p.midi_row_for(&song_a, &key_a).unwrap();
        assert_eq!(row_a, "r1", "the reserved row is adopted");

        let song_b = p.create_folder("Bài 2").unwrap();
        let key_b = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 20);
        let row_b = p.midi_row_for(&song_b, &key_b).unwrap();
        assert_eq!(row_b, "r1", "the new song's own R1 is free in the new song");
        // And they are different lanes in different folders, not one shared lane.
        let tracks_a: Vec<&str> = p.folders.iter().find(|f| f.id == song_a).unwrap()
            .tracks.iter().map(|t| t.id.as_str()).collect();
        assert!(tracks_a.contains(&"r1"));
    }

    /// Bug 1: a cue with no key still records onto a record lane.
    #[test]
    fn a_cue_with_no_key_claims_a_record_row() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let row = p.record_row_for(&song, None).unwrap();
        let t = p.folders[0].tracks.iter().find(|t| t.id == row).unwrap();
        assert_eq!(t.kind, crate::model::TrackKind::Record);
        assert_eq!(row, "r1", "the reserved empty row is used first");
    }

    #[test]
    fn a_record_row_for_a_key_delegates_to_the_keyed_rule() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let key = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 16);
        assert_eq!(p.record_row_for(&song, Some(&key)).unwrap(),
                   p.midi_row_for(&song, &key).unwrap());
    }

    #[test]
    fn a_clip_address_reads_as_its_position() {
        // The operator's label, and the name a MIDI/OSC cue is given.
        assert_eq!(
            clip_position_label("/composition/layers/1/clips/4/connect").as_deref(),
            Some("Layer 1 · Clip 4"));
        assert_eq!(
            clip_position_label("/composition/layers/12/clips/3/connected").as_deref(),
            Some("Layer 12 · Clip 3"));
        // Anything that is not a clip address has no position, so the caller can
        // fall back instead of inventing one.
        assert_eq!(clip_position_label("/composition/columns/2/connect"), None);
        assert_eq!(clip_position_label("/composition/layers/1/video/opacity"), None);
        assert_eq!(clip_position_label("/composition/layers/x/clips/1/connect"), None);
    }

    #[test]
    fn an_inbound_connect_cue_is_named_by_position_not_by_the_avc_file() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let id = p.cue_for_inbound_connect(
            &song, "/composition/layers/2/clips/5/connect", Some("3D sóng")).unwrap();
        assert_eq!(p.cues[&id].name, "Layer 2 · Clip 5");
    }

    #[test]
    fn a_record_lane_header_is_its_row_id() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let key = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 16);
        let row = p.midi_row_for(&song, &key).unwrap();
        let t = p.folders[0].tracks.iter().find(|t| t.id == row).unwrap();
        assert_eq!(t.name, row.to_uppercase(), "the header is R3, not R3 E0");
        assert!(!t.name.contains(' '), "no control name in the header");
    }

    #[test]
    fn an_old_lane_header_with_a_note_name_is_normalised_on_load() {
        let mut p = Project::new("t");
        let i = p.folders[0].tracks.iter().position(|t| t.kind == crate::model::TrackKind::Record).unwrap();
        p.folders[0].tracks[i].name = "R1 E0".into();
        assert!(p.normalise_record_lane_names());
        assert_eq!(p.folders[0].tracks[i].name, "R1");
        assert!(!p.normalise_record_lane_names(), "a second pass changes nothing");
    }

    #[test]
    fn a_clip_already_bound_to_a_key_is_found_by_its_address() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let mut cue = crate::model::Cue::new("k1", "MIDI E0 (16) · ch1");
        cue.folder_id = Some(song);
        cue.osc_address = "/composition/layers/1/clips/2/connect".into();
        p.cues.insert("k1".into(), cue);
        assert_eq!(p.cue_for_address("/composition/layers/1/clips/2/connect").map(|c| c.id.as_str()),
                   Some("k1"));
        assert!(p.cue_for_address("/composition/layers/1/clips/9/connect").is_none());
        assert!(p.cue_for_address("").is_none(), "an empty address matches nothing");
    }

    #[test]
    fn the_auto_cue_made_from_an_echo_is_dropped_when_a_key_claims_the_address() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        // The echo arrives while the key is being taught, so the auto cue is made.
        let auto = p.cue_for_inbound_connect(
            &song, "/composition/layers/1/clips/2/connect", Some("Clip 2")).unwrap();
        assert!(p.cues[&auto].auto_created);
        // The bind then lands on the keyed cue.
        let key = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 16);
        let mut keyed = crate::model::Cue::new("midi-cue", "MIDI E0 (16) · ch1");
        keyed.folder_id = Some(song.clone());
        keyed.midi_key = Some(key);
        p.cues.insert("midi-cue".into(), keyed);
        p.folders[0].children.push("midi-cue".into());

        let dropped = p.drop_auto_cue_for_address(
            "midi-cue", "/composition/layers/1/clips/2/connect");
        assert_eq!(dropped.as_deref(), Some(auto.as_str()),
                   "the echo's stand-alone cue is a duplicate, not a second binding");
        assert!(!p.cues.contains_key(&auto));
        assert!(p.cues.contains_key("midi-cue"), "the keyed cue is kept");
        assert!(!p.folders[0].children.iter().any(|c| c == &auto),
               "and it leaves the song's list");
        assert!(p.validate().is_ok(), "no dangling reference is left behind");
    }

    #[test]
    fn a_hand_made_cue_sharing_the_address_survives_a_bind() {
        // The operator's own cue may live on a V lane and answer the same address as
        // a keyed recording cue. It is their work: only the cue this app invented
        // for the echo may be removed.
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let mut hand = crate::model::Cue::new("hand", "My clip");
        hand.folder_id = Some(song.clone());
        hand.osc_address = "/composition/layers/1/clips/2/connect".into();
        hand.midi_track = Some("v1".into());
        p.cues.insert("hand".into(), hand);
        let auto = p.cue_for_inbound_connect(
            &song, "/composition/layers/1/clips/2/connect", None).unwrap();
        // The auto call reused nothing, because `hand` is not auto and the lookup
        // is by address: it returns the hand-made cue, so no auto cue is made.
        assert_eq!(auto, "hand", "an existing cue answers the echo");
        assert_eq!(p.cues.len(), 1);
    }

    #[test]
    fn a_cue_the_operator_made_is_never_dropped_as_a_duplicate() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let mut hand = crate::model::Cue::new("hand", "My clip");
        hand.folder_id = Some(song.clone());
        hand.osc_address = "/composition/layers/1/clips/2/connect".into();
        p.cues.insert("hand".into(), hand);
        assert!(p.drop_auto_cue_for_address(
            "other", "/composition/layers/1/clips/2/connect").is_none(),
            "only cues this app created for an echo may be removed");
        assert!(p.cues.contains_key("hand"));
    }

    /// Test 10: a press on a cue that already has an address must not put it back
    /// into learning, or the next clip the operator clicks would take the binding.
    #[test]
    fn a_press_never_reopens_learning_for_a_cue_that_has_an_address() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let key = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 60);
        let mut cue = crate::model::Cue::new("c1", "C4");
        cue.folder_id = Some(song.clone());
        cue.midi_key = Some(key.clone());
        p.cues.insert("c1".into(), cue);
        assert!(p.cue_needing_learn(&song, &key).is_some(), "unbound: learning may start");
        p.cues.get_mut("c1").unwrap().osc_address =
            "/composition/layers/1/clips/2/connect".into();
        assert!(p.cue_needing_learn(&song, &key).is_none(),
                "a mapped cue is never reopened by a press");
        p.cues.get_mut("c1").unwrap().osc_address = String::new();
        assert!(p.cue_needing_learn(&song, &key).is_some(), "clearing the address re-arms it");
    }

    #[test]
    fn a_v5_document_loads_without_the_new_cue_fields() {
        let json = serde_json::json!({
            "schema_version": 5, "name": "t", "rate": {"num": 30, "den": 1},
            "active_folder_id": "main",
            "folders": [{"id": "main", "name": "Chính", "children": [], "tracks": []}],
            "cues": {"c1": {"id": "c1", "folder_id": "main", "name": "OPENING"}},
            "instances": {}
        });
        let p: Project = serde_json::from_value(json).unwrap();
        let c = p.cues.get("c1").unwrap();
        assert!(c.midi_key.is_none());
        assert!(c.midi_track.is_none());
        assert_eq!(c.length_source, crate::model::cue::LengthSource::Default);
        assert_eq!(c.mode_source, crate::model::cue::ModeSource::Default);
    }

    #[test]
    fn legacy_captures_become_cues_and_instances_once() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let key = crate::model::midi_capture::MidiControlKey::new(
            "K", 1, crate::model::midi_capture::MidiControlKind::Note, 60);
        let lane = p.midi_lane_for(&song, &key).unwrap();
        p.midi_captures.push(crate::model::midi_capture::MidiCapture {
            id: "mc-1".into(), lane_id: lane.clone(), folder_id: song.clone(),
            start_frame: 30, duration_frames: 15, value_start: 100, value_end: 0,
            channel: 1, kind: crate::model::midi_capture::MidiControlKind::Note,
            recorded_at_frame: 30,
        });
        p.migrate_midi_captures();
        assert_eq!(p.cues.values().filter(|c| c.midi_key.is_some()).count(), 1);
        assert_eq!(p.instances.values().filter(|i| i.recorded).count(), 1);
        let i = p.instances.values().find(|i| i.recorded).unwrap();
        assert_eq!((i.start_frame, i.duration_frames), (30, 15));
        let c = p.cues.values().find(|c| c.midi_key.is_some()).unwrap();
        assert_eq!(c.name, "MIDI C4 (60) \u{00b7} ch1");
        // second run is a no-op
        p.migrate_midi_captures();
        assert_eq!(p.instances.values().filter(|i| i.recorded).count(), 1);
    }

    #[test]
    fn env_points_clamp_to_the_unit_range() {
        let p = crate::model::instance::EnvPoint::clamped(5, 4000);
        assert_eq!(p, crate::model::instance::EnvPoint { at: 5, value_milli: 1000 });
        let p = crate::model::instance::EnvPoint::clamped(5, 9000);
        assert_eq!(p.value_milli, 1000);
    }
}
