//! Turning a stream of MIDI events into gestures the document can apply.
//!
//! The rules come straight from the operator, and each one is enforced here rather
//! than in the UI so a different front end cannot drift from them:
//!
//!   * **one lane per distinct control** — key, fader, knob, wheel. The lane is the
//!     cue's `midi_track`; the recorder only reports *which control* moved, so it
//!     never needs the document.
//!   * **the port is part of the control** — C3 on two keyboards is two lanes.
//!   * **a note press is a block of a fixed length** — one second by default, and a
//!     still-held note does not lengthen it. Only a Piano cue lengthens a block, and
//!     that decision belongs to the document, not here.
//!   * **a release reports the real hold** — the document applies it only in Piano
//!     mode, so the recorder measures and does not decide.
//!   * **a continuous control is a stream of samples** — the document turns them
//!     into one envelope.
//!
//! The recorder is pure: hand it events and a frame, it hands back gestures. That
//! keeps it testable without a port and without a document.

use std::collections::BTreeMap;

use crate::model::midi_capture::{MidiControlKey, MidiControlKind};
use crate::midi_in::MidiInEvent;

/// What happened to a control at one instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GesturePhase {
    /// A key went down (or a fader started moving).
    Press,
    /// One sampled value of a continuous control, mid-move.
    Sample,
    /// The key came up, or the fader went quiet.
    Release,
    /// A discrete program change.
    Point,
}

/// One thing the document should record.
///
/// `duration_frames` is the *measured* length: the fixed default for a press, the
/// real hold for a release, and the distance from the last sample for a mid-move
/// sample. The document decides which of those it uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Gesture {
    pub key: MidiControlKey,
    pub channel: u8,
    pub kind: MidiControlKind,
    pub phase: GesturePhase,
    pub start_frame: u64,
    pub duration_frames: u64,
    pub value_start: u8,
    pub value_end: u8,
}

/// Result of feeding one event or one tick.
#[derive(Debug, Default, PartialEq)]
pub struct RecorderOutput {
    pub gestures: Vec<Gesture>,
}

/// How long a continuous control accumulates before a sample is emitted, in frames.
///
/// Six frames is 5 Hz at 30 fps: coarse enough that a fader move is a handful of
/// points, fine enough that the curve is still readable.
pub const CC_WINDOW_FRAMES: u64 = 6;

/// Shortest gesture that can be recorded. A block with zero length is invisible on
/// the timeline, which reads as "the move was lost".
pub const MIN_CAPTURE_FRAMES: u64 = 1;

/// One control that has been pressed and not yet released.
#[derive(Debug, Clone)]
struct Open {
    start_frame: u64,
    value_start: u8,
    value_end: u8,
    channel: u8,
    /// Frame of the last emitted sample (continuous controls only).
    last_sample: u64,
}

/// The live recorder state for one show.
#[derive(Debug)]
pub struct MidiRecorder {
    open: BTreeMap<MidiControlKey, Open>,
    /// Frames a press should last when the operator does not hold it longer.
    default_frames: u64,
}

impl Default for MidiRecorder {
    fn default() -> Self {
        MidiRecorder { open: BTreeMap::new(), default_frames: 30 }
    }
}

impl MidiRecorder {
    pub fn new() -> Self { Self::default() }

    /// Set the "one second" of this project, in frames. Never zero.
    pub fn set_default_frames(&mut self, frames: u64) {
        self.default_frames = frames.max(MIN_CAPTURE_FRAMES);
    }

    pub fn default_frames(&self) -> u64 { self.default_frames }

    /// Forget every control currently held.
    ///
    /// A fader has no release: the recorder decides a fader has ended only after
    /// it has been silent for a second. That state is meaningless across a song
    /// change — the take it belonged to is over — and keeping it made the first
    /// move in the next song arrive as a *sample* of a block that does not exist
    /// there, so it recorded nothing at all.
    pub fn reset(&mut self) {
        self.open.clear();
    }

    /// The controls currently held down, for the MIDI tab's live readout.
    pub fn open_count(&self) -> usize { self.open.len() }

    pub fn is_open(&self, key: &MidiControlKey) -> bool { self.open.contains_key(key) }

    /// Feed one event.
    pub fn feed(&mut self, ev: &MidiInEvent, frame: u64) -> RecorderOutput {
        let key = ev.key();
        let mut out = RecorderOutput::default();
        match ev.kind {
            MidiControlKind::Note => {
                if ev.on {
                    // A press always reports the *fixed* length. Holding longer
                    // must not stretch a Trigger block: only a Piano cue uses the
                    // measured hold, and that arrives with the release below.
                    self.open.insert(key.clone(), Open {
                        start_frame: frame,
                        value_start: ev.value,
                        value_end: ev.value,
                        channel: ev.channel,
                        last_sample: frame,
                    });
                    out.gestures.push(Gesture {
                        key, channel: ev.channel, kind: ev.kind,
                        phase: GesturePhase::Press,
                        start_frame: frame,
                        duration_frames: self.default_frames,
                        value_start: ev.value,
                        value_end: ev.value,
                    });
                } else if let Some(rec) = self.open.remove(&key) {
                    out.gestures.push(Gesture {
                        key, channel: ev.channel, kind: ev.kind,
                        phase: GesturePhase::Release,
                        start_frame: rec.start_frame,
                        duration_frames: frame.saturating_sub(rec.start_frame).max(MIN_CAPTURE_FRAMES),
                        value_start: rec.value_start,
                        value_end: ev.value,
                    });
                }
            }
            MidiControlKind::ControlChange | MidiControlKind::PitchBend => {
                // A fader that has been quiet for longer than the default block is
                // a *new* stroke: it starts its own block, so moving the same fader
                // twice leaves two blocks rather than stretching one across the
                // whole take. `tick` normally closes it first; this covers the case
                // where the next event arrives before the next tick.
                let restarted = self.open.get(&key)
                    .is_some_and(|rec| frame >= rec.last_sample + self.default_frames);
                if restarted { self.open.remove(&key); }
                match self.open.get_mut(&key) {
                    Some(rec) => {
                        // Only report a sample once the window has elapsed, so a
                        // dense stream becomes a readable curve, not a blizzard.
                        let due = frame >= rec.last_sample + CC_WINDOW_FRAMES;
                        let previous = rec.value_end;
                        rec.value_end = ev.value;
                        rec.channel = ev.channel;
                        if due {
                            let since = frame.saturating_sub(rec.last_sample);
                            rec.last_sample = frame;
                            out.gestures.push(Gesture {
                                key, channel: ev.channel, kind: ev.kind,
                                phase: GesturePhase::Sample,
                                // The sample's own instant, not the press: the document
                                // places the envelope point at `start - block start`, so
                                // a press frame here would pile every point on frame 0.
                                start_frame: frame,
                                duration_frames: since.max(MIN_CAPTURE_FRAMES),
                                value_start: previous,
                                value_end: ev.value,
                            });
                        }
                    }
                    None => {
                        self.open.insert(key.clone(), Open {
                            start_frame: frame,
                            value_start: ev.value,
                            value_end: ev.value,
                            channel: ev.channel,
                            last_sample: frame,
                        });
                        out.gestures.push(Gesture {
                            key, channel: ev.channel, kind: ev.kind,
                            phase: GesturePhase::Press,
                            start_frame: frame,
                            duration_frames: self.default_frames,
                            value_start: ev.value,
                            value_end: ev.value,
                        });
                    }
                }
            }
            MidiControlKind::ProgramChange => {
                out.gestures.push(Gesture {
                    key, channel: ev.channel, kind: ev.kind,
                    phase: GesturePhase::Point,
                    start_frame: frame,
                    duration_frames: MIN_CAPTURE_FRAMES,
                    value_start: ev.value,
                    value_end: ev.value,
                });
            }
        }
        out
    }

    /// Advance time without an event: closes a continuous control that has gone
    /// quiet. A note is closed only by its release or by `flush`.
    pub fn tick(&mut self, frame: u64) -> RecorderOutput {
        let mut out = RecorderOutput::default();
        // Only a *continuous* control can go quiet: silence is how a fader ends.
        // A key that is still held has not ended, and closing it here would cut a
        // Piano hold to one second and then drop the real note-off on the floor.
        let quiet: Vec<MidiControlKey> = self.open.iter()
            .filter(|(k, rec)| {
                matches!(k.kind, MidiControlKind::ControlChange | MidiControlKind::PitchBend)
                    && frame >= rec.last_sample + self.default_frames
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in quiet {
            if let Some(rec) = self.open.remove(&key) {
                out.gestures.push(Gesture {
                    key: key.clone(), channel: rec.channel, kind: key.kind,
                    phase: GesturePhase::Release,
                    start_frame: rec.start_frame,
                    duration_frames: frame.saturating_sub(rec.start_frame).max(MIN_CAPTURE_FRAMES),
                    value_start: rec.value_start,
                    value_end: rec.value_end,
                });
            }
        }
        out
    }

    /// Close every open control at `frame`. Called when recording stops, so a note
    /// still held down does not run to the end of the show.
    pub fn flush(&mut self, frame: u64) -> Vec<Gesture> {
        let open = std::mem::take(&mut self.open);
        let mut out = Vec::new();
        for (key, rec) in open {
            out.push(Gesture {
                key: key.clone(), channel: rec.channel, kind: key.kind,
                phase: GesturePhase::Release,
                start_frame: rec.start_frame,
                duration_frames: frame.saturating_sub(rec.start_frame).max(MIN_CAPTURE_FRAMES),
                value_start: rec.value_start,
                value_end: rec.value_end,
            });
        }
        out.sort_by_key(|g| (g.start_frame, g.key.clone()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::midi_capture::MidiControlKind;

    fn note(port: &str, n: u8, on: bool, vel: u8, at: f64) -> MidiInEvent {
        MidiInEvent {
            port: port.into(), channel: 1, kind: MidiControlKind::Note,
            number: n, value: vel, on, at_secs: at,
        }
    }

    fn cc(port: &str, num: u8, value: u8, at: f64) -> MidiInEvent {
        MidiInEvent {
            port: port.into(), channel: 1, kind: MidiControlKind::ControlChange,
            number: num, value, on: true, at_secs: at,
        }
    }

    #[test]
    fn a_reset_forgets_controls_held_across_a_song_change() {
        // A fader has no release: it stays open until it has been silent for a
        // second. Across a song change that state is meaningless, and leaving it
        // made the next song's first move arrive as a sample of a block that does
        // not exist, so nothing was recorded.
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&cc("K", 40, 100, 0.0), 0);
        assert_eq!(r.open_count(), 1);
        r.reset();
        assert_eq!(r.open_count(), 0, "the new take starts clean");
        let out = r.feed(&cc("K", 40, 90, 0.0), 0);
        assert_eq!(out.gestures[0].phase, GesturePhase::Press,
                   "the first move is a new block, not a sample of a stale one");
    }

    #[test]
    fn a_fader_moved_again_after_a_pause_starts_a_second_block() {
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&cc("K", 40, 100, 0.0), 0);
        // Long enough to be a new stroke, without a tick in between.
        let out = r.feed(&cc("K", 40, 20, 1.0), 60);
        assert_eq!(out.gestures.len(), 1);
        assert_eq!(out.gestures[0].phase, GesturePhase::Press);
        assert_eq!(out.gestures[0].start_frame, 60);
    }

    #[test]
    fn a_fader_still_moving_keeps_one_block() {
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&cc("K", 40, 100, 0.0), 0);
        // Sampling is rate-limited to one point per CC_WINDOW_FRAMES.
        let out = r.feed(&cc("K", 40, 90, 1.0), CC_WINDOW_FRAMES);
        assert_eq!(out.gestures[0].phase, GesturePhase::Sample,
                   "a dense stream is one block with an envelope");
    }

    #[test]
    fn a_note_press_emits_a_one_second_press_gesture_immediately() {
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        let out = r.feed(&note("K", 60, true, 100, 0.0), 30);
        assert_eq!(out.gestures.len(), 1);
        let g = &out.gestures[0];
        assert_eq!(g.phase, GesturePhase::Press);
        assert_eq!((g.start_frame, g.duration_frames), (30, 30));
    }

    #[test]
    fn a_trigger_release_reports_the_real_hold_and_keeps_the_default() {
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&note("K", 60, true, 100, 0.0), 30);
        let out = r.feed(&note("K", 60, false, 0, 0.0), 75);
        assert_eq!(out.gestures.len(), 1);
        assert_eq!(out.gestures[0].phase, GesturePhase::Release);
        assert_eq!(out.gestures[0].duration_frames, 45, "real hold, applied only in Piano");
    }

    #[test]
    fn a_second_press_inside_the_window_emits_press_before_release() {
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&note("K", 60, true, 100, 0.0), 10);
        let out = r.feed(&note("K", 60, true, 100, 0.0), 20);
        assert_eq!(out.gestures[0].phase, GesturePhase::Press);
        assert_eq!(out.gestures[0].start_frame, 20);
    }

    #[test]
    fn a_held_note_is_closed_by_its_release_not_by_the_idle_tick() {
        // A Piano block is the *real* hold. The idle tick exists for faders that
        // stopped moving; letting it fire for notes cut every hold to one second
        // and then swallowed the real release.
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&note("K", 60, true, 100, 0.0), 10);
        let idle = r.tick(50);
        assert!(idle.gestures.is_empty(), "got {:?}", idle.gestures);
        let off = r.feed(&note("K", 60, false, 0, 0.0), 80);
        assert_eq!(off.gestures[0].phase, GesturePhase::Release);
        assert_eq!(off.gestures[0].duration_frames, 70, "the real hold");
    }

    #[test]
    fn a_sample_reports_its_own_frame_so_the_curve_is_a_curve() {
        // The document places an envelope point at `sample.start - block.start`, so
        // a sample that reported the press frame would pile every point on frame 0
        // and the fader's travel would be lost.
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&cc("K", 7, 10, 0.0), 0);
        let s1 = r.feed(&cc("K", 7, 40, 0.0), 12);
        let s2 = r.feed(&cc("K", 7, 90, 0.0), 24);
        assert_eq!(s1.gestures[0].phase, GesturePhase::Sample);
        assert_eq!(s1.gestures[0].start_frame, 12);
        assert_eq!(s2.gestures[0].start_frame, 24);
        assert!(s1.gestures[0].start_frame < s2.gestures[0].start_frame,
                "samples must be an increasing curve");
    }

    #[test]
    fn a_cc_move_is_press_then_samples_then_release_after_idle() {
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        let first = r.feed(&cc("K", 7, 10, 0.0), 0);
        assert_eq!(first.gestures[0].phase, GesturePhase::Press);
        let mid = r.feed(&cc("K", 7, 90, 0.0), 12);
        assert!(mid.gestures.iter().all(|g| g.phase == GesturePhase::Sample));
        assert_eq!(mid.gestures[0].value_end, 90);
        let idle = r.tick(50);
        assert_eq!(idle.gestures[0].phase, GesturePhase::Release);
    }

    #[test]
    fn a_flush_closes_open_notes_with_the_real_hold() {
        let mut r = MidiRecorder::new();
        r.set_default_frames(30);
        r.feed(&note("K", 60, true, 100, 0.0), 10);
        let flushed = r.flush(80);
        assert_eq!(flushed[0].phase, GesturePhase::Release);
        assert_eq!(flushed[0].duration_frames, 70);
        assert_eq!(r.open_count(), 0);
    }

    #[test]
    fn program_change_is_a_single_point() {
        let mut r = MidiRecorder::new();
        let ev = MidiInEvent {
            port: "K".into(), channel: 1, kind: MidiControlKind::ProgramChange,
            number: 5, value: 5, on: true, at_secs: 0.0,
        };
        let out = r.feed(&ev, 42);
        assert_eq!(out.gestures[0].phase, GesturePhase::Point);
        assert_eq!(out.gestures[0].start_frame, 42);
    }

    #[test]
    fn different_ports_are_different_controls() {
        let mut r = MidiRecorder::new();
        r.feed(&note("A", 60, true, 90, 0.0), 0);
        r.feed(&note("B", 60, true, 90, 0.0), 0);
        assert_eq!(r.open_count(), 2, "C4 on two keyboards is two controls");
    }
}
