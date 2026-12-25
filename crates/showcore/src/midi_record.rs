//! Turning recorded gestures into real cues and blocks.
//!
//! This is where the operator's rules live, because they all need the document:
//!
//!   * **one cue per control, one row per cue** — a press finds the cue for its
//!     key, or creates it together with a record lane.
//!   * **Trigger is always one second** — a press places a block of the fixed
//!     default length; holding longer never stretches it.
//!   * **retrigger trims, it does not stack** — pressing again inside the previous
//!     block cuts that block at the second press, so blocks never overlap on a row.
//!   * **Piano uses the measured hold** — a release only changes a block when the
//!     cue is in Hold (Piano) mode, and then the block becomes the real hold.
//!   * **a fader is one envelope** — the first value opens a Float block, later
//!     values append points to it, and the block always stays visible.
//!
//! Nothing here reads or writes anything outside `Project`, so every rule is
//! testable without a MIDI port, a window or a router.

use crate::model::cue::{Cue, CueMode, ModeObservation, ModeSource, OscArg};
use crate::model::instance::{CueInstance, EnvPoint};
use crate::model::midi_capture::{MidiControlKey, MidiControlKind};
use crate::model::project::{Project, ProjectError};
use crate::record::{Gesture, GesturePhase, MIN_CAPTURE_FRAMES};

/// A 7-bit MIDI value as an envelope value in thousandths.
pub fn milli_of(v: u8) -> u16 {
    ((v as u32 * 1000) / 127).min(1000) as u16
}

/// Colours a freshly recorded cue cycles through, so neighbouring rows differ.
const PALETTE: [&str; 6] = ["#46f0b0", "#e0492f", "#e07b2f", "#3fbf6a", "#4aa3e0", "#b06fe0"];

/// What a settled press should do to its cue's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeOutcome {
    /// The mode changed, and these blocks were resized to match.
    Changed,
    /// Not enough identical observations yet.
    Waiting,
    /// The operator chose this mode; nothing may overwrite it.
    Manual,
    /// No evidence, so the cue keeps the mode it had.
    Inherited,
}

/// feed one classification into a cue and, when it is time, change the mode.
///
/// The rule is deliberately sticky: a classification only counts when it matches
/// the previous one, and the mode only moves after `consistent` of them in a row.
/// A Clip that answers `connected 1` once — because some other layer's operator
/// cleared it, because Resolume hiccuped — must not flip the cue to Piano and back.
///
/// `class` is `PressClass::as_str`; `None` means "unknown", which neither counts
/// nor resets the streak, so a run of Triggers broken by one unclear press still
/// completes once two clear presses are seen.
pub fn apply_observation(
    project: &mut Project,
    cue_id: &str,
    class: Option<CueMode>,
    consistent: u32,
) -> ModeOutcome {
    let Some(cue) = project.cues.get_mut(cue_id) else { return ModeOutcome::Inherited };
    match cue.mode_source {
        ModeSource::Manual => return ModeOutcome::Manual,
        ModeSource::Resolume | ModeSource::ResolumeLive | ModeSource::MidiLearn => return ModeOutcome::Inherited,
        _ => {}
    }
    let Some(want) = class else {
        // No evidence: keep the mode, and say so. The streak survives, because an
        // unreadable press is not a contradicting one.
        if cue.mode_source == ModeSource::Default {
            cue.mode_source = ModeSource::Inherit;
            project.revision += 1;
        }
        return ModeOutcome::Inherited;
    };
    if cue.default_mode == want && cue.mode_source == ModeSource::State {
        // Already right: do not churn the document on every press.
        cue.mode_observation = None;
        return ModeOutcome::Waiting;
    }
    let key = want.as_str().to_string();
    let count = match &cue.mode_observation {
        Some(o) if o.class == key => o.count + 1,
        _ => 1,
    };
    let threshold = consistent.max(1);
    if count < threshold {
        cue.mode_observation = Some(ModeObservation { class: key, count });
        project.revision += 1;
        return ModeOutcome::Waiting;
    }
    cue.mode_observation = None;
    let changed = cue.default_mode != want;
    cue.default_mode = want;
    cue.mode_source = ModeSource::State;
    project.revision += 1;
    if changed { ModeOutcome::Changed } else { ModeOutcome::Waiting }
}

/// Resize the blocks a single press created so they match a mode set after the
/// fact. Only that press's blocks are touched: earlier takes keep the length they
/// were recorded with.
pub fn resize_press_blocks(
    project: &mut Project,
    block_ids: &[String],
    mode: CueMode,
    hold_frames: Option<u64>,
    default_frames: u64,
) {
    for id in block_ids {
        let Some(original) = project.instances.get(id) else { continue };
        let converted_trigger_frames = if mode == CueMode::Trigger && original.mode != CueMode::Trigger {
            project.instances.values()
                .filter(|other| other.cue_id == original.cue_id && other.start_frame > original.start_frame)
                .map(|other| other.start_frame - original.start_frame)
                .min()
                .unwrap_or(default_frames)
                .min(default_frames)
        } else {
            original.duration_frames.min(default_frames)
        };
        let inst = project.instances.get_mut(id).unwrap();
        match mode {
            CueMode::Hold => {
                let target = hold_frames.unwrap_or(inst.duration_frames)
                    .max(crate::record::MIN_CAPTURE_FRAMES);
                if inst.duration_frames != target || inst.mode != CueMode::Hold {
                    inst.duration_frames = target;
                    inst.mode = CueMode::Hold;
                    project.revision += 1;
                }
            }
            // A newly converted Trigger uses the default length up to the next take.
            CueMode::Trigger => {
                let target = converted_trigger_frames.max(crate::record::MIN_CAPTURE_FRAMES);
                if inst.duration_frames != target || inst.mode != CueMode::Trigger {
                    inst.duration_frames = target;
                    inst.mode = CueMode::Trigger;
                    project.revision += 1;
                }
            }
            CueMode::Float => {}
        }
    }
}

/// Apply one gesture. Returns the id of the block it touched, when it touched one.
pub fn apply(project: &mut Project, song: &str, g: &Gesture) -> Result<Option<String>, ProjectError> {
    if project.song_locked(song) { return Err(ProjectError::Invalid("Bài đang khóa".into())); }
    let cues = project.cues_of_key_in(song, &g.key);
    // Unnormalised legacy callers can still have separate, explicitly assigned
    // targets. Once a key shares one address, record one take per physical press.
    let distinct_targets = cues.first().is_some_and(|first| {
        cues.iter().skip(1).any(|cue| cue.osc_address != first.osc_address)
    });
    let existing: Vec<String> = cues.iter().map(|cue| cue.id.clone()).collect();
    if distinct_targets && project.midi_osc_address(&g.key).is_none() {
        let mut last = None;
        for cue_id in existing {
            if let Ok(Some(id)) = apply_to_cue(project, &cue_id, g) { last = Some(id); }
        }
        return Ok(last);
    }
    let cue_id = match existing.first() {
        Some(id) => id.clone(),
        None => ensure_cue(project, song, &g.key, g.kind)?,
    };
    apply_to_cue(project, &cue_id, g)
}

fn float_take_index(inst: &CueInstance, cue_id: &str, start: u64) -> Option<usize> {
    if inst.cue_id != cue_id || inst.start_frame != start || !inst.recorded || inst.mode != CueMode::Float {
        return None;
    }
    inst.id.strip_prefix("midi-inst-")?.parse().ok()
}

pub fn begin_float_take(
    project: &mut Project, cue_id: &str, start: u64, value: u16,
) -> Result<String, ProjectError> {
    if project.cue_locked(cue_id) { return Err(ProjectError::Invalid("Bài đang khóa".into())); }
    // If both takes start on the same frame, keep the newer one last even if
    // deleting unrelated blocks freed smaller IDs.
    let previous = project.instances.values()
        .filter_map(|inst| float_take_index(inst, cue_id, start))
        .max().unwrap_or(0);
    let id = new_instance(project, cue_id, start, MIN_CAPTURE_FRAMES, previous)?;
    if let Some(inst) = project.instances.get_mut(&id) {
        inst.mode = CueMode::Float;
        inst.envelope = vec![EnvPoint::clamped(0, value)];
    }
    project.revision += 1;
    Ok(id)
}

/// Write one value per frame and include the last sample in the block's range.
pub fn write_float_point(inst: &mut CueInstance, at: u64, value: u16) -> bool {
    let point = EnvPoint::clamped(at, value);
    let duration = at.saturating_add(1);
    if inst.envelope.last() == Some(&point) && inst.duration_frames == duration {
        return false;
    }
    if let Some(last) = inst.envelope.last_mut().filter(|last| last.at == at) {
        *last = point;
    } else {
        inst.envelope.push(point);
    }
    inst.duration_frames = duration;
    true
}

/// Write one gesture to one cue. Split out so a key bound to several cues can fan
/// out without duplicating the phase logic.
fn apply_to_cue(project: &mut Project, cue_id: &str, g: &Gesture)
    -> Result<Option<String>, ProjectError>
{
    let cue_id = cue_id.to_string();
    let default_frames = project.rate.nominal().max(1) as u64;
    let continuous = !matches!(g.kind, MidiControlKind::Note | MidiControlKind::ProgramChange);

    match g.phase {
        GesturePhase::Press | GesturePhase::Point => {
            if continuous {
                begin_float_take(project, &cue_id, g.start_frame, milli_of(g.value_start)).map(Some)
            } else {
                // Trigger: retriggering cuts the block it lands inside, so blocks
                // never overlap on a row. Piano keeps both, because its block ends
                // on the release rather than on a fixed window.
                let mode = project.cues.get(&cue_id).map(|c| c.default_mode).unwrap_or_default();
                if mode != CueMode::Hold {
                    trim_at(project, &cue_id, g.start_frame);
                }
                Ok(Some(new_instance(project, &cue_id, g.start_frame, default_frames, 0)?))
            }
        }
        GesturePhase::Sample | GesturePhase::Release if continuous => {
            let (start, at) = if g.phase == GesturePhase::Sample {
                (g.start_frame.saturating_sub(g.duration_frames), g.duration_frames)
            } else {
                (g.start_frame, g.duration_frames)
            };
            let Some(inst) = project.instances.values_mut()
                .filter_map(|i| float_take_index(i, &cue_id, start).map(|index| (index, i)))
                .max_by_key(|(index, _)| *index).map(|(_, i)| i)
            else { return Ok(None) };
            write_float_point(inst, at, milli_of(g.value_end));
            project.revision += 1;
            Ok(Some(inst.id.clone()))
        }
        GesturePhase::Sample => Ok(None),
        GesturePhase::Release => {
            let Some(id) = newest_block(project, &cue_id) else { return Ok(None) };
            let mode = project.cues.get(&cue_id).map(|c| c.default_mode).unwrap_or_default();
            if let Some(inst) = project.instances.get_mut(&id) {
                if mode == CueMode::Hold {
                    // Piano: the measured hold *is* the block length.
                    inst.duration_frames = g.duration_frames.max(MIN_CAPTURE_FRAMES);
                    project.revision += 1;
                }
            }
            Ok(Some(id))
        }

    }
}

/// Record one block on an **already existing** cue, from an inbound `connect`.
///
/// Resolume reports the clip it started the moment the operator clicks it in
/// Resolume itself, with no MIDI involved. If that clip is already taught to a key,
/// the block belongs to that key's cue and its lane: same take, same row, and the
/// block inherits the cue's mode and address. `Trigger` cuts the previous block at
/// the new start, exactly as a key press does, so a row never holds two overlapping
/// blocks of one cue.
///
/// Returns the id of the block it created.
pub fn record_connect_block(
    project: &mut Project,
    cue_id: &str,
    start_frame: u64,
) -> Result<String, ProjectError> {
    if project.cue_locked(cue_id) { return Err(ProjectError::Invalid("Bài đang khóa".into())); }
    let default_frames = project.rate.nominal().max(1) as u64;
    let mode = project.cues.get(cue_id).map(|c| c.default_mode).unwrap_or_default();
    if mode != CueMode::Hold {
        trim_at(project, cue_id, start_frame);
    }
    let id = new_instance(project, cue_id, start_frame, default_frames, 0)?;
    project.revision += 1;
    Ok(id)
}

/// Find the cue for a control, creating it — and its row — the first time.
fn ensure_cue(
    project: &mut Project,
    song: &str,
    key: &MidiControlKey,
    kind: MidiControlKind,
) -> Result<String, ProjectError> {
    if let Some(c) = project.cues.values().find(|c| {
        c.folder_id.as_deref() == Some(song) && c.midi_key.as_ref() == Some(key)
    }) {
        return Ok(c.id.clone());
    }
    // One row per control: the first control adopts the reserved empty R1, later
    // ones append, and the header is renamed after the key.
    let track = project.midi_row_for(song, key)?;

    let mut n = project.cues.len() + 1;
    let id = loop {
        let candidate = format!("midi-cue-{n}");
        if !project.cues.contains_key(&candidate) { break candidate; }
        n += 1;
    };
    let mut cue = Cue::new(id.clone(), key.cue_name());
    cue.folder_id = Some(song.to_string());
    cue.default_duration_frames = project.rate.nominal().max(1) as u64;
    cue.default_mode = if kind == MidiControlKind::ControlChange || kind == MidiControlKind::PitchBend {
        CueMode::Float
    } else {
        CueMode::Trigger
    };
    cue.midi_key = Some(key.clone());
    cue.midi_track = Some(track);
    cue.color = PALETTE[project.cues.len() % PALETTE.len()].to_string();
    if let Some(address) = project.midi_osc_address(key) {
        cue.osc_address = address.to_owned();
        cue.rename_after_clip(address);
        if let Some(template) = project.cue_for_key_anywhere(key) {
            cue.default_args = template.default_args.clone();
            cue.clip_name = template.clip_name.clone();
            cue.video_length_frames = template.video_length_frames;
            cue.length_source = template.length_source;
            cue.bind_confidence = template.bind_confidence.clone();
        }
    }
    project.cues.insert(id.clone(), cue);
    if let Some(f) = project.folders.iter_mut().find(|f| f.id == song) {
        f.children.push(id.clone());
    }
    project.revision += 1;
    Ok(id)
}

/// OSC reports may carry the identity of an already captured MIDI take.
/// Only that take can be reused; independent reports always get a new block.
pub fn record_connect_report(
    project: &mut Project, cue_id: &str, frame: u64, captured_id: Option<&str>,
) -> Result<String, ProjectError> {
    if let Some(id) = matching_capture(project, cue_id, captured_id) { return Ok(id); }
    record_connect_block(project, cue_id, frame)
}

pub fn record_effect_button(
    project: &mut Project, cue_id: &str, frame: u64, args: Vec<OscArg>, captured_id: Option<&str>,
) -> Result<String, ProjectError> {
    if project.cue_locked(cue_id) { return Err(ProjectError::Invalid("Bài đang khóa".into())); }
    let id = match matching_capture(project, cue_id, captured_id) {
        Some(id) => id,
        None => {
            trim_at(project, cue_id, frame);
            let duration = project.rate.nominal().max(1) as u64;
            new_instance(project, cue_id, frame, duration, 0)?
        }
    };
    if let Some(block) = project.instances.get_mut(&id) {
        block.mode = CueMode::Trigger;
        block.protocol = crate::model::cue::Protocol::Osc;
        block.args = args;
        block.envelope.clear();
    }
    project.revision += 1;
    Ok(id)
}

fn matching_capture(project: &Project, cue_id: &str, captured_id: Option<&str>) -> Option<String> {
    if let Some(inst) = captured_id.and_then(|id| project.instances.get(id)) {
        let matching_source = project.cues.get(cue_id).is_some_and(|cue| {
            cue.folder_id.as_deref() == Some(inst.folder_id.as_str())
                && project.cues.get(&inst.cue_id)
                    .is_some_and(|captured| captured.osc_address == cue.osc_address)
        });
        if matching_source && inst.recorded { return Some(inst.id.clone()); }
    }
    None
}

/// A MIDI capture expects at most one Resolume report for its address. Each
/// match consumes the oldest outstanding capture and carries its block ID.
#[derive(Default)]
pub struct CaptureEchoes {
    pending: std::collections::VecDeque<(String, String, f64)>,
}

impl CaptureEchoes {
    pub fn clear(&mut self) { self.pending.clear(); }

    pub fn expect(&mut self, address: &str, block_id: String, now: f64) {
        let address = address.trim();
        if address.is_empty() { return; }
        self.expire(now);
        if self.pending.len() == 256 { self.pending.pop_front(); }
        self.pending.push_back((address.to_owned(), block_id, now));
    }

    pub fn take(&mut self, address: &str, now: f64) -> Option<String> {
        self.expire(now);
        let index = self.pending.iter().position(|(target, _, _)| target == address.trim())?;
        self.pending.remove(index).map(|(_, id, _)| id)
    }

    fn expire(&mut self, now: f64) {
        // Expire unmatched reports in wall time. Transport frames play no part
        // in deduplication and a capture can only account for one report.
        self.pending.retain(|(_, _, at)| now - *at <= 0.1);
    }
}

/// Append one recorded block on the cue's row.
fn new_instance(
    project: &mut Project,
    cue_id: &str,
    start_frame: u64,
    duration_frames: u64,
    after_index: usize,
) -> Result<String, ProjectError> {
    let cue = project.cues.get(cue_id).cloned()
        .ok_or_else(|| ProjectError::UnknownFolder(cue_id.to_string()))?;
    // Resolved per cue, never per control: one key may drive several addresses and
    // each cue must keep its own row, or three faders' blocks land on one lane.
    let track = project.ensure_row_for_cue(cue_id)?;
    let mut n = project.instances.len().max(after_index) + 1;
    let id = loop {
        let candidate = format!("midi-inst-{n}");
        if !project.instances.contains_key(&candidate) { break candidate; }
        n += 1;
    };
    let mut inst = CueInstance::from_cue(id.clone(), &cue, start_frame, track);
    inst.duration_frames = duration_frames.max(MIN_CAPTURE_FRAMES);
    inst.recorded = true;
    project.add_instance(inst)?;
    Ok(id)
}

/// Cut every block of this cue that the new press lands inside, so a retrigger
/// shortens rather than stacks.
fn trim_at(project: &mut Project, cue_id: &str, at: u64) {
    let ids: Vec<String> = project.instances.values()
        .filter(|i| i.cue_id == cue_id && i.start_frame <= at
            && i.start_frame.saturating_add(i.duration_frames) > at)
        .map(|i| i.id.clone())
        .collect();
    if ids.is_empty() { return; }
    for id in ids {
        if let Some(inst) = project.instances.get_mut(&id) {
            inst.duration_frames = at.saturating_sub(inst.start_frame).max(MIN_CAPTURE_FRAMES);
        }
    }
    project.revision += 1;
}

/// The most recently started block of a cue.
fn newest_block(project: &Project, cue_id: &str) -> Option<String> {
    project.instances.values()
        .filter(|i| i.cue_id == cue_id)
        .max_by_key(|i| (i.start_frame, i.id.clone()))
        .map(|i| i.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::midi_capture::MidiControlKind;

    fn key(n: u8) -> MidiControlKey {
        MidiControlKey::new("K", 1, MidiControlKind::Note, n)
    }

    fn cc_key(n: u8) -> MidiControlKey {
        MidiControlKey::new("K", 1, MidiControlKind::ControlChange, n)
    }

    fn gesture(k: &MidiControlKey, phase: GesturePhase, start: u64, dur: u64, v0: u8, v1: u8) -> Gesture {
        Gesture { key: k.clone(), channel: 1, kind: k.kind, phase, start_frame: start,
                  duration_frames: dur, value_start: v0, value_end: v1 }
    }

    #[test]
    fn song_lock_survives_reload_and_stops_recording() {
        let mut p = Project::new("lock");
        p.folders[0].edit_locked = true;
        let mut p: Project = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        let before = p.clone();
        let press = gesture(&key(60), GesturePhase::Press, 10, 30, 100, 100);
        assert!(apply(&mut p,"main",&press).is_err());
        assert!(p.cue_for_inbound_connect("main","/composition/layers/1/clips/1/connect",None).is_none());
        assert!(p.cue_for_inbound_opacity("main","/composition/layers/1/video/opacity",330).is_none());
        assert_eq!(p,before);
        p.folders[0].edit_locked = false;
        assert!(apply(&mut p,"main",&press).unwrap().is_some());
    }

    #[test]
    fn locked_osc_target_survives_relearning_in_a_different_song() {
        let mut p = Project::new("lock");
        let control = key(60);
        p.add_folder("other","Other").unwrap();
        for song in ["main","other"] {
            apply(&mut p,song,&gesture(&control,GesturePhase::Press,10,30,100,100)).unwrap();
        }
        let id = p.midi_cue_in("other",&control).unwrap().id.clone();
        p.set_cue_osc_address(&id,"/first").unwrap();
        p.folders[0].edit_locked = true;
        p.set_cue_osc_address(&id,"/second").unwrap();
        p.load_midi_osc_bindings(false);
        assert_eq!(p.midi_cue_in("main",&control).unwrap().osc_address,"/first");
        assert_eq!(p.midi_cue_in("other",&control).unwrap().osc_address,"/second");
    }

    #[test]
    fn b13_rebind_updates_every_song_and_new_recordings_inherit_it() {
        let mut project = Project::new("Fixture");
        let key = key(60);
        let other_key = MidiControlKey::new("K", 1, MidiControlKind::Note, 62);
        let first = project.active_folder_id.clone();
        project.add_folder("second", "Second").unwrap();
        project.add_folder("third", "Third").unwrap();
        for song in [&*first, "second"] {
            apply(&mut project, song, &gesture(&key, GesturePhase::Press, 10, 30, 100, 100)).unwrap();
        }
        apply(&mut project, &first, &gesture(&other_key, GesturePhase::Press, 20, 30, 100, 100)).unwrap();
        let one = project.midi_cue_in(&first, &key).unwrap().id.clone();
        let two = project.midi_cue_in("second", &key).unwrap().id.clone();
        let other = project.midi_cue_in(&first, &other_key).unwrap().id.clone();
        project.set_cue_osc_address(&one, "/shared").unwrap();
        project.set_cue_osc_address(&other, "/shared").unwrap();
        assert_ne!(project.cues[&one].midi_track, project.cues[&other].midi_track);
        project.set_cue_osc_address(&two, "/new").unwrap();
        apply(&mut project, "third", &gesture(&key, GesturePhase::Press, 30, 30, 100, 100)).unwrap();
        assert_eq!(project.cues[&one].osc_address, "/new");
        assert_eq!(project.cues[&two].osc_address, "/new");
        assert_eq!(project.cues[&other].osc_address, "/shared");
        assert_eq!(project.midi_cue_in("third", &key).unwrap().osc_address, "/new");
    }

    #[test]
    fn b12_distinct_note_ons_one_frame_apart_do_not_overlap() {
        let mut project = Project::new("Fixture");
        let song = project.active_folder_id.clone();
        let mut recorder = crate::record::MidiRecorder::new();
        for (bytes, frame) in [([0x90, 60, 100], 30), ([0x80, 60, 0], 30), ([0x90, 60, 100], 31)] {
            let event = crate::midi_in::decode("Pad", &bytes, frame as f64 / 30.0).unwrap();
            for gesture in recorder.feed(&event, frame).gestures {
                apply(&mut project, &song, &gesture).unwrap();
            }
        }
        let mut blocks: Vec<_> = project.instances.values()
            .map(|i| (i.start_frame, i.duration_frames)).collect();
        blocks.sort_unstable();
        assert_eq!(blocks, [(30, 1), (31, 30)]);
    }

    #[test]
    fn b12_program_changes_use_the_same_trigger_trim() {
        let mut project = Project::new("Fixture");
        let song = project.active_folder_id.clone();
        let mut recorder = crate::record::MidiRecorder::new();
        for frame in [40, 45] {
            let event = crate::midi_in::decode("Pad", &[0xc0, 5], frame as f64 / 30.0).unwrap();
            for gesture in recorder.feed(&event, frame).gestures {
                apply(&mut project, &song, &gesture).unwrap();
            }
        }
        let mut blocks: Vec<_> = project.instances.values()
            .map(|i| (i.start_frame, i.duration_frames)).collect();
        blocks.sort_unstable();
        assert_eq!(blocks, [(40, 5), (45, 30)]);
    }

    #[test]
    fn one_press_reported_twice_leaves_one_block() {
        // The key arrives on our MIDI port and Resolume echoes the same action as
        // a `connect`. With the transport stopped both land on the same frame, and
        // the operator saw two blocks stacked on the row for one press.
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        let first = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 30, 30, 100, 100))
            .unwrap().unwrap();
        let cue_id = p.instances[&first].cue_id.clone();
        let mut echoes = CaptureEchoes::default();
        echoes.expect("/clip", first.clone(), 1.0);
        let captured = echoes.take("/clip", 1.01);
        let again = record_connect_report(&mut p, &cue_id, 31, captured.as_deref()).unwrap();
        assert!(echoes.take("/clip", 1.02).is_none());
        assert_eq!(first, again, "the echo is the same take, not a second block");
        assert_eq!(p.instances.values().filter(|i| i.cue_id == cue_id).count(), 1);
    }

    #[test]
    fn a_repeated_connect_at_one_instant_leaves_one_block() {
        // Resolume also repeats the `connect` itself (observed twice for one click).
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("c1", "Clip");
        c.folder_id = Some(p.active_folder_id.clone());
        c.osc_address = "/composition/layers/1/clips/1/connect".into();
        p.add_cue_to_folder(c, &p.active_folder_id.clone()).unwrap();
        let a = record_connect_block(&mut p, "c1", 100).unwrap();
        let b = record_connect_report(&mut p, "c1", 100, Some(&a)).unwrap();
        assert_eq!(a, b);
        assert_eq!(p.instances.values().filter(|i| i.cue_id == "c1").count(), 1);
    }

    #[test]
    fn two_deliberate_presses_still_record_two_blocks() {
        // The dedupe must not eat a real retrigger: a second of transport time
        // between taps is far more than the tolerance.
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        let a = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 0, 30, 100, 100))
            .unwrap().unwrap();
        let b = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 30, 30, 100, 100))
            .unwrap().unwrap();
        assert_ne!(a, b);
        assert_eq!(p.instances.values().filter(|i| i.recorded).count(), 2);
    }

    #[test]
    fn a_press_creates_the_cue_and_places_a_one_second_block() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        let g = gesture(&k, GesturePhase::Press, 30, 30, 100, 100);
        let id = apply(&mut p, &song, &g).unwrap().unwrap();
        let inst = p.instances.get(&id).unwrap();
        assert_eq!((inst.start_frame, inst.duration_frames, inst.track.as_str()), (30, 30, "r1"));
        assert!(inst.recorded);
        let cue = p.cues.values().find(|c| c.midi_key.as_ref() == Some(&k)).unwrap();
        assert_eq!(cue.name, "MIDI C4 (60) · ch1");
        assert_eq!(cue.midi_track.as_deref(), Some("r1"));
        assert!(cue.osc_address.is_empty(), "unmapped until learned");
    }

    #[test]
    fn a_retrigger_inside_the_window_trims_the_previous_block() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 10, 30, 100, 100)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 20, 30, 100, 100)).unwrap();
        let mut blocks: Vec<_> = p.instances.values().filter(|i| i.recorded).collect();
        blocks.sort_by_key(|i| i.start_frame);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].duration_frames, 10, "trimmed at the second press");
        assert_eq!(blocks[1].duration_frames, 30);
    }

    #[test]
    fn a_piano_release_sets_the_block_to_the_real_hold() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 10, 30, 100, 100)).unwrap().unwrap();
        p.cues.values_mut().find(|c| c.midi_key.as_ref() == Some(&k)).unwrap().default_mode = CueMode::Hold;
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 10, 70, 100, 0)).unwrap();
        assert_eq!(p.instances.get(&id).unwrap().duration_frames, 70);
    }

    #[test]
    fn a_trigger_release_never_changes_the_one_second_block() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 10, 30, 100, 100)).unwrap().unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 10, 70, 100, 0)).unwrap();
        assert_eq!(p.instances.get(&id).unwrap().duration_frames, 30);
    }

    #[test]
    fn cc_samples_build_one_envelope_and_extend_the_block() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = cc_key(1);
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 0, 30, 10, 10)).unwrap().unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 6, 6, 10, 90)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 0, 12, 10, 90)).unwrap();
        let inst = p.instances.get(&id).unwrap();
        assert_eq!(inst.mode, CueMode::Float);
        assert!(inst.envelope.len() >= 2);
        assert_eq!(inst.duration_frames, 13);
        assert!(inst.envelope.iter().all(|e| e.value_milli <= 1000));
    }

    #[test]
    fn fast_cc_turns_keep_the_last_packet_of_each_frame_and_no_tail() {
        let mut recorder = crate::record::MidiRecorder::new();
        let mut project = Project::new("Fast fader");
        let song = project.active_folder_id.clone();
        for (frame, value) in [(10, 0), (11, 110), (11, 120), (12, 10), (13, 65), (13, 70)] {
            let packet = crate::midi_in::MidiInEvent {
                port: "K".into(), channel: 1, kind: MidiControlKind::ControlChange,
                number: 40, value, on: true, at_secs: 0.0,
            };
            for gesture in recorder.feed(&packet, frame).gestures {
                apply(&mut project, &song, &gesture).unwrap();
            }
        }
        for gesture in recorder.flush(60) {
            apply(&mut project, &song, &gesture).unwrap();
        }
        let block = project.instances.values().next().unwrap();
        assert_eq!(project.instances.len(), 1);
        assert_eq!(block.duration_frames, 4);
        assert_eq!(block.envelope, [0, 120, 10, 70].into_iter().enumerate()
            .map(|(frame, value)| EnvPoint::clamped(frame as u64, milli_of(value))).collect::<Vec<_>>());
    }

    #[test]
    fn a_fader_packets_in_one_frame_keep_one_keyframe_with_the_last_value() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = cc_key(1);
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 10, 30, 10, 10))
            .unwrap().unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 10, 0, 10, 90)).unwrap();
        assert_eq!(p.instances[&id].duration_frames, 1);
        assert_eq!(p.instances[&id].envelope, vec![EnvPoint::clamped(0, milli_of(90))]);
    }

    #[test]
    fn an_earlier_fader_take_does_not_change_a_later_block() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = cc_key(1);
        let later = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 80, 30, 0, 0))
            .unwrap().unwrap();
        let earlier = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 10, 30, 10, 10))
            .unwrap().unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 17, 7, 10, 70)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 10, 8, 10, 90)).unwrap();
        assert_eq!(p.instances[&later].envelope, vec![EnvPoint::clamped(0, 0)]);
        assert_eq!(p.instances[&earlier].duration_frames, 9);
        assert_eq!(p.instances[&earlier].envelope.last(), Some(&EnvPoint::clamped(8, milli_of(90))));
    }

    #[test]
    fn recording_a_fader_at_an_existing_start_updates_the_new_take_after_deletions() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = cc_key(1);
        let press = |frame| gesture(&k, GesturePhase::Press, frame, 30, 10, 10);
        let a = apply(&mut p, &song, &press(30)).unwrap().unwrap();
        let b = apply(&mut p, &song, &press(60)).unwrap().unwrap();
        let old = apply(&mut p, &song, &press(90)).unwrap().unwrap();
        p.remove_instance(&a);
        p.remove_instance(&b);
        let new = apply(&mut p, &song, &press(90)).unwrap().unwrap();
        let end = gesture(&k, GesturePhase::Release, 90, 5, 10, 90);
        assert_eq!(apply(&mut p, &song, &end).unwrap().as_deref(), Some(new.as_str()));
        assert_eq!(p.instances[&new].duration_frames, 6);
        assert_eq!(p.instances[&old].duration_frames, 1);
    }

    #[test]
    fn a_fader_ride_keeps_a_falling_or_rising_curve_across_the_block() {
        // A real take is Press at t0, samples every six frames at their *own*
        // instants, then a Release that reports the final MIDI packet.
        // Each point lands at its own offset through that last frame.
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = cc_key(1);
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 10, 30, 10, 10)).unwrap().unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 16, 6, 10, 35)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 22, 12, 35, 70)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 28, 18, 70, 100)).unwrap();
        // The hand moved once more before letting go, so the release adds a point.
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 10, 24, 100, 120)).unwrap();
        let inst = p.instances.get(&id).unwrap();
        let ats: Vec<u64> = inst.envelope.iter().map(|e| e.at).collect();
        assert_eq!(ats, vec![0, 6, 12, 18, 24], "one point per sample instant: {ats:?}");
        assert_eq!(inst.duration_frames, 25, "frame 24 is included, with no hold after it");
        assert!(inst.envelope.windows(2).all(|w| w[0].value_milli <= w[1].value_milli));
    }

    #[test]
    fn a_deleted_row_is_forgotten_by_its_cue() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 0, 30, 100, 100)).unwrap();
        let lane = p.cues.values().find(|c| c.midi_key.as_ref() == Some(&k))
            .unwrap().midi_track.clone().unwrap();
        assert!(p.remove_lane_in(&song, &lane));
        let cue = p.cues.values().find(|c| c.midi_key.as_ref() == Some(&k)).unwrap();
        assert!(cue.midi_track.is_none(), "the cue must not point at a row that is gone");
        // The next press recreates a row rather than writing to a missing lane.
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 40, 30, 100, 100)).unwrap().unwrap();
        assert!(p.instances.get(&id).unwrap().track.to_lowercase().starts_with('r'));
    }

    #[test]
    fn a_program_change_gets_a_visible_block() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = MidiControlKey::new("K", 1, MidiControlKind::ProgramChange, 5);
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Point, 40, 1, 5, 5)).unwrap().unwrap();
        let inst = p.instances.get(&id).unwrap();
        assert_eq!(inst.duration_frames, p.rate.nominal().max(1) as u64,
                   "a one-frame program-change block is invisible");
        assert_eq!(inst.mode, CueMode::Trigger);
    }

    #[test]
    fn two_keys_may_share_one_address_and_each_keeps_its_row() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let a = key(60);
        let b = key(62);
        apply(&mut p, &song, &gesture(&a, GesturePhase::Press, 0, 30, 100, 100)).unwrap();
        apply(&mut p, &song, &gesture(&b, GesturePhase::Press, 0, 30, 100, 100)).unwrap();
        for c in p.cues.values_mut() {
            c.osc_address = "/composition/layers/1/clips/2/connect".into();
        }
        let ca = p.cues.values().find(|c| c.midi_key.as_ref() == Some(&a)).unwrap();
        let cb = p.cues.values().find(|c| c.midi_key.as_ref() == Some(&b)).unwrap();
        assert_eq!(ca.osc_address, cb.osc_address, "one address, two keys");
        assert_ne!(ca.midi_track, cb.midi_track, "each key keeps its own row");
        assert_eq!(p.cues.len(), 2, "sharing an address never merges two keys");
    }

    #[test]
    fn an_inbound_connect_creates_one_cue_per_address() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let a = p.cue_for_inbound_connect(&song, "/composition/layers/1/clips/2/connect", Some("Clip 2")).unwrap();
        let b = p.cue_for_inbound_connect(&song, "/composition/layers/1/clips/2/connect", Some("Clip 2")).unwrap();
        assert_eq!(a, b, "deduped by address");
        let c = p.cue_for_inbound_connect(&song, "/composition/layers/1/clips/3/connect", None).unwrap();
        assert_ne!(a, c);
        assert_eq!(p.cues.len(), 2);
    }
}

#[cfg(test)]
mod mode_tests {
    //! Tests 11 and 12 of the MIDI-REC spec: a mode never flips on one press, an
    //! explicit choice is final, and a project written before `mode_source` loads.
    use super::*;
    use crate::model::cue::{ModeSource, Protocol};

    fn project_with_cue(id: &str) -> Project {
        let mut p = Project::new("t");
        let mut cue = Cue::new(id, "MIDI C4 (60) · ch1");
        cue.folder_id = Some(p.active_folder_id.clone());
        cue.default_protocol = Protocol::Osc;
        p.cues.insert(id.to_string(), cue);
        p
    }

    #[test]
    fn one_observation_never_changes_the_mode() {
        let mut p = project_with_cue("c1");
        let out = apply_observation(&mut p, "c1", Some(CueMode::Hold), 2);
        assert_eq!(out, ModeOutcome::Waiting);
        assert_eq!(p.cues["c1"].default_mode, CueMode::Trigger, "one press is not proof");
    }

    #[test]
    fn two_identical_observations_change_the_mode() {
        let mut p = project_with_cue("c1");
        assert_eq!(apply_observation(&mut p, "c1", Some(CueMode::Hold), 2), ModeOutcome::Waiting);
        assert_eq!(apply_observation(&mut p, "c1", Some(CueMode::Hold), 2), ModeOutcome::Changed);
        assert_eq!(p.cues["c1"].default_mode, CueMode::Hold);
        assert_eq!(p.cues["c1"].mode_source, ModeSource::State);
    }

    #[test]
    fn a_contradicting_observation_resets_the_streak() {
        let mut p = project_with_cue("c1");
        apply_observation(&mut p, "c1", Some(CueMode::Hold), 2);
        apply_observation(&mut p, "c1", Some(CueMode::Trigger), 2);
        apply_observation(&mut p, "c1", Some(CueMode::Hold), 2);
        assert_eq!(p.cues["c1"].default_mode, CueMode::Trigger, "the streak restarted");
        apply_observation(&mut p, "c1", Some(CueMode::Hold), 2);
        assert_eq!(p.cues["c1"].default_mode, CueMode::Hold);
    }

    #[test]
    fn an_unknown_press_neither_counts_nor_resets_the_streak() {
        let mut p = project_with_cue("c1");
        apply_observation(&mut p, "c1", Some(CueMode::Hold), 2);
        apply_observation(&mut p, "c1", None, 2);
        apply_observation(&mut p, "c1", Some(CueMode::Hold), 2);
        assert_eq!(p.cues["c1"].default_mode, CueMode::Hold,
                   "an unreadable press must not throw away the run");
    }

    #[test]
    fn a_manual_choice_is_never_overwritten() {
        let mut p = project_with_cue("c1");
        p.cues.get_mut("c1").unwrap().mode_source = ModeSource::Manual;
        p.cues.get_mut("c1").unwrap().default_mode = CueMode::Trigger;
        for _ in 0..5 {
            assert_eq!(apply_observation(&mut p, "c1", Some(CueMode::Hold), 2), ModeOutcome::Manual);
        }
        assert_eq!(p.cues["c1"].default_mode, CueMode::Trigger);
        assert_eq!(p.cues["c1"].mode_source, ModeSource::Manual);
    }

    #[test]
    fn an_unknown_press_keeps_the_mode_and_marks_it_inherited() {
        let mut p = project_with_cue("c1");
        p.cues.get_mut("c1").unwrap().default_mode = CueMode::Hold;
        let out = apply_observation(&mut p, "c1", None, 2);
        assert_eq!(out, ModeOutcome::Inherited);
        assert_eq!(p.cues["c1"].default_mode, CueMode::Hold);
        assert_eq!(p.cues["c1"].mode_source, ModeSource::Inherit);
    }

    #[test]
    fn an_already_inferred_mode_is_not_rewritten_on_every_press() {
        let mut p = project_with_cue("c1");
        p.cues.get_mut("c1").unwrap().default_mode = CueMode::Hold;
        p.cues.get_mut("c1").unwrap().mode_source = ModeSource::State;
        let before = p.revision;
        assert_eq!(apply_observation(&mut p, "c1", Some(CueMode::Hold), 2), ModeOutcome::Waiting);
        assert_eq!(p.revision, before, "no churn when nothing changed");
    }

    #[test]
    fn a_deleted_cue_is_not_an_error() {
        let mut p = project_with_cue("c1");
        assert_eq!(apply_observation(&mut p, "gone", Some(CueMode::Hold), 2), ModeOutcome::Inherited);
    }

    #[test]
    fn resizing_only_touches_the_press_that_produced_them() {
        let mut p = project_with_cue("c1");
        let song = p.active_folder_id.clone();
        let k = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
        let old = apply(&mut p, &song, &gesture_of(&k, GesturePhase::Press, 0, 30)).unwrap().unwrap();
        let new = apply(&mut p, &song, &gesture_of(&k, GesturePhase::Press, 200, 30)).unwrap().unwrap();
        assert_eq!(p.instances[&old].duration_frames, 30);
        resize_press_blocks(&mut p, &[new.clone()], CueMode::Hold, Some(75), 30);
        assert_eq!(p.instances[&new].duration_frames, 75);
        assert_eq!(p.instances[&new].mode, CueMode::Hold);
        assert_eq!(p.instances[&old].duration_frames, 30, "an earlier take keeps its length");
    }

    #[test]
    fn a_trigger_never_stretches_a_block_past_the_default() {
        let mut p = project_with_cue("c1");
        let song = p.active_folder_id.clone();
        let k = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
        let id = apply(&mut p, &song, &gesture_of(&k, GesturePhase::Press, 0, 30)).unwrap().unwrap();
        p.instances.get_mut(&id).unwrap().duration_frames = 90;
        resize_press_blocks(&mut p, &[id.clone()], CueMode::Trigger, Some(200), 30);
        assert_eq!(p.instances[&id].duration_frames, 30);
    }

    fn gesture_of(k: &MidiControlKey, phase: GesturePhase, start: u64, dur: u64) -> Gesture {
        Gesture { key: k.clone(), channel: 1, kind: k.kind, phase, start_frame: start,
                  duration_frames: dur, value_start: 100, value_end: if phase == GesturePhase::Release { 0 } else { 100 } }
    }

    #[test]
    fn one_key_bound_to_three_addresses_records_three_cues() {
        // The operator mapped CC40 to three controls in Resolume. Each address has
        // its own cue and row; one move of the fader must write all three.
        let mut p = project_with_cue("c1");
        let song = p.active_folder_id.clone();
        p.cues.remove("c1");
        let key = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 40);
        for (i, addr) in [
            "/composition/layers/1/video/opacity",
            "/composition/layers/2/video/opacity",
            "/composition/layers/3/video/opacity",
        ].iter().enumerate() {
            let id = format!("c{i}");
            let mut cue = Cue::new(id.clone(), format!("Layer {} · Opacity", i + 1));
            cue.folder_id = Some(song.clone());
            cue.midi_key = Some(key.clone());
            cue.osc_address = addr.to_string();
            p.cues.insert(id.clone(), cue);
            // Rows are claimed per cue: one key may drive three addresses, and each
            // of those cues records on its own lane.
            p.ensure_row_for_cue(&id).unwrap();
        }
        let press = Gesture { key: key.clone(), channel: 1, kind: MidiControlKind::ControlChange,
            phase: GesturePhase::Press, start_frame: 0, duration_frames: 30,
            value_start: 100, value_end: 100 };
        apply(&mut p, &song, &press).unwrap();
        let blocks = p.instances.values().filter(|i| i.folder_id == song).count();
        assert_eq!(blocks, 3, "every address of the key records its own block");
        let rows: std::collections::HashSet<&str> =
            p.instances.values().map(|i| i.track.as_str()).collect();
        assert_eq!(rows.len(), 3, "and each block is on its own row");
    }

    #[test]
    fn a_clip_pressed_in_resolume_records_on_the_key_that_already_owns_it() {
        // Resolume reports the clip the operator clicked, with no MIDI involved.
        // The clip is taught to a key, so the block belongs on that key's row.
        let mut p = project_with_cue("k1");
        let song = p.active_folder_id.clone();
        p.cues.get_mut("k1").unwrap().midi_key =
            Some(MidiControlKey::new("K", 1, MidiControlKind::Note, 16));
        p.cues.get_mut("k1").unwrap().osc_address =
            "/composition/layers/1/clips/2/connect".into();
        let row = p.midi_row_for(&song, &p.cues["k1"].midi_key.clone().unwrap()).unwrap();

        let before = p.cues.len();
        let id = record_connect_block(&mut p, "k1", 300).unwrap();
        assert_eq!(p.cues.len(), before, "no second cue is created for one clip");
        let inst = &p.instances[&id];
        assert_eq!(inst.cue_id, "k1");
        assert_eq!(inst.track, row, "the block lands on the key's R lane");
        assert!(inst.recorded);
    }

    #[test]
    fn a_connect_block_cuts_the_previous_one_at_its_start() {
        // A Trigger row never holds two overlapping blocks: clicking the clip
        // again ends the block it lands inside, exactly like a key press.
        let mut p = project_with_cue("c1");
        p.cues.get_mut("c1").unwrap().default_mode = CueMode::Trigger;
        let first = record_connect_block(&mut p, "c1", 0).unwrap();
        let second = record_connect_block(&mut p, "c1", 10).unwrap();
        assert_eq!(p.instances[&first].duration_frames, 10);
        assert_eq!(p.instances[&second].duration_frames, 30);
    }

    #[test]
    fn a_piano_connect_block_does_not_cut_the_previous_one() {
        let mut p = project_with_cue("c1");
        p.cues.get_mut("c1").unwrap().default_mode = CueMode::Hold;
        let first = record_connect_block(&mut p, "c1", 0).unwrap();
        let second = record_connect_block(&mut p, "c1", 10).unwrap();
        assert_eq!(p.instances[&first].duration_frames, 30, "Piano blocks may overlap");
        assert_eq!(p.instances[&second].duration_frames, 30);
    }

    #[test]
    fn a_legacy_document_with_piano_flags_migrates_to_mode_source() {
        let json = serde_json::json!({
            "schema_version": 6, "name": "t", "rate": {"num": 30, "den": 1},
            "active_folder_id": "main",
            "folders": [{"id": "main", "name": "Chính", "children": [], "tracks": []}],
            "cues": {
                "a": {"id": "a", "folder_id": "main", "name": "CHOSEN", "piano_choice_made": true},
                "b": {"id": "b", "folder_id": "main", "name": "DETECTED", "piano_detected": true}
            },
            "instances": {}
        });
        let loaded = crate::persist::migrate(json).unwrap();
        assert_eq!(loaded.project.cues["a"].mode_source, ModeSource::Manual,
                   "an explicit choice must survive the migration");
        assert_eq!(loaded.project.cues["b"].mode_source, ModeSource::Default,
                   "an inference was never a choice");
    }

    #[test]
    fn a_document_without_mode_source_opens_without_error() {
        let json = serde_json::json!({
            "schema_version": 6, "name": "t", "rate": {"num": 30, "den": 1},
            "active_folder_id": "main",
            "folders": [{"id": "main", "name": "Chính", "children": [], "tracks": []}],
            "cues": {"c1": {"id": "c1", "folder_id": "main", "name": "OLD"}},
            "instances": {}
        });
        let loaded = crate::persist::migrate(json).unwrap();
        assert_eq!(loaded.project.cues["c1"].mode_source, ModeSource::Default);
        assert!(loaded.project.cues["c1"].mode_observation.is_none());
    }
}
