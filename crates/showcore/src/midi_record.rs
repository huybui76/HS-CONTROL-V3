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

use crate::model::cue::{Cue, CueMode};
use crate::model::instance::{CueInstance, EnvPoint};
use crate::model::midi_capture::{MidiControlKey, MidiControlKind};
use crate::model::project::{Project, ProjectError};
use crate::record::{Gesture, GesturePhase, CC_WINDOW_FRAMES, MIN_CAPTURE_FRAMES};

/// A 7-bit MIDI value as an envelope value in thousandths.
pub fn milli_of(v: u8) -> u16 {
    ((v as u32 * 1000) / 127).min(1000) as u16
}

/// Colours a freshly recorded cue cycles through, so neighbouring rows differ.
const PALETTE: [&str; 6] = ["#46f0b0", "#e0492f", "#e07b2f", "#3fbf6a", "#4aa3e0", "#b06fe0"];

/// Apply one gesture. Returns the id of the block it touched, when it touched one.
pub fn apply(project: &mut Project, song: &str, g: &Gesture) -> Result<Option<String>, ProjectError> {
    let cue_id = ensure_cue(project, song, &g.key, g.kind)?;
    let default_frames = project.rate.nominal().max(1) as u64;
    let continuous = !matches!(g.kind, MidiControlKind::Note | MidiControlKind::ProgramChange);

    match g.phase {
        GesturePhase::Press => {
            if continuous {
                let id = new_instance(project, &cue_id, g.start_frame, default_frames)?;
                if let Some(inst) = project.instances.get_mut(&id) {
                    inst.mode = CueMode::Float;
                    inst.envelope = vec![EnvPoint::clamped(0, milli_of(g.value_start))];
                }
                project.revision += 1;
                Ok(Some(id))
            } else {
                // Trigger: retriggering cuts the block it lands inside, so blocks
                // never overlap on a row. Piano keeps both, because its block ends
                // on the release rather than on a fixed window.
                let mode = project.cues.get(&cue_id).map(|c| c.default_mode).unwrap_or_default();
                if mode != CueMode::Hold {
                    trim_at(project, &cue_id, g.start_frame);
                }
                Ok(Some(new_instance(project, &cue_id, g.start_frame, default_frames)?))
            }
        }
        GesturePhase::Sample => {
            let Some(id) = newest_block(project, &cue_id) else { return Ok(None) };
            if let Some(inst) = project.instances.get_mut(&id) {
                let at = g.start_frame.saturating_sub(inst.start_frame);
                let last = inst.envelope.last().map(|p| p.at).unwrap_or(0);
                if at >= last + CC_WINDOW_FRAMES {
                    inst.envelope.push(EnvPoint::clamped(at, milli_of(g.value_end)));
                    inst.duration_frames = inst.duration_frames.max(at + default_frames);
                    project.revision += 1;
                }
            }
            Ok(Some(id))
        }
        GesturePhase::Release => {
            let Some(id) = newest_block(project, &cue_id) else { return Ok(None) };
            let mode = project.cues.get(&cue_id).map(|c| c.default_mode).unwrap_or_default();
            if let Some(inst) = project.instances.get_mut(&id) {
                if continuous {
                    // A Release reports where the press *began*; the fader does not
                    // stop there. The point belongs at the release instant, which is
                    // start + the measured hold.
                    let at = g.start_frame.saturating_add(g.duration_frames)
                        .saturating_sub(inst.start_frame);
                    if inst.envelope.last().map(|p| p.value_milli) != Some(milli_of(g.value_end)) {
                        inst.envelope.push(EnvPoint::clamped(at, milli_of(g.value_end)));
                    }
                    // The last value holds for one default length, so the curve stays
                    // visible after the hand has left the fader.
                    inst.duration_frames = inst.duration_frames.max(at + default_frames);
                    project.revision += 1;
                } else if mode == CueMode::Hold {
                    // Piano: the measured hold *is* the block length.
                    inst.duration_frames = g.duration_frames.max(MIN_CAPTURE_FRAMES);
                    project.revision += 1;
                }
            }
            Ok(Some(id))
        }
        GesturePhase::Point => {
            // A program change is a one-shot like a note press: it gets the same
            // default length, so its block is visible and its cue fires normally.
            Ok(Some(new_instance(project, &cue_id, g.start_frame, default_frames)?))
        }
    }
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
    // An address is learned, never guessed: an unbound cue is silent until
    // Resolume answers, and the Inspector shows it as "chưa gán".
    cue.osc_address = String::new();
    project.cues.insert(id.clone(), cue);
    if let Some(f) = project.folders.iter_mut().find(|f| f.id == song) {
        f.children.push(id.clone());
    }
    project.revision += 1;
    Ok(id)
}

/// Append one recorded block on the cue's row.
fn new_instance(
    project: &mut Project,
    cue_id: &str,
    start_frame: u64,
    duration_frames: u64,
) -> Result<String, ProjectError> {
    let cue = project.cues.get(cue_id).cloned()
        .ok_or_else(|| ProjectError::UnknownFolder(cue_id.to_string()))?;
    let track = match cue.midi_track.clone() {
        Some(t) if project.folders.iter().any(|f| f.tracks.iter().any(|x| x.id == t)) => t,
        _ => {
            // The row was deleted underneath us: recreate it so the block always
            // has somewhere to live.
            if let (Some(song), Some(key)) = (cue.folder_id.clone(), cue.midi_key.clone()) {
                project.midi_row_for(&song, &key)?
            } else {
                "r1".to_string()
            }
        }
    };
    if let Some(c) = project.cues.get_mut(cue_id) {
        c.midi_track = Some(track.clone());
    }
    let mut n = project.instances.len() + 1;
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
        .filter(|i| i.cue_id == cue_id && i.start_frame < at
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
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 0, 6, 10, 90)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 0, 12, 10, 90)).unwrap();
        let inst = p.instances.get(&id).unwrap();
        assert_eq!(inst.mode, CueMode::Float);
        assert!(inst.envelope.len() >= 2);
        assert!(inst.duration_frames >= 30);
        assert!(inst.envelope.iter().all(|e| e.value_milli <= 1000));
    }

    #[test]
    fn a_fader_ride_keeps_a_falling_or_rising_curve_across_the_block() {
        // A real take is Press at t0, samples every six frames at their *own*
        // instants, then a Release that reports the instant the hand left the
        // fader. Every point must land at its own offset and the block must grow
        // to cover the last value plus a hold.
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = cc_key(1);
        let id = apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 10, 30, 10, 10)).unwrap().unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 16, 6, 10, 35)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 22, 6, 35, 70)).unwrap();
        apply(&mut p, &song, &gesture(&k, GesturePhase::Sample, 28, 6, 70, 100)).unwrap();
        // The hand moved once more before letting go, so the release adds a point.
        apply(&mut p, &song, &gesture(&k, GesturePhase::Release, 10, 24, 100, 120)).unwrap();
        let inst = p.instances.get(&id).unwrap();
        let ats: Vec<u64> = inst.envelope.iter().map(|e| e.at).collect();
        assert_eq!(ats, vec![0, 6, 12, 18, 24], "one point per sample instant: {ats:?}");
        assert!(inst.duration_frames >= 24 + 30, "the last value holds a second");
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
