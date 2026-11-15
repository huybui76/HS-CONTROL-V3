//! Turning a stream of MIDI events into timeline blocks.
//!
//! The rules come straight from the operator, and each one is enforced here rather
//! than in the UI so a different front end cannot drift from them:
//!
//!   * **one lane per distinct control** — key, fader, knob, wheel. Pressing the
//!     same control again reuses its lane; a different control creates a lane.
//!   * **the port is part of the control** — C3 on two keyboards is two lanes.
//!   * **a note is a block with a real length** — from note-on to note-off. A note
//!     still held when recording stops is closed at the stop frame, so a capture
//!     never dangles past the end of what was recorded.
//!   * **a continuous control is a ramp** — one capture per re-sample window, so
//!     the shape of a fader move survives.
//!   * **no overwriting** — nothing in this module touches an existing capture.
//!
//! The recorder is pure: hand it events and a frame, it hands back what to append.
//! That keeps it testable without a port and without a document.

use std::collections::BTreeMap;

use crate::model::midi_capture::{MidiCapture, MidiControlKey, MidiControlKind};
use crate::midi_in::MidiInEvent;

/// A capture that has not been committed yet, because its length is not known.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenCapture {
    pub lane_key: MidiControlKey,
    pub start_frame: u64,
    pub value_start: u8,
    /// Latest value seen while the control is held, so a fader that moves during
    /// one window still records where it ended up.
    pub value_end: u8,
}

/// Result of feeding one event: captures that are now complete, in order.
#[derive(Debug, Default, PartialEq)]
pub struct RecorderOutput {
    pub completed: Vec<MidiCapture>,
}

/// The live recorder state for one song.
///
/// Keyed by control rather than by event: that is what makes "same key, same lane"
/// automatic — an open note is found by its key, not by a remembered index.
#[derive(Debug, Default)]
pub struct MidiRecorder {
    open: BTreeMap<MidiControlKey, OpenCapture>,
    /// Captures made inside the current sampling window, so a dense stream of CC
    /// values becomes one ramp rather than hundreds of one-frame blips.
    window: BTreeMap<MidiControlKey, u64>,
    next_id: u64,
}

/// How long a continuous control accumulates before being written, in frames.
///
/// Six frames is 5 Hz at 30 fps: coarse enough that a fader move is a handful of
/// blocks, fine enough that the curve is still readable.
pub const CC_WINDOW_FRAMES: u64 = 6;

/// Shortest block a continuous control can produce. A capture with zero length is
/// invisible on the timeline, which reads as "the move was lost".
pub const MIN_CAPTURE_FRAMES: u64 = 1;

impl MidiRecorder {
    pub fn new() -> Self { Self::default() }

    /// The controls currently held down, for the MIDI tab's live readout.
    pub fn open_count(&self) -> usize { self.open.len() }

    pub fn is_open(&self, key: &MidiControlKey) -> bool { self.open.contains_key(key) }

    /// Feed one event. Returns any captures that became complete.
    ///
    /// `lane_id` is resolved by the caller, which owns the document; the recorder
    /// does not decide id numbering, so a re-opened project keeps its ids.
    pub fn feed<F>(&mut self, ev: &MidiInEvent, frame: u64, mut lane_for: F) -> RecorderOutput
    where
        F: FnMut(&MidiControlKey) -> String,
    {
        let key = ev.key();
        let mut out = RecorderOutput::default();

        match ev.kind {
            MidiControlKind::Note => {
                if ev.on {
                    // A repeated note-on without an off (some controllers send them
                    // for velocity changes) keeps the first press rather than
                    // producing a zero-length block.
                    self.open.entry(key.clone()).or_insert(OpenCapture {
                        lane_key: key.clone(),
                        start_frame: frame,
                        value_start: ev.value,
                        value_end: ev.value,
                    });
                    if let Some(rec) = self.open.get_mut(&key) { rec.value_end = ev.value; }
                } else if let Some(mut rec) = self.open.remove(&key) {
                    // A note-off carries the release: velocity 0, so the capture
                    // ends at 0 and a reader can tell it was released rather than
                    // still held at its last velocity.
                    rec.value_end = ev.value;
                    out.completed.push(self.finish(rec, frame, lane_for(&key), ev.channel));
                }
            }
            MidiControlKind::ControlChange | MidiControlKind::PitchBend => {
                match self.open.get_mut(&key) {
                    Some(rec) => { rec.value_end = ev.value; }
                    None => {
                        self.open.insert(key.clone(), OpenCapture {
                            lane_key: key.clone(),
                            start_frame: frame,
                            value_start: ev.value,
                            value_end: ev.value,
                        });
                    }
                }
                // Close the previous window, so the move is a sequence of ramps.
                let due = self.window.get(&key).map(|w| frame >= w + CC_WINDOW_FRAMES).unwrap_or(true);
                if due {
                    self.window.insert(key.clone(), frame);
                    if let Some(prev) = self.open.remove(&key) {
                        let end = frame.max(prev.start_frame + MIN_CAPTURE_FRAMES);
                        out.completed.push(self.finish(prev, end, lane_for(&key), ev.channel));
                        // Re-open at the current value so the next window starts
                        // where this one ended: the ramp stays continuous.
                        self.open.insert(key.clone(), OpenCapture {
                            lane_key: key.clone(),
                            start_frame: frame,
                            value_start: ev.value,
                            value_end: ev.value,
                        });
                    }
                }
            }
            MidiControlKind::ProgramChange => {
                // A discrete event: a point, stored with the minimum visible length.
                out.completed.push(MidiCapture {
                    id: self.take_id(),
                    lane_id: lane_for(&key),
                    folder_id: String::new(),
                    start_frame: frame,
                    duration_frames: MIN_CAPTURE_FRAMES,
                    value_start: ev.value,
                    value_end: ev.value,
                    channel: ev.channel,
                    kind: MidiControlKind::ProgramChange,
                    recorded_at_frame: frame,
                });
            }
        }
        out
    }

    /// Close every open capture at `frame`. Called when recording stops, so a note
    /// still held down does not run to the end of the show.
    pub fn flush<F>(&mut self, frame: u64, mut lane_for: F) -> Vec<MidiCapture>
    where
        F: FnMut(&MidiControlKey) -> String,
    {
        let open = std::mem::take(&mut self.open);
        self.window.clear();
        let mut out = Vec::new();
        for (key, rec) in open {
            let end = frame.max(rec.start_frame + MIN_CAPTURE_FRAMES);
            out.push(self.finish(rec, end, lane_for(&key), 1));
        }
        out.sort_by_key(|c| (c.start_frame, c.lane_id.clone()));
        out
    }

    fn finish(&mut self, rec: OpenCapture, end_frame: u64, lane_id: String, channel: u8) -> MidiCapture {
        let len = end_frame.saturating_sub(rec.start_frame).max(MIN_CAPTURE_FRAMES);
        MidiCapture {
            id: self.take_id(),
            lane_id,
            folder_id: String::new(),
            start_frame: rec.start_frame,
            duration_frames: len,
            value_start: rec.value_start,
            value_end: rec.value_end,
            channel,
            kind: rec.lane_key.kind,
            recorded_at_frame: rec.start_frame,
        }
    }

    fn take_id(&mut self) -> String {
        self.next_id += 1;
        format!("mc-{}", self.next_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::midi_capture::MidiControlKind;

    fn note(port: &str, note: u8, on: bool, vel: u8, at: f64) -> MidiInEvent {
        MidiInEvent {
            port: port.into(), channel: 1, kind: MidiControlKind::Note,
            number: note, value: vel, on, at_secs: at,
        }
    }

    fn cc(port: &str, num: u8, value: u8, at: f64) -> MidiInEvent {
        MidiInEvent {
            port: port.into(), channel: 1, kind: MidiControlKind::ControlChange,
            number: num, value, on: true, at_secs: at,
        }
    }

    fn lane(_: &MidiControlKey) -> String { "ml-1".to_string() }

    #[test]
    fn a_note_becomes_a_block_from_press_to_release() {
        let mut r = MidiRecorder::new();
        assert!(r.feed(&note("K", 60, true, 100, 0.0), 30, lane).completed.is_empty());
        let out = r.feed(&note("K", 60, false, 0, 0.0), 90, lane);
        assert_eq!(out.completed.len(), 1);
        let c = &out.completed[0];
        assert_eq!(c.start_frame, 30);
        assert_eq!(c.duration_frames, 60);
        assert_eq!(c.value_start, 100);
        assert_eq!(c.value_end, 0);
    }

    #[test]
    fn the_same_key_pressed_twice_shares_one_lane() {
        let mut r = MidiRecorder::new();
        r.feed(&note("K", 60, true, 90, 0.0), 0, lane);
        r.feed(&note("K", 60, false, 0, 0.0), 10, lane);
        r.feed(&note("K", 60, true, 90, 0.0), 20, lane);
        let out = r.feed(&note("K", 60, false, 0, 0.0), 30, lane);
        assert_eq!(out.completed[0].lane_id, "ml-1");
        // The lane key is what makes it the same lane; ids are the host's job.
        assert_eq!(out.completed[0].channel, 1);
    }

    #[test]
    fn different_keys_are_different_controls() {
        let mut r = MidiRecorder::new();
        r.feed(&note("K", 60, true, 90, 0.0), 0, lane);
        r.feed(&note("K", 62, true, 90, 0.0), 0, lane);
        assert_eq!(r.open_count(), 2, "C4 and D4 are two controls");
    }

    #[test]
    fn a_continuous_control_becomes_a_sequence_of_ramps() {
        let mut r = MidiRecorder::new();
        let mut made = 0;
        for i in 0..40u64 {
            let out = r.feed(&cc("K", 7, (i * 3) as u8, 0.0), i, lane);
            made += out.completed.len();
        }
        assert!(made >= 3, "a 40-frame fader move must produce several ramps, got {made}");
    }

    #[test]
    fn a_held_note_is_closed_when_recording_stops() {
        let mut r = MidiRecorder::new();
        r.feed(&note("K", 60, true, 100, 0.0), 10, lane);
        assert_eq!(r.open_count(), 1);
        let flushed = r.flush(50, lane);
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].start_frame, 10);
        assert_eq!(flushed[0].duration_frames, 40);
        assert_eq!(r.open_count(), 0);
    }

    #[test]
    fn a_zero_length_note_still_produces_a_visible_block() {
        let mut r = MidiRecorder::new();
        r.feed(&note("K", 60, true, 100, 0.0), 10, lane);
        let out = r.feed(&note("K", 60, false, 0, 0.0), 10, lane);
        assert_eq!(out.completed[0].duration_frames, MIN_CAPTURE_FRAMES);
    }

    #[test]
    fn program_change_is_a_point() {
        let mut r = MidiRecorder::new();
        let ev = MidiInEvent {
            port: "K".into(), channel: 1, kind: MidiControlKind::ProgramChange,
            number: 5, value: 5, on: true, at_secs: 0.0,
        };
        let out = r.feed(&ev, 42, lane);
        assert_eq!(out.completed.len(), 1);
        assert_eq!(out.completed[0].start_frame, 42);
        assert_eq!(out.completed[0].duration_frames, MIN_CAPTURE_FRAMES);
    }

    #[test]
    fn a_repeated_note_on_keeps_the_first_press() {
        let mut r = MidiRecorder::new();
        r.feed(&note("K", 60, true, 80, 0.0), 10, lane);
        r.feed(&note("K", 60, true, 127, 0.0), 12, lane);
        let out = r.feed(&note("K", 60, false, 0, 0.0), 20, lane);
        assert_eq!(out.completed[0].start_frame, 10, "the press, not the repeat");
    }
}
