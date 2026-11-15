//! Cue *instance*: one appearance of a cue on a song's timeline.
//!
//! A cue is a reusable definition owned by exactly one song. The instances are
//! what the timeline shows, what the scheduler fires, and what carries the
//! per-appearance data. The split exists because the same cue may be dropped on
//! the timeline many times with a different start, length, lane, mode and
//! arguments — but renaming it once must rename every appearance.
//!
//! Shared (read from the owning `Cue`, never copied here):
//!   name, osc_address, color.
//!
//! Private (copied once from the cue when the instance is created, then owned by
//! the instance for the rest of its life):
//!   start_frame, duration_frames, track, args, mode, enabled, protocol.

use serde::{Deserialize, Serialize};

use super::cue::{Cue, CueMode, OscArg, Protocol};
use super::timeline::FolderId;

pub type InstanceId = String;

fn default_true() -> bool { true }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueInstance {
    pub id: InstanceId,
    /// The song this appearance belongs to. Must equal the cue's folder.
    pub folder_id: FolderId,
    pub cue_id: String,
    #[serde(default)]
    pub start_frame: u64,
    #[serde(default)]
    pub duration_frames: u64,
    /// Lane id: v1, v2, v3 or r1. Audio lanes are never valid here.
    #[serde(default)]
    pub track: String,
    #[serde(default)]
    pub args: Vec<OscArg>,
    #[serde(default)]
    pub mode: CueMode,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub protocol: Protocol,
    /// True when this appearance is hidden from output ("Ẩn clip"). Hidden
    /// appearances are still drawn on the timeline, greyed and hatched, and they
    /// still occupy time — they simply never emit. Independent of `enabled`: the
    /// cue's own switch gates every appearance, this one only gates itself.
    #[serde(default)]
    pub hidden: bool,
}

impl CueInstance {
    /// Create an instance seeded from the cue's defaults.
    ///
    /// The defaults are the cue's own values (what the Inspector calls
    /// "default duration/args/mode/…"): editing them later changes only
    /// instances created afterwards, because everything is copied here.
    pub fn from_cue(id: impl Into<String>, cue: &Cue, start_frame: u64, track: impl Into<String>) -> Self {
        CueInstance {
            id: id.into(),
            folder_id: cue.folder_id.clone().unwrap_or_default(),
            cue_id: cue.id.clone(),
            start_frame,
            duration_frames: cue.default_duration_frames.max(1),
            track: track.into(),
            args: cue.default_args.clone(),
            mode: cue.default_mode,
            enabled: cue.default_enabled,
            protocol: cue.default_protocol,
            hidden: false,
        }
    }

    pub fn end_frame(&self) -> u64 {
        self.start_frame.saturating_add(self.duration_frames)
    }

    /// Output happens only when this instance is enabled, is on a cue lane, and
    /// the owning cue actually targets something.
    pub fn is_emitting(&self, cue: &Cue) -> bool {
        self.enabled
            && !self.hidden
            && cue.enabled
            && is_cue_lane(&self.track)
            && !cue.osc_address.trim().is_empty()
    }
}

/// Whether a lane id is `<letter><digits>` with the given kind letter.
///
/// Lanes are created at runtime by the +V / +A / +R buttons, so the predicates
/// cannot enumerate fixed ids like `v1`: they classify by kind instead.
fn is_lane_of(track: &str, kinds: &[char]) -> bool {
    let t = track.trim();
    let mut chars = t.chars();
    let Some(kind) = chars.next() else { return false };
    if !kinds.contains(&kind.to_ascii_lowercase()) { return false; }
    let rest: String = chars.collect();
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// True for the lanes that accept cue instances: V* and R*. A* is audio-only.
pub fn is_cue_lane(track: &str) -> bool {
    is_lane_of(track, &['v', 'r'])
}

/// True for the lanes that accept audio clips: A* only.
pub fn is_audio_lane(track: &str) -> bool {
    is_lane_of(track, &['a'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::Cue;

    fn cue_in(folder: &str) -> Cue {
        let mut c = Cue::new("q1", "OPENING");
        c.folder_id = Some(folder.to_string());
        c.osc_address = "/composition/layers/1/clips/1/connect".into();
        c
    }

    #[test]
    fn instance_copies_private_fields_from_cue() {
        let mut c = cue_in("b1");
        c.default_duration_frames = 120;
        c.default_args = vec![OscArg::Int(7)];
        c.default_mode = CueMode::Hold;
        c.default_enabled = false;
        let i = CueInstance::from_cue("i1", &c, 45, "v2");
        assert_eq!(i.start_frame, 45);
        assert_eq!(i.duration_frames, 120);
        assert_eq!(i.track, "v2");
        assert_eq!(i.args, vec![OscArg::Int(7)]);
        assert_eq!(i.mode, CueMode::Hold);
        assert!(!i.enabled);
        assert_eq!(i.folder_id, "b1");
        assert_eq!(i.cue_id, "q1");
    }

    #[test]
    fn editing_the_cue_after_creation_does_not_change_the_instance() {
        let c = cue_in("b1");
        let i = CueInstance::from_cue("i1", &c, 0, "v1");
        let mut later = c.clone();
        later.default_duration_frames = 999;
        later.default_args = vec![OscArg::Float(0.5)];
        assert_eq!(i.duration_frames, 90, "instance keeps the duration it was born with");
        assert_eq!(i.args, vec![OscArg::Int(1)]);
    }

    #[test]
    fn shared_fields_are_read_through_the_cue_not_stored() {
        // Renaming the cue changes what every appearance displays, because the
        // instance holds only `cue_id`; there is no name copy to drift.
        let c = cue_in("b1");
        let i = CueInstance::from_cue("i1", &c, 10, "v3");
        let json = serde_json::to_value(&i).unwrap();
        assert!(json.get("name").is_none(), "instance must not cache the shared name");
        assert!(json.get("osc_address").is_none(), "instance must not cache the shared address");
        assert!(json.get("color").is_none(), "instance must not cache the shared colour");
    }

    #[test]
    fn instance_roundtrips_through_json() {
        let c = cue_in("b1");
        let i = CueInstance::from_cue("i1", &c, 12, "r1");
        let j = serde_json::to_string(&i).unwrap();
        let back: CueInstance = serde_json::from_str(&j).unwrap();
        assert_eq!(i, back);
    }

    #[test]
    fn end_frame_saturates() {
        let c = cue_in("b1");
        let mut i = CueInstance::from_cue("i1", &c, u64::MAX - 5, "v1");
        i.duration_frames = 100;
        assert_eq!(i.end_frame(), u64::MAX);
    }

    #[test]
    fn cue_lanes_and_audio_lanes_are_disjoint() {
        for t in ["v1", "v2", "v3", "r1", "V2", "R1", "v4", "r2", "V12"] {
            assert!(is_cue_lane(t), "{t} accepts cues");
            assert!(!is_audio_lane(t), "{t} rejects audio");
        }
        for t in ["a1", "a2", "A9"] {
            assert!(is_audio_lane(t), "{t} accepts audio");
            assert!(!is_cue_lane(t), "{t} must never accept a cue instance");
        }
    }

    #[test]
    fn arbitrary_ids_are_not_lanes() {
        for t in ["", "v", "a", "vv1", "1v", "layer-1", "v1x"] {
            assert!(!is_cue_lane(t), "{t:?} must not be treated as a cue lane");
            assert!(!is_audio_lane(t), "{t:?} must not be treated as an audio lane");
        }
    }

    #[test]
    fn emitting_needs_an_address_and_an_enabled_instance() {
        let mut c = cue_in("b1");
        let mut i = CueInstance::from_cue("i1", &c, 0, "v1");
        assert!(i.is_emitting(&c));
        i.enabled = false;
        assert!(!i.is_emitting(&c));
        i.enabled = true;
        i.track = "a1".into();
        assert!(!i.is_emitting(&c), "a cue on an audio lane cannot emit");
        i.track = "v1".into();
        c.osc_address.clear();
        assert!(!i.is_emitting(&c), "an empty address must never emit");
    }

    #[test]
    fn duration_is_never_zero_even_if_the_cue_says_so() {
        let mut c = cue_in("b1");
        c.default_duration_frames = 0;
        let i = CueInstance::from_cue("i1", &c, 0, "v1");
        assert_eq!(i.duration_frames, 1);
    }
}
