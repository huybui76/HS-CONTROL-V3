//! Timeline editing operations on the project model.
//!
//! Model first, interface later: everything here is a pure function of a
//! `Project` and returns a new value, so every operation is testable without a
//! UI, a device or a Tauri command.
//!
//! Three rules this module exists to enforce:
//!   1. an edit never invents or drops an object id;
//!   2. trimming audio updates the SOURCE-IN as well as the timeline position;
//!   3. a cue is an instant event and is never given clip semantics.

use crate::model::cue::Cue;
use crate::model::project::Project;
use crate::model::timeline::Clip;

/// Smallest clip a trim may produce, in frames.
pub const MIN_CLIP_FRAMES: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    UnknownClip(String),
    UnknownTrack(String),
    /// The clip references a cue or media that no longer exists.
    DanglingReference(String),
    /// A trim that would leave nothing playable.
    EmptyResult,
    /// Trim of an instant-event cue (not allowed by specification).
    CueIsAnEvent(String),
    /// A move onto a track of the wrong kind.
    IncompatibleTrack { clip: String, track: String },
    EmptySelection,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::UnknownClip(id) => write!(f, "unknown clip {id}"),
            EditError::UnknownTrack(id) => write!(f, "unknown track {id}"),
            EditError::DanglingReference(id) => write!(f, "clip {id} references missing data"),
            EditError::EmptyResult => write!(f, "operation would leave nothing playable"),
            EditError::CueIsAnEvent(id) => write!(f, "cue {id} is an instant event, not a clip"),
            EditError::IncompatibleTrack { clip, track } => {
                write!(f, "clip {clip} cannot move to track {track}")
            }
            EditError::EmptySelection => write!(f, "nothing selected"),
        }
    }
}

/// Which edge of a clip is being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

/// Result of trimming: the new clip plus the frames that were removed from each end.
#[derive(Debug, Clone, PartialEq)]
pub struct TrimResult {
    pub clip: Clip,
    /// Timeline frames removed from the left (source-in advanced by this much).
    pub trimmed_left: u64,
    /// Timeline frames removed from the right.
    pub trimmed_right: u64,
}

fn find_track_kind(p: &Project, track: &str) -> Option<crate::model::timeline::TrackKind> {
    for f in &p.folders {
        for t in &f.tracks {
            if t.id == track {
                return Some(t.kind);
            }
        }
    }
    None
}

fn track_locked(p: &Project, track: &str) -> bool {
    for f in &p.folders {
        for t in &f.tracks {
            if t.id == track {
                return t.locked;
            }
        }
    }
    false
}

/// Trim one edge of a clip.
///
/// `new_timeline_frame` is where the dragged edge should land, in timeline frames.
///
/// * LEFT trim moves `start_frame` and advances `audio_offset_secs` by the same
///   amount, so the audio content under the remaining part does not shift. Without
///   this the clip would keep playing from its original source-in and every left
///   trim would slide the audio.
/// * RIGHT trim only changes `duration_frames`.
///
/// A cue clip is an instant event and is rejected.
pub fn trim_clip(
    p: &Project,
    clip_id: &str,
    edge: Edge,
    new_timeline_frame: u64,
    fps: f64,
) -> Result<TrimResult, EditError> {
    let clip = p.clips.get(clip_id).ok_or_else(|| EditError::UnknownClip(clip_id.into()))?;
    if clip.cue_id.is_some() {
        return Err(EditError::CueIsAnEvent(clip_id.into()));
    }
    if track_locked(p, &clip.track) {
        return Err(EditError::IncompatibleTrack {
            clip: clip_id.into(),
            track: format!("{} (locked)", clip.track),
        });
    }

    let old_start = clip.start_frame;
    let old_dur = clip.duration_frames;
    let old_end = old_start.saturating_add(old_dur);

    let mut out = clip.clone();
    let mut trimmed_left = 0u64;
    let mut trimmed_right = 0u64;

    match edge {
        Edge::Left => {
            // the left edge may not pass the right edge minus one frame
            let max_left = old_end.saturating_sub(MIN_CLIP_FRAMES);
            let new_start = new_timeline_frame.min(max_left);
            if new_start == old_start {
                return Ok(TrimResult { clip: out, trimmed_left: 0, trimmed_right: 0 });
            }
            if new_start > old_start {
                // trimming inwards: source-in advances, duration shrinks
                let removed = new_start - old_start;
                trimmed_left = removed;
                out.start_frame = new_start;
                out.duration_frames = old_dur.saturating_sub(removed);
                if out.duration_frames < MIN_CLIP_FRAMES {
                    return Err(EditError::EmptyResult);
                }
                // Move the source-in so the audio under the remaining part stays put.
                // Source-in advances by exactly the time removed from the left, so
                // the audio under the remaining part stays on the same sample.
                let delta_secs = removed as f64 / fps.max(1.0);
                out.audio_offset_secs = (out.audio_offset_secs + delta_secs).max(0.0);
            } else {
                // extending leftwards: source-in moves back, clamped at zero
                let added = old_start - new_start;
                let back = (added as f64 / fps.max(1.0)).min(out.audio_offset_secs);
                let actual_back_frames = (back * fps.max(1.0)).round() as u64;
                if actual_back_frames == 0 {
                    return Ok(TrimResult { clip: out, trimmed_left: 0, trimmed_right: 0 });
                }
                out.start_frame = old_start - actual_back_frames;
                out.duration_frames = old_dur + actual_back_frames;
                out.audio_offset_secs = (out.audio_offset_secs - back).max(0.0);
                trimmed_left = actual_back_frames;
            }
        }
        Edge::Right => {
            if new_timeline_frame <= old_start {
                return Err(EditError::EmptyResult);
            }
            let new_dur = new_timeline_frame - old_start;
            if new_dur == old_dur {
                return Ok(TrimResult { clip: out, trimmed_left: 0, trimmed_right: 0 });
            }
            if new_dur < old_dur {
                trimmed_right = old_dur - new_dur;
            }
            if new_dur < MIN_CLIP_FRAMES {
                return Err(EditError::EmptyResult);
            }
            out.duration_frames = new_dur;
        }
    }

    Ok(TrimResult { clip: out, trimmed_left, trimmed_right })
}

/// Move a clip, keeping its duration and source-in.
pub fn move_clip(p: &Project, clip_id: &str, new_start: u64, track: Option<&str>)
    -> Result<Clip, EditError>
{
    let clip = p.clips.get(clip_id).ok_or_else(|| EditError::UnknownClip(clip_id.into()))?;
    let mut out = clip.clone();
    if let Some(t) = track {
        let cur_kind = find_track_kind(p, &clip.track);
        let new_kind = find_track_kind(p, t).ok_or_else(|| EditError::UnknownTrack(t.into()))?;
        if cur_kind.is_some() && cur_kind != Some(new_kind) {
            return Err(EditError::IncompatibleTrack {
                clip: clip_id.into(),
                track: t.into(),
            });
        }
        if track_locked(p, t) {
            return Err(EditError::IncompatibleTrack { clip: clip_id.into(), track: t.into() });
        }
        out.track = t.to_string();
    }
    out.start_frame = new_start;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Rate;

    fn proj() -> Project {
        let mut p = Project::new("edit");
        p.rate = Rate::FPS_30;
        p
    }

    fn audio_clip(id: &str, start: u64, dur: u64) -> Clip {
        let mut c = Clip::new(id, "a1", start, dur);
        c.media_id = Some("m1".into());
        c
    }

    fn cue_clip(id: &str, start: u64) -> Clip {
        let mut c = Clip::new(id, "v1", start, 0);
        c.cue_id = Some("c1".into());
        c
    }

    #[test]
    fn right_trim_shrinks_duration_only() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 90));
        let r = trim_clip(&p, "x", Edge::Right, 160, 30.0).unwrap();
        assert_eq!(r.clip.start_frame, 100, "start must not move");
        assert_eq!(r.clip.duration_frames, 60);
        assert_eq!(r.trimmed_right, 30);
        assert_eq!(r.clip.audio_offset_secs, 0.0, "right trim must not move source-in");
    }

    #[test]
    fn right_trim_extends_duration() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 30));
        let r = trim_clip(&p, "x", Edge::Right, 200, 30.0).unwrap();
        assert_eq!(r.clip.duration_frames, 100);
        assert_eq!(r.clip.start_frame, 100);
    }

    #[test]
    fn right_trim_to_zero_is_rejected() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 30));
        assert_eq!(trim_clip(&p, "x", Edge::Right, 100, 30.0), Err(EditError::EmptyResult));
        assert_eq!(trim_clip(&p, "x", Edge::Right, 90, 30.0), Err(EditError::EmptyResult));
    }

    #[test]
    fn right_trim_never_below_minimum() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 30));
        let r = trim_clip(&p, "x", Edge::Right, 101, 30.0).unwrap();
        assert_eq!(r.clip.duration_frames, 1);
        assert!(r.clip.duration_frames >= MIN_CLIP_FRAMES);
    }

    #[test]
    fn left_trim_advances_source_in_by_exactly_the_removed_time() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 300, 150));
        // trim 60 frames (2 s at 30 fps) inwards
        let r = trim_clip(&p, "x", Edge::Left, 360, 30.0).unwrap();
        assert_eq!(r.clip.start_frame, 360);
        assert_eq!(r.clip.duration_frames, 90);
        assert_eq!(r.trimmed_left, 60);
        assert!((r.clip.audio_offset_secs - 2.0).abs() < 1e-9,
                "source-in must advance by 2 s, got {}", r.clip.audio_offset_secs);
    }

    #[test]
    fn left_trim_cannot_pass_the_right_edge() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 30));
        let r = trim_clip(&p, "x", Edge::Left, 999, 30.0).unwrap();
        assert_eq!(r.clip.duration_frames, 1, "clamped to one frame");
        assert_eq!(r.clip.start_frame, 129);
    }

    #[test]
    fn left_extend_is_clamped_by_the_available_source() {
        let mut p = proj();
        let mut c = audio_clip("x", 300, 60);
        c.audio_offset_secs = 0.0;   // nothing before the start to reveal
        p.clips.insert("x".into(), c);
        let r = trim_clip(&p, "x", Edge::Left, 200, 30.0).unwrap();
        assert_eq!(r.clip.start_frame, 300, "cannot reveal audio that does not exist");
        assert_eq!(r.clip.duration_frames, 60);
    }

    #[test]
    fn left_extend_uses_available_source_offset() {
        let mut p = proj();
        let mut c = audio_clip("x", 300, 60);
        c.audio_offset_secs = 1.0;   // 1 s of source before the visible start
        p.clips.insert("x".into(), c);
        let r = trim_clip(&p, "x", Edge::Left, 200, 30.0).unwrap();
        assert_eq!(r.clip.start_frame, 270, "1 s = 30 frames earlier");
        assert_eq!(r.clip.duration_frames, 90);
        assert!(r.clip.audio_offset_secs.abs() < 1e-9);
    }

    #[test]
    fn trimming_a_cue_clip_is_rejected() {
        let mut p = proj();
        p.clips.insert("e".into(), cue_clip("e", 50));
        assert_eq!(trim_clip(&p, "e", Edge::Right, 80, 30.0),
                   Err(EditError::CueIsAnEvent("e".into())));
        assert_eq!(trim_clip(&p, "e", Edge::Left, 40, 30.0),
                   Err(EditError::CueIsAnEvent("e".into())));
    }

    #[test]
    fn trimming_an_unknown_clip_is_rejected() {
        let p = proj();
        assert_eq!(trim_clip(&p, "nope", Edge::Right, 10, 30.0),
                   Err(EditError::UnknownClip("nope".into())));
    }

    #[test]
    fn trim_does_not_touch_other_clips() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 90));
        p.clips.insert("y".into(), audio_clip("y", 500, 40));
        let before = p.clips.get("y").cloned().unwrap();
        let r = trim_clip(&p, "x", Edge::Left, 130, 30.0).unwrap();
        let mut p2 = p.clone();
        p2.clips.insert("x".into(), r.clip);
        assert_eq!(p2.clips.get("y").unwrap(), &before, "trim of x must not disturb y");
    }

    #[test]
    fn move_clip_keeps_duration_and_source_in() {
        let mut p = proj();
        let mut c = audio_clip("x", 100, 90);
        c.audio_offset_secs = 1.5;
        p.clips.insert("x".into(), c);
        let m = move_clip(&p, "x", 400, None).unwrap();
        assert_eq!(m.start_frame, 400);
        assert_eq!(m.duration_frames, 90);
        assert_eq!(m.audio_offset_secs, 1.5);
    }

    #[test]
    fn move_clip_rejects_an_unknown_track() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 90));
        assert_eq!(move_clip(&p, "x", 0, Some("nope")).unwrap_err(),
                   EditError::UnknownTrack("nope".into()));
    }

    #[test]
    fn move_clip_rejects_a_track_of_the_wrong_kind() {
        // an audio clip may not land on a video track
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 90));
        let e = move_clip(&p, "x", 0, Some("v1")).unwrap_err();
        assert!(matches!(e, EditError::IncompatibleTrack { .. }), "got {e:?}");
    }
}
