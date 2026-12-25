use serde::{Deserialize, Serialize};

pub type FolderId = String;
pub type TrackId = String;
pub type ClipId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    #[default]
    Video,
    Audio,
    /// Record lane (R1). Reserved for MIDI/OSC capture; cues may live here,
    /// audio may not.
    Record,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    #[serde(default)]
    pub kind: TrackKind,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub gain_db: f32,
}

impl Track {
    pub fn new(id: impl Into<String>, name: impl Into<String>, kind: TrackKind) -> Self {
        Track { id: id.into(), name: name.into(), kind, locked: false, muted: false, gain_db: 0.0 }
    }
}

/// A folder is a song/show section that owns its own timeline and cue order.
/// This mirrors the verified reference model (folders own tracks *and* cue order).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit_locked: bool,
    pub id: FolderId,
    pub name: String,
    #[serde(default)]
    pub color: String,
    /// Timecode offset applied when this folder starts.
    #[serde(default)]
    pub offset_frames: u64,
    /// Ordered cue ids.
    #[serde(default)]
    pub children: Vec<String>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// Song-level gate for inbound OSC ("OSC: TẮT / BẬT" in the cue panel).
    /// Off by default: a song never reacts to the network until the operator
    /// turns it on for that song.
    #[serde(default)]
    pub osc_in_enabled: bool,
    /// Song-level "AUTO TRIGGER": an inbound OSC message whose address equals a
    /// cue's address fires that cue. Off by default, and only meaningful while
    /// `osc_in_enabled` is on.
    #[serde(default)]
    pub auto_trigger: bool,
}

impl Folder {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Folder {
            edit_locked: false,
            id: id.into(),
            name: name.into(),
            color: String::new(),
            offset_frames: 0,
            children: Vec::new(),
            tracks: Vec::new(),
            osc_in_enabled: false,
            auto_trigger: false,
        }
    }

    /// Legacy projects may only have a project-wide timecode offset.
    pub fn timecode_offset(&self, legacy_offset: u64) -> u64 {
        if self.offset_frames == 0 { legacy_offset } else { self.offset_frames }
    }

    /// The reference's default layout: three video tracks, one audio track, and
    /// the record lane reserved for MIDI / OSC capture.
    pub fn with_default_tracks(mut self) -> Self {
        self.tracks.push(Track::new("v3", "V3", TrackKind::Video));
        self.tracks.push(Track::new("v2", "V2", TrackKind::Video));
        self.tracks.push(Track::new("v1", "V1", TrackKind::Video));
        self.tracks.push(Track::new("a1", "A1", TrackKind::Audio));
        self.tracks.push(Track::new("r1", "R1", TrackKind::Record));
        self
    }
}

impl Folder {
    /// Create a lane of the given kind at its group's proper place.
    ///
    /// Video lanes go on top (the newest is the highest layer, matching how video
    /// compositing works); audio and record lanes append at the end of their own
    /// group so the three groups never interleave.
    pub fn add_lane(&mut self, kind: TrackKind) -> Result<String, String> {
        let letter = match kind {
            TrackKind::Video => 'v',
            TrackKind::Audio => 'a',
            TrackKind::Record => 'r',
        };
        // Next number within the whole folder, so ids stay unique even if a lane
        // was deleted earlier.
        let mut next = 1u32;
        while self.tracks.iter().any(|t| t.id == format!("{letter}{next}")) { next += 1; }
        let id = format!("{letter}{next}");
        let track = Track::new(&id, id.to_uppercase(), kind);
        match kind {
            TrackKind::Video => self.tracks.insert(0, track),
            TrackKind::Audio => {
                let at = self.tracks.iter().rposition(|t| t.kind == TrackKind::Audio)
                    .map(|i| i + 1)
                    .unwrap_or_else(|| self.tracks.iter().position(|t| t.kind == TrackKind::Record)
                        .unwrap_or(self.tracks.len()));
                self.tracks.insert(at, track);
            }
            TrackKind::Record => self.tracks.push(track),
        }
        Ok(id)
    }

    /// Remove a lane. Returns false when the lane does not exist.
    ///
    /// Refuses to remove the last lane: the timeline always needs somewhere to
    /// put items.
    pub fn remove_lane(&mut self, id: &str) -> bool {
        if self.tracks.len() <= 1 { return false; }
        let Some(pos) = self.tracks.iter().position(|t| t.id == id) else { return false };
        self.tracks.remove(pos);
        true
    }

    pub fn set_lane_locked(&mut self, id: &str, locked: bool) -> bool {
        match self.tracks.iter_mut().find(|t| t.id == id) {
            Some(t) => { t.locked = locked; true }
            None => false,
        }
    }

    pub fn is_lane_locked(&self, id: &str) -> bool {
        self.tracks.iter().find(|t| t.id == id).map(|t| t.locked).unwrap_or(false)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: ClipId,
    pub track: TrackId,
    /// The song this audio appearance belongs to. Empty is only tolerated in
    /// documents written before v3, where migration fills it in.
    #[serde(default)]
    pub folder_id: Option<FolderId>,
    pub start_frame: u64,
    /// Derived length on the timeline. Kept for compatibility; the authoritative
    /// range is `source_in_secs ..= source_out_secs`.
    #[serde(default)]
    pub duration_frames: u64,
    /// Legacy: cue clips were the pre-v3 way of placing a cue on the timeline.
    /// New documents never write this; `CueInstance` is the only path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue_id: Option<String>,
    /// Reference to a media entry; media itself lives outside the document.
    #[serde(default)]
    pub media_id: Option<String>,
    /// Source in-point, in seconds into the media file.
    #[serde(default, alias = "audio_offset_secs")]
    pub source_in_secs: f64,
    /// Per-appearance trim. Omit unity to preserve old project and autosave hashes.
    #[serde(default, skip_serializing_if = "unity_db")]
    pub gain_db: f32,
    /// Source out-point, in seconds into the media file. `None` means "to the end
    /// of the file", which is what a freshly dropped clip uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_out_secs: Option<f64>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub hidden: bool,
}

fn unity_db(db: &f32) -> bool { *db == 0.0 }

impl Clip {
    pub fn new(id: impl Into<String>, track: impl Into<String>, start_frame: u64, duration_frames: u64) -> Self {
        Clip {
            id: id.into(),
            track: track.into(),
            folder_id: None,
            start_frame,
            duration_frames,
            cue_id: None,
            media_id: None,
            source_in_secs: 0.0,
            gain_db: 0.0,
            source_out_secs: None,
            note: String::new(),
            hidden: false,
        }
    }
    pub fn end_frame(&self) -> u64 {
        self.start_frame.saturating_add(self.duration_frames)
    }
    pub fn is_cue(&self) -> bool { self.cue_id.is_some() }
    pub fn is_audio(&self) -> bool { self.media_id.is_some() }

    /// Audio range in seconds, resolved against the file length when the out
    /// point is not stored explicitly.
    pub fn source_range(&self, file_secs: f64) -> (f64, f64) {
        let start = self.source_in_secs.max(0.0).min(file_secs.max(0.0));
        let end = self
            .source_out_secs
            .unwrap_or(file_secs)
            .max(start)
            .min(file_secs.max(start));
        (start, end)
    }

    /// Timeline length derived from the trimmed source range at `fps`.
    pub fn frames_for_range(&self, file_secs: f64, fps: f64) -> u64 {
        let (a, b) = self.source_range(file_secs);
        ((b - a).max(0.0) * fps).round() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_folder_has_reference_track_layout() {
        let f = Folder::new("f1", "Chính").with_default_tracks();
        let names: Vec<&str> = f.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["V3", "V2", "V1", "A1", "R1"]);
        assert_eq!(f.tracks[0].kind, TrackKind::Video);
        assert_eq!(f.tracks[3].kind, TrackKind::Audio);
        assert_eq!(f.tracks[4].kind, TrackKind::Record);
    }

    #[test]
    fn track_kind_serialises_lowercase() {
        assert_eq!(serde_json::to_string(&TrackKind::Audio).unwrap(), "\"audio\"");
        assert_eq!(serde_json::to_string(&TrackKind::Video).unwrap(), "\"video\"");
        assert_eq!(serde_json::to_string(&TrackKind::Record).unwrap(), "\"record\"");
    }

    #[test]
    fn clip_kind_detection() {
        let mut c = Clip::new("c1", "a1", 0, 100);
        assert!(!c.is_cue() && !c.is_audio());
        c.cue_id = Some("q".into());
        assert!(c.is_cue() && !c.is_audio());
        let mut m = Clip::new("c2", "a1", 0, 100);
        m.media_id = Some("m".into());
        assert!(m.is_audio() && !m.is_cue());
    }

    #[test]
    fn clip_end_frame() {
        let c = Clip::new("c", "t", 50, 25);
        assert_eq!(c.end_frame(), 75);
    }

    #[test]
    fn source_range_clamps_to_the_file() {
        let mut c = Clip::new("c", "a1", 0, 0);
        c.source_in_secs = 30.0;
        c.source_out_secs = Some(999.0);
        assert_eq!(c.source_range(180.0), (30.0, 180.0));
        assert_eq!(c.frames_for_range(180.0, 30.0), 4500);
    }

    #[test]
    fn source_range_defaults_to_the_whole_file() {
        let c = Clip::new("c", "a1", 0, 0);
        assert_eq!(c.source_range(42.0), (0.0, 42.0));
    }

    #[test]
    fn an_inverted_range_collapses_instead_of_going_negative() {
        let mut c = Clip::new("c", "a1", 0, 0);
        c.source_in_secs = 50.0;
        c.source_out_secs = Some(10.0);
        let (a, b) = c.source_range(180.0);
        assert!(b >= a);
        assert_eq!(c.frames_for_range(180.0, 30.0), 0);
    }

    #[test]
    fn legacy_audio_offset_key_still_loads() {
        let v = serde_json::json!({
            "id": "c", "track": "a1", "start_frame": 0, "audio_offset_secs": 12.5
        });
        let c: Clip = serde_json::from_value(v).unwrap();
        assert_eq!(c.source_in_secs, 12.5);
    }
}

#[cfg(test)]
mod lane_management_tests {
    //! Lanes are created at runtime, so their ids cannot be hardcoded. Order is
    //! always VIDEO (newest on top) then AUDIO then RECORD, and each lane keeps a
    //! stable id that items refer to.
    use super::*;

    #[test]
    fn video_lanes_are_ordered_newest_on_top() {
        let f = Folder::new("f", "S").with_default_tracks();
        let names: Vec<&str> = f.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["V3", "V2", "V1", "A1", "R1"]);
    }

    #[test]
    fn adding_a_video_lane_puts_it_on_top_with_the_next_number() {
        let mut f = Folder::new("f", "S").with_default_tracks();
        let id = f.add_lane(TrackKind::Video).unwrap();
        assert_eq!(id, "v4");
        let names: Vec<&str> = f.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["V4", "V3", "V2", "V1", "A1", "R1"]);
        let id2 = f.add_lane(TrackKind::Video).unwrap();
        assert_eq!(id2, "v5");
        assert_eq!(f.tracks[0].name, "V5");
    }

    #[test]
    fn adding_an_audio_lane_appends_after_the_last_audio_lane() {
        let mut f = Folder::new("f", "S").with_default_tracks();
        let id = f.add_lane(TrackKind::Audio).unwrap();
        assert_eq!(id, "a2");
        let names: Vec<&str> = f.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["V3", "V2", "V1", "A1", "A2", "R1"]);
    }

    #[test]
    fn adding_a_record_lane_appends_at_the_bottom() {
        let mut f = Folder::new("f", "S").with_default_tracks();
        let id = f.add_lane(TrackKind::Record).unwrap();
        assert_eq!(id, "r2");
        assert_eq!(f.tracks.last().unwrap().name, "R2");
    }

    #[test]
    fn groups_never_interleave_however_many_lanes_are_added() {
        let mut f = Folder::new("f", "S").with_default_tracks();
        for _ in 0..3 { f.add_lane(TrackKind::Video).ok(); }
        for _ in 0..2 { f.add_lane(TrackKind::Audio).ok(); }
        for _ in 0..2 { f.add_lane(TrackKind::Record).ok(); }
        let kinds: Vec<TrackKind> = f.tracks.iter().map(|t| t.kind).collect();
        let first_audio = kinds.iter().position(|k| *k == TrackKind::Audio).unwrap();
        let first_record = kinds.iter().position(|k| *k == TrackKind::Record).unwrap();
        assert!(kinds[..first_audio].iter().all(|k| *k == TrackKind::Video),
                "everything above the audio group must be video");
        assert!(kinds[first_audio..first_record].iter().all(|k| *k == TrackKind::Audio),
                "the audio group must be contiguous");
        assert!(kinds[first_record..].iter().all(|k| *k == TrackKind::Record),
                "the record group must be contiguous");
    }

    #[test]
    fn every_lane_gets_a_unique_id() {
        let mut f = Folder::new("f", "S").with_default_tracks();
        for _ in 0..5 { f.add_lane(TrackKind::Video).ok(); }
        let mut ids: Vec<&str> = f.tracks.iter().map(|t| t.id.as_str()).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "lane ids must be unique");
    }

    #[test]
    fn new_lanes_start_unlocked() {
        let mut f = Folder::new("f", "S").with_default_tracks();
        f.add_lane(TrackKind::Video).unwrap();
        assert!(f.tracks.iter().all(|t| !t.locked), "a new lane must be editable");
    }
}
