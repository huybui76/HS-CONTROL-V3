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
}

impl Folder {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Folder {
            id: id.into(),
            name: name.into(),
            color: String::new(),
            offset_frames: 0,
            children: Vec::new(),
            tracks: Vec::new(),
        }
    }

    /// The reference's default layout: three video tracks then one audio track.
    pub fn with_default_tracks(mut self) -> Self {
        self.tracks.push(Track::new("v3", "V3", TrackKind::Video));
        self.tracks.push(Track::new("v2", "V2", TrackKind::Video));
        self.tracks.push(Track::new("v1", "V1", TrackKind::Video));
        self.tracks.push(Track::new("a1", "A1", TrackKind::Audio));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: ClipId,
    pub track: TrackId,
    pub start_frame: u64,
    #[serde(default)]
    pub duration_frames: u64,
    /// Exactly one of these is set.
    #[serde(default)]
    pub cue_id: Option<String>,
    /// Reference to a media entry; media itself lives outside the document.
    #[serde(default)]
    pub media_id: Option<String>,
    #[serde(default)]
    pub audio_offset_secs: f64,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub hidden: bool,
}

impl Clip {
    pub fn new(id: impl Into<String>, track: impl Into<String>, start_frame: u64, duration_frames: u64) -> Self {
        Clip {
            id: id.into(),
            track: track.into(),
            start_frame,
            duration_frames,
            cue_id: None,
            media_id: None,
            audio_offset_secs: 0.0,
            note: String::new(),
            hidden: false,
        }
    }
    pub fn end_frame(&self) -> u64 {
        self.start_frame.saturating_add(self.duration_frames)
    }
    pub fn is_cue(&self) -> bool { self.cue_id.is_some() }
    pub fn is_audio(&self) -> bool { self.media_id.is_some() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_folder_has_reference_track_layout() {
        let f = Folder::new("f1", "Chính").with_default_tracks();
        let names: Vec<&str> = f.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["V3", "V2", "V1", "A1"]);
        assert_eq!(f.tracks[0].kind, TrackKind::Video);
        assert_eq!(f.tracks[3].kind, TrackKind::Audio);
    }

    #[test]
    fn track_kind_serialises_lowercase() {
        assert_eq!(serde_json::to_string(&TrackKind::Audio).unwrap(), "\"audio\"");
        assert_eq!(serde_json::to_string(&TrackKind::Video).unwrap(), "\"video\"");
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
}
