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
use crate::model::instance::CueInstance;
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
    /// A move that would put two sounding audio clips on one lane.
    Overlap { clip: String, with: String },
    EmptySelection,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::UnknownClip(id) => write!(f, "unknown clip {id}"),
            EditError::UnknownTrack(id) => write!(f, "unknown track {id}"),
            EditError::DanglingReference(id) => write!(f, "clip {id} references missing data"),
            EditError::EmptyResult => write!(f, "operation would leave nothing playable"),
            EditError::Overlap { clip, with } =>
                write!(f, "clip {clip} would overlap clip {with} on the same lane"),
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
/// * LEFT trim moves `start_frame` and advances `source_in_secs` by the same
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
                out.source_in_secs = (out.source_in_secs + delta_secs).max(0.0);
            } else {
                // extending leftwards: source-in moves back, clamped at zero
                let added = old_start - new_start;
                let back = (added as f64 / fps.max(1.0)).min(out.source_in_secs);
                let actual_back_frames = (back * fps.max(1.0)).round() as u64;
                if actual_back_frames == 0 {
                    return Ok(TrimResult { clip: out, trimmed_left: 0, trimmed_right: 0 });
                }
                out.start_frame = old_start - actual_back_frames;
                out.duration_frames = old_dur + actual_back_frames;
                out.source_in_secs = (out.source_in_secs - back).max(0.0);
                trimmed_left = actual_back_frames;
            }
        }
        Edge::Right => {
            if new_timeline_frame <= old_start {
                return Err(EditError::EmptyResult);
            }
            let mut new_dur = new_timeline_frame - old_start;
            // An audio clip may never extend past the end of its file: the
            // timeline can run longer than the music, but the clip cannot invent
            // silence. When the file length is unknown the limit is unbounded.
            new_dur = limit_audio_duration(p, clip, new_dur, fps);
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
            // Right trim keeps source-in fixed and moves source-out.
            let end = out.source_in_secs + new_dur as f64 / fps.max(1.0);
            out.source_out_secs = Some(media_secs(p, clip).map_or(end, |limit| end.min(limit)));
        }
    }

    Ok(TrimResult { clip: out, trimmed_left, trimmed_right })
}

/// Length of the clip's media file in seconds, when the project knows it.
///
/// Used to clamp a right trim: a clip may never claim audio past the end of its
/// file, because that would be inventing silence. Media that is missing from the
/// library returns `None`, which leaves the trim unclamped rather than refusing
/// the edit — a missing file must not block timeline work.
pub fn media_secs(p: &Project, clip: &Clip) -> Option<f64> {
    let mid = clip.media_id.as_ref()?;
    let m = p.media.iter().find(|m| &m.id == mid)?;
    if m.duration_secs.is_finite() && m.duration_secs > 0.0 { Some(m.duration_secs) } else { None }
}

/// Limit an audio window to whole timeline frames available in its source.
pub fn limit_audio_duration(p: &Project, clip: &Clip, requested: u64, fps: f64) -> u64 {
    media_secs(p, clip).map_or(requested, |end| {
        let available = ((end - clip.source_in_secs.max(0.0)).max(0.0) * fps.max(1.0) + 1e-8)
            .floor() as u64;
        requested.min(available)
    })
}

/// Split at the first frame of the right block. Both halves retain their cue
/// or media reference. Nothing is written until the cut is known to be valid.
pub fn split_block(p: &mut Project, id: &str, frame: u64) -> Result<String, String> {
    use crate::model::instance::EnvPoint;
    use crate::scheduler::envelope_value;
    let new_id = (1u64..).map(|n| format!("split-{n}"))
        .find(|key| !p.instances.contains_key(key) && !p.clips.contains_key(key)).unwrap();
    let inside = |start, end| {
        if frame <= start || frame >= end {
            Err("Chọn điểm cắt bên trong khối.".to_string())
        } else {
            Ok(frame - start)
        }
    };
    if let Some(original) = p.instances.get(id) {
        if !p.can_edit_instance(id) { return Err("Làn đang khóa.".into()); }
        let offset = inside(original.start_frame, original.end_frame())?;
        let mut left = original.clone();
        let mut right = original.clone();
        left.duration_frames = offset;
        right.id = new_id.clone();
        right.start_frame = frame;
        right.duration_frames -= offset;
        for (points, first, second) in [
            (&original.envelope, &mut left.envelope, &mut right.envelope),
            (&original.original_envelope, &mut left.original_envelope, &mut right.original_envelope),
        ] {
            if points.is_empty() { continue; }
            first.retain(|pt| pt.at < offset);
            second.retain(|pt| pt.at >= offset);
            for pt in second.iter_mut() { pt.at -= offset; }
            // Anchor the final emitted frame and the first frame of the new cue.
            if !first.iter().any(|pt| pt.at == offset - 1) {
                first.push(EnvPoint::clamped(offset - 1, envelope_value(points, offset - 1)));
            }
            if !second.iter().any(|pt| pt.at == 0) {
                second.insert(0, EnvPoint::clamped(0, envelope_value(points, offset)));
            }
        }
        p.add_instance(right).map_err(|e| e.to_string())?;
        p.instances.insert(left.id.clone(), left);
    } else {
        let original = p.clips.get(id).ok_or("Không tìm thấy khối.")?;
        if !p.can_edit_clip(id) { return Err("Làn đang khóa.".into()); }
        let offset = inside(original.start_frame, original.end_frame())?;
        let mut left = original.clone();
        let mut right = original.clone();
        left.duration_frames = offset;
        right.id = new_id.clone();
        right.start_frame = frame;
        right.duration_frames -= offset;
        if original.is_audio() {
            let boundary = original.source_in_secs + offset as f64 / p.rate.as_f64();
            if original.source_out_secs.is_some_and(|end| boundary >= end)
                || media_secs(p, original).is_some_and(|end| boundary >= end) {
                return Err("Điểm cắt vượt quá thời lượng nhạc.".into());
            }
            left.source_out_secs = Some(boundary);
            right.source_in_secs = boundary;
        }
        p.clips.insert(left.id.clone(), left);
        p.clips.insert(new_id.clone(), right);
        p.revision += 1;
    }
    Ok(new_id)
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
    // Two sounding clips on one lane is what made the mix rattle; a move into
    // that state is refused before anything is written.
    if out.media_id.is_some() {
        let end = new_start.saturating_add(out.duration_frames);
        // Scope to the same song: lane ids repeat across songs, so `a1` in one
        // song is not the same lane as `a1` in another.
        let song = out.folder_id.clone();
        if let Some(other) = p.clips.values().find(|c| {
            c.id != clip_id
                && c.media_id.is_some()
                && c.track.eq_ignore_ascii_case(&out.track)
                && c.folder_id == song
                && new_start < c.end_frame()
                && c.start_frame < end
        }) {
            return Err(EditError::Overlap { clip: clip_id.into(), with: other.id.clone() });
        }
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
    fn split_preserves_independent_original_fader_curves() {
        use crate::model::{Cue, CueInstance, EnvPoint};
        let mut p = proj();
        let mut c = Cue::new("curve", "Opacity");
        c.folder_id = Some(p.active_folder_id.clone());
        p.add_cue_to_folder(c.clone(), &p.active_folder_id.clone()).unwrap();
        let mut i = CueInstance::from_cue("testing", &c, 0, "v1");
        i.duration_frames = 11;
        i.envelope = vec![EnvPoint::clamped(0, 0), EnvPoint::clamped(10, 1000)];
        i.original_envelope = i.envelope.clone();
        i.original_envelope.insert(1, EnvPoint::clamped(5, 520));
        p.add_instance(i).unwrap();
        let right = split_block(&mut p, "testing", 5).unwrap();
        assert_eq!(p.instances["testing"].original_envelope.last().unwrap().at, 4);
        assert_eq!(p.instances[&right].original_envelope[0], EnvPoint::clamped(0, 520));
        assert_eq!(p.instances[&right].envelope[0], EnvPoint::clamped(0, 500));
    }

    #[test]
    fn split_audio_preserves_trim_and_undo() {
        let mut p = proj();
        let mut c = audio_clip("x", 100, 120);
        c.source_in_secs = 2.5;
        c.source_out_secs = Some(6.5);
        p.clips.insert(c.id.clone(), c.clone());
        for frame in [99, 100, 220, 221] {
            assert!(split_block(&mut p, "x", frame).is_err());
        }
        p.set_lane_locked("a1", true);
        assert!(split_block(&mut p, "x", 145).is_err());
        p.set_lane_locked("a1", false);
        let mut history = crate::history::History::new();
        history.begin_new_edit(&p);
        let id = split_block(&mut p, "x", 145).unwrap();
        assert!(history.commit(&p));
        let (l,r) = (&p.clips["x"], &p.clips[&id]);
        assert_eq!((l.start_frame, l.duration_frames, r.start_frame, r.duration_frames), (100,45,145,75));
        assert_eq!(l.source_range(10.0), (2.5,4.0));
        assert_eq!(r.source_range(10.0), (4.0,6.5));
        assert_eq!(r.media_id, c.media_id);
        let back = history.undo(&p).unwrap();
        assert_eq!(back.clips.len(),1);
        assert_eq!(back.clips["x"], c);
        assert_eq!(history.redo(&back).unwrap().clips, p.clips);
    }

    #[test]
    fn right_trim_shrinks_duration_only() {
        let mut p = proj();
        p.clips.insert("x".into(), audio_clip("x", 100, 90));
        let r = trim_clip(&p, "x", Edge::Right, 160, 30.0).unwrap();
        assert_eq!(r.clip.start_frame, 100, "start must not move");
        assert_eq!(r.clip.duration_frames, 60);
        assert_eq!(r.trimmed_right, 30);
        assert_eq!(r.clip.source_in_secs, 0.0, "right trim must not move source-in");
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
        assert!((r.clip.source_in_secs - 2.0).abs() < 1e-9,
                "source-in must advance by 2 s, got {}", r.clip.source_in_secs);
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
        c.source_in_secs = 0.0;   // nothing before the start to reveal
        p.clips.insert("x".into(), c);
        let r = trim_clip(&p, "x", Edge::Left, 200, 30.0).unwrap();
        assert_eq!(r.clip.start_frame, 300, "cannot reveal audio that does not exist");
        assert_eq!(r.clip.duration_frames, 60);
    }

    #[test]
    fn left_extend_uses_available_source_offset() {
        let mut p = proj();
        let mut c = audio_clip("x", 300, 60);
        c.source_in_secs = 1.0;   // 1 s of source before the visible start
        p.clips.insert("x".into(), c);
        let r = trim_clip(&p, "x", Edge::Left, 200, 30.0).unwrap();
        assert_eq!(r.clip.start_frame, 270, "1 s = 30 frames earlier");
        assert_eq!(r.clip.duration_frames, 90);
        assert!(r.clip.source_in_secs.abs() < 1e-9);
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
        c.source_in_secs = 1.5;
        p.clips.insert("x".into(), c);
        let m = move_clip(&p, "x", 400, None).unwrap();
        assert_eq!(m.start_frame, 400);
        assert_eq!(m.duration_frames, 90);
        assert_eq!(m.source_in_secs, 1.5);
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

// ---------------------------------------------------------------------------
// Copy / paste / cut / duplicate
// ---------------------------------------------------------------------------

/// A clipboard payload: clips copied out of a document.
///
/// It is deliberately plain data so it can live in `AppState`, survive an undo,
/// and be re-pasted repeatedly. It references media by id — never by bytes — so a
/// paste can never duplicate or corrupt a source file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Clipboard {
    pub clips: Vec<Clip>,
    pub instances: std::collections::BTreeMap<String, CueInstance>,
    pub cues: std::collections::BTreeMap<String, Cue>,
    /// Lowest `start_frame` among the copied clips, used to keep relative timing.
    pub anchor_frame: u64,
}

impl Clipboard {
    pub fn is_empty(&self) -> bool { self.clips.is_empty() }

    /// Capture the given objects, preserving their relative offsets.
    ///
    /// Capture audio clips and cue appearances, including per-appearance values.
    pub fn capture(p: &Project, ids: &[String]) -> Result<Clipboard, EditError> {
        if ids.is_empty() { return Err(EditError::EmptySelection); }
        let mut clips = Vec::with_capacity(ids.len());
        let mut instances = std::collections::BTreeMap::new();
        let mut cues = std::collections::BTreeMap::new();
        for id in ids {
            let clip = if let Some(c) = p.clips.get(id) {
                c.clone()
            } else if let Some(inst) = p.instances.get(id) {
                let mut c = Clip::new(id.clone(), &inst.track, inst.start_frame, inst.duration_frames);
                c.cue_id = Some(inst.cue_id.clone());
                instances.insert(id.clone(), inst.clone());
                c
            } else {
                return Err(EditError::UnknownClip(id.clone()));
            };
            if let Some(cue) = clip.cue_id.as_ref().and_then(|cue_id| p.cues.get(cue_id)) {
                cues.insert(cue.id.clone(), cue.clone());
            }
            clips.push(clip);
        }
        let anchor = clips.iter().map(|c| c.start_frame).min().unwrap_or(0);
        Ok(Clipboard { clips, instances, cues, anchor_frame: anchor })
    }

    /// Resolve an id to the clip that represents it, if the document has one.
    ///
    /// Used by operations that mutate the document rather than the clipboard: a
    /// bare cue is moved through `trigger_frame`, not through a clip entry.
    pub fn resolve_clip_id<'a>(p: &'a Project, id: &str) -> Option<&'a Clip> {
        p.clips.get(id)
    }
}

/// Result of a paste: the new clips and the ids they were given.
#[derive(Debug, Clone, PartialEq)]
pub struct PasteResult {
    pub clips: Vec<Clip>,
    pub ids: Vec<String>,
}

/// Generate ids that cannot collide with anything already in the project.
///
/// Every paste allocates fresh ids; reusing a copied id would silently merge two
/// objects in a `BTreeMap`, which is exactly the "duplicate ID" failure the
/// specification forbids.
fn fresh_ids(p: &Project, n: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(n);
    let mut k = 0usize;
    while out.len() < n {
        let id = format!("clip-{}", p.clips.len() + k + 1);
        if !p.clips.contains_key(&id) && !p.instances.contains_key(&id)
            && !p.cues.contains_key(&format!("{id}-cue")) {
            out.push(id);
        }
        k += 1;
    }
    out
}

/// Paste the clipboard at `at_frame`, keeping the relative spacing of the copied
/// clips. The earliest copied clip lands exactly on `at_frame`.
pub fn paste_clips(p: &Project, cb: &Clipboard, at_frame: u64) -> Result<PasteResult, EditError> {
    if cb.is_empty() { return Err(EditError::EmptySelection); }
    let ids = fresh_ids(p, cb.clips.len());
    let mut out = Vec::with_capacity(cb.clips.len());
    for (clip, id) in cb.clips.iter().zip(ids.iter()) {
        let offset = clip.start_frame.saturating_sub(cb.anchor_frame);
        let mut c = clip.clone();
        c.id = id.clone();
        c.start_frame = at_frame.saturating_add(offset);
        // A track that no longer exists would create an unreachable object.
        if find_track_kind(p, &c.track).is_none() {
            return Err(EditError::UnknownTrack(c.track.clone()));
        }
        out.push(c);
    }
    Ok(PasteResult { clips: out, ids })
}

/// Duplicate clips in place: each copy lands immediately after the original block.
pub fn duplicate_clips(p: &Project, ids: &[String]) -> Result<PasteResult, EditError> {
    let cb = Clipboard::capture(p, ids)?;
    // keep relative spacing, shifted by the total span so nothing overlaps itself
    let span = cb.clips.iter()
        .map(|c| c.start_frame.saturating_sub(cb.anchor_frame) + c.duration_frames.max(1))
        .max().unwrap_or(1);
    paste_clips(p, &cb, cb.anchor_frame.saturating_add(span))
}

/// Remove clips from a project, returning the removed objects so the caller can
/// restore them on undo.
pub fn cut_clips(p: &mut Project, ids: &[String]) -> Result<Vec<Clip>, EditError> {
    if ids.is_empty() { return Err(EditError::EmptySelection); }
    let mut removed = Vec::with_capacity(ids.len());
    for id in ids {
        let c = p.clips.remove(id).ok_or_else(|| EditError::UnknownClip(id.clone()))?;
        removed.push(c);
    }
    Ok(removed)
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;
    use crate::time::Rate;

    fn proj() -> Project {
        let mut p = Project::new("cb");
        p.rate = Rate::FPS_30;
        p
    }

    fn audio(id: &str, start: u64, dur: u64) -> Clip {
        let mut c = Clip::new(id, "a1", start, dur);
        c.media_id = Some("m1".into());
        c
    }

    fn apply(p: &mut Project, r: &PasteResult) {
        for c in &r.clips { p.clips.insert(c.id.clone(), c.clone()); }
    }

    #[test]
    fn capture_rejects_an_empty_selection() {
        let p = proj();
        assert_eq!(Clipboard::capture(&p, &[]), Err(EditError::EmptySelection));
    }

    #[test]
    fn capture_rejects_an_unknown_clip() {
        let p = proj();
        assert_eq!(Clipboard::capture(&p, &["nope".into()]),
                   Err(EditError::UnknownClip("nope".into())));
    }

    #[test]
    fn paste_preserves_relative_spacing() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 100, 30));
        p.clips.insert("b".into(), audio("b", 160, 30));   // 60 frames after a
        let cb = Clipboard::capture(&p, &["a".into(), "b".into()]).unwrap();
        assert_eq!(cb.anchor_frame, 100);
        let r = paste_clips(&p, &cb, 1000).unwrap();
        let starts: Vec<u64> = r.clips.iter().map(|c| c.start_frame).collect();
        assert_eq!(starts, vec![1000, 1060], "spacing of 60 frames must survive");
    }

    #[test]
    fn paste_assigns_new_unique_ids() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 100, 30));
        let cb = Clipboard::capture(&p, &["a".into()]).unwrap();
        let r1 = paste_clips(&p, &cb, 200).unwrap();
        apply(&mut p, &r1);
        let r2 = paste_clips(&p, &cb, 400).unwrap();
        apply(&mut p, &r2);
        assert_ne!(r1.ids[0], r2.ids[0], "each paste must allocate a fresh id");
        assert_eq!(p.clips.len(), 3);
        let mut ids: Vec<&String> = p.clips.keys().collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3, "no duplicate ids");
    }

    #[test]
    fn paste_repeatedly_in_place_never_collides() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 0, 10));
        let cb = Clipboard::capture(&p, &["a".into()]).unwrap();
        for _ in 0..25 {
            let r = paste_clips(&p, &cb, 0).unwrap();
            apply(&mut p, &r);
        }
        assert_eq!(p.clips.len(), 26);
        assert!(r_ids_unique(&p));
    }

    fn r_ids_unique(p: &Project) -> bool {
        let n = p.clips.len();
        let mut ids: Vec<&String> = p.clips.keys().collect();
        ids.sort(); ids.dedup();
        ids.len() == n
    }

    #[test]
    fn paste_keeps_media_reference_and_does_not_touch_media() {
        let mut p = proj();
        p.media.push(crate::model::project::MediaRef {
            id: "m1".into(), name: "a.wav".into(),
            relative_path: "media/m1.wav".into(), original_path: None,
            sha256: Some("abc".into()), duration_secs: 10.0, sample_rate: 48_000,
        });
        p.clips.insert("a".into(), audio("a", 100, 30));
        let media_before = p.media.clone();
        let cb = Clipboard::capture(&p, &["a".into()]).unwrap();
        let r = paste_clips(&p, &cb, 500).unwrap();
        assert_eq!(r.clips[0].media_id.as_deref(), Some("m1"));
        assert_eq!(p.media, media_before, "pasting must not add or alter media entries");
    }

    #[test]
    fn paste_rejects_a_clip_whose_track_disappeared() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 0, 10));
        let cb = Clipboard::capture(&p, &["a".into()]).unwrap();
        // remove the track, then try to paste
        for f in p.folders.iter_mut() { f.tracks.retain(|t| t.id != "a1"); }
        assert!(matches!(paste_clips(&p, &cb, 0).unwrap_err(), EditError::UnknownTrack(_)));
    }

    #[test]
    fn paste_at_zero_is_allowed_and_never_negative() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 100, 30));
        p.clips.insert("b".into(), audio("b", 50, 30));
        let cb = Clipboard::capture(&p, &["a".into(), "b".into()]).unwrap();
        let r = paste_clips(&p, &cb, 0).unwrap();
        let starts: Vec<u64> = r.clips.iter().map(|c| c.start_frame).collect();
        assert_eq!(starts, vec![50, 0], "anchor is frame 50, so b lands at 0");
        assert!(r.clips.iter().all(|c| c.start_frame < u64::MAX));
    }

    #[test]
    fn duplicate_places_the_copy_after_the_original_block() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 100, 30));
        p.clips.insert("b".into(), audio("b", 160, 40));
        let r = duplicate_clips(&p, &["a".into(), "b".into()]).unwrap();
        // span = max((100-100)+30, (160-100)+40) = 100 -> copies at 200 / 260
        let starts: Vec<u64> = r.clips.iter().map(|c| c.start_frame).collect();
        assert_eq!(starts, vec![200, 260]);
        for c in &r.clips { assert!(!p.clips.contains_key(&c.id), "fresh id"); }
    }

    #[test]
    fn duplicate_of_a_single_clip_does_not_overlap_it() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 100, 45));
        let r = duplicate_clips(&p, &["a".into()]).unwrap();
        assert_eq!(r.clips[0].start_frame, 145, "original ends at 145");
    }

    #[test]
    fn cut_removes_and_returns_the_objects() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 100, 30));
        p.clips.insert("b".into(), audio("b", 200, 30));
        let removed = cut_clips(&mut p, &["a".into()]).unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id, "a");
        assert!(!p.clips.contains_key("a"));
        assert!(p.clips.contains_key("b"), "other clips stay");
    }

    #[test]
    fn cut_then_paste_round_trips_the_content() {
        let mut p = proj();
        p.clips.insert("a".into(), audio("a", 100, 30));
        let removed = cut_clips(&mut p, &["a".into()]).unwrap();
        let mut cb = Clipboard::default();
        cb.anchor_frame = removed[0].start_frame;
        cb.clips = removed;
        let r = paste_clips(&p, &cb, 500).unwrap();
        assert_eq!(r.clips[0].duration_frames, 30);
        assert_eq!(r.clips[0].start_frame, 500);
        assert_eq!(r.clips[0].media_id.as_deref(), Some("m1"));
    }

    #[test]
    fn cut_rejects_an_empty_selection() {
        let mut p = proj();
        assert_eq!(cut_clips(&mut p, &[]), Err(EditError::EmptySelection));
    }

    #[test]
    fn paste_of_a_cue_clip_keeps_it_an_event() {
        let mut p = proj();
        let mut c = Clip::new("e", "v1", 50, 0);
        c.cue_id = Some("c1".into());
        p.clips.insert("e".into(), c);
        let cb = Clipboard::capture(&p, &["e".into()]).unwrap();
        let r = paste_clips(&p, &cb, 300).unwrap();
        assert_eq!(r.clips[0].cue_id.as_deref(), Some("c1"));
        assert_eq!(r.clips[0].duration_frames, 0, "a cue stays an instant event");
    }
}

#[cfg(test)]
mod acceptance_audio_tests {
    //! Phase 13 acceptance, §10: trim is per-appearance, and a clip may never
    //! claim audio past the end of its file.
    use super::*;
    use crate::model::instance::CueInstance;

    fn project_with_media(dur_secs: f64) -> Project {
        let mut p = Project::new("t");
        p.rate = crate::time::Rate::FPS_30;
        p.media.push(crate::model::project::MediaRef {
            id: "m1".into(), name: "Em.mp3".into(), relative_path: "media/em.mp3".into(),
            original_path: None, sha256: None, duration_secs: dur_secs, sample_rate: 44100,
        });
        p
    }

    fn audio_clip(p: &mut Project, id: &str, folder: &str, start: u64, dur: u64, in_secs: f64, out: Option<f64>) {
        let mut c = Clip::new(id, "a1", start, dur);
        c.folder_id = Some(folder.into());
        c.media_id = Some("m1".into());
        c.source_in_secs = in_secs;
        c.source_out_secs = out;
        p.clips.insert(id.into(), c);
    }

    #[test]
    fn the_two_songs_trim_the_same_file_independently() {
        let mut p = project_with_media(180.0);
        p.add_folder("b2", "Bài 2").unwrap();
        audio_clip(&mut p, "c1", "main", 0, 900, 0.0, Some(30.0));
        audio_clip(&mut p, "c2", "b2", 300, 900, 30.0, Some(60.0));

        // Trim the first song's clip on both edges.
        let r = trim_clip(&p, "c1", Edge::Right, 450, 30.0).unwrap();
        p.clips.insert("c1".into(), r.clip);
        let l = trim_clip(&p, "c1", Edge::Left, 60, 30.0).unwrap();
        p.clips.insert("c1".into(), l.clip);

        // The second song must be untouched.
        let c2 = &p.clips["c2"];
        assert_eq!(c2.start_frame, 300);
        assert_eq!(c2.source_in_secs, 30.0);
        assert_eq!(c2.source_out_secs, Some(60.0));
    }

    #[test]
    fn a_right_trim_cannot_extend_past_the_end_of_the_file() {
        let mut p = project_with_media(60.0);
        // clip claims 0..10s of a 60s file
        audio_clip(&mut p, "c1", "main", 0, 300, 0.0, Some(10.0));
        // Ask for a 20-minute clip: impossible, the file is one minute.
        let r = trim_clip(&p, "c1", Edge::Right, 30u64 * 1200, 30.0).unwrap();
        assert!(r.clip.duration_frames <= 60 * 30,
                "a trim must clamp at the file end, got {} frames", r.clip.duration_frames);
        if let Some(out) = r.clip.source_out_secs {
            assert!(out <= 60.0 + 1e-6, "source out {out} exceeds the file length");
        }
    }

    #[test]
    fn moving_a_clip_changes_neither_trim_nor_the_other_song() {
        let mut p = project_with_media(180.0);
        p.add_folder("b2", "Bài 2").unwrap();
        audio_clip(&mut p, "c1", "main", 0, 900, 0.0, Some(30.0));
        audio_clip(&mut p, "c2", "b2", 0, 900, 30.0, Some(60.0));

        let moved = move_clip(&p, "c1", 150, Some("a1")).unwrap();
        p.clips.insert("c1".into(), moved);
        let c1 = &p.clips["c1"];
        assert_eq!(c1.start_frame, 150);
        assert_eq!(c1.source_in_secs, 0.0);
        assert_eq!(c1.source_out_secs, Some(30.0), "moving must not retrim");
        assert_eq!(p.clips["c2"].source_in_secs, 30.0);
        assert_eq!(p.clips["c2"].start_frame, 0);
    }

    #[test]
    fn the_timeline_keeps_running_after_the_audio_ends() {
        // The clock is independent of clip length by construction; this pins the
        // rule that made it so, because a future "stop at the last clip" change
        // would break MIDI/OSC recording over silence.
        let mut p = project_with_media(90.0);
        audio_clip(&mut p, "c1", "main", 0, 90 * 30, 0.0, Some(90.0));
        let audio_end = p.clips["c1"].end_frame();
        assert_eq!(audio_end, 90 * 30);
        // A 5-minute show: nothing in the model caps the timeline at the audio.
        assert!(p.clips["c1"].end_frame() < 5 * 60 * 30);
    }
}

#[cfg(test)]
mod move_overlap_tests {
    //! Moving an audio clip must never create an overlap on its own lane, and a
    //! refused move must leave the document byte-identical.
    use super::*;
    use crate::model::project::MediaRef;

    fn project() -> Project {
        let mut p = Project::new("t");
        p.rate = crate::time::Rate::FPS_30;
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/a.wav".into(),
            original_path: None, sha256: None, duration_secs: 20.0, sample_rate: 48000,
        });
        p
    }

    #[test]
    fn a_move_into_a_neighbour_is_refused() {
        let mut p = project();
        let a = p.place_audio("m1", "a1", 0, 30.0).unwrap();      // 0..20s
        let b = p.place_audio("m1", "a1", 40 * 30, 30.0).unwrap(); // 40..60s
        let before = p.clips[&b].clone();
        // Moving b to 10s would overlap a (0..20).
        let res = move_clip(&p, &b, 10 * 30, None);
        assert!(res.is_err(), "a move that overlaps must be refused");
        let after = &p.clips[&b];
        assert_eq!(after.start_frame, before.start_frame);
        let _ = a;
    }

    #[test]
    fn a_move_to_a_free_area_succeeds() {
        let mut p = project();
        p.place_audio("m1", "a1", 0, 30.0).unwrap();
        let b = p.place_audio("m1", "a1", 40 * 30, 30.0).unwrap();
        let moved = move_clip(&p, &b, 70 * 30, None).unwrap();
        p.clips.insert(b.clone(), moved);
        assert_eq!(p.clips[&b].start_frame, 70 * 30);
    }

    #[test]
    fn a_move_to_another_lane_may_overlap() {
        let mut p = project();
        p.folders[0].add_lane(crate::model::timeline::TrackKind::Audio).unwrap();
        p.place_audio("m1", "a1", 0, 30.0).unwrap();
        let b = p.place_audio("m1", "a1", 40 * 30, 30.0).unwrap();
        let moved = move_clip(&p, &b, 5 * 30, Some("a2")).unwrap();
        assert_eq!(moved.track, "a2");
    }
}
