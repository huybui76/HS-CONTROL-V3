//! MIDI capture: what a record lane (R) draws.
//!
//! The operator's rule, stated as a model rather than as UI behaviour: **every
//! distinct control gets its own record lane**. One key, one fader, one knob, one
//! pitch-wheel — each becomes a lane, created the first time that control is seen.
//! Pressing the same key again appends to the same lane, because the lane is
//! identified by the control, not by the press.
//!
//! "Distinct" includes the *port*. C3 on one keyboard and C3 on another are two
//! controls, so they are two lanes: an operator recording two players needs to
//! see who played what.
//!
//! A captured control is not an audio clip and must not be confused with one:
//! `Clip` is audio-only, so captures live in their own table and the timeline
//! draws them from there.

use serde::{Deserialize, Serialize};

/// What kind of control produced a capture.
///
/// The kind is part of the lane's identity: CC 7 on channel 1 and note 7 on
/// channel 1 are different controls that happen to share a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiControlKind {
    /// A key: has a real start and end, so a capture is a block.
    Note,
    /// A continuous controller (fader, knob): a capture is a value over time.
    ControlChange,
    /// Pitch wheel. Always "centre" on the wire, so it gets its own kind rather
    /// than being folded into CC.
    PitchBend,
    /// Program change: a single discrete event.
    ProgramChange,
}

impl MidiControlKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MidiControlKind::Note => "note",
            MidiControlKind::ControlChange => "cc",
            MidiControlKind::PitchBend => "pitch_bend",
            MidiControlKind::ProgramChange => "program_change",
        }
    }
}

/// The identity of one physical control.
///
/// Two events with equal keys always belong to the same record lane. Including
/// `port` is what keeps two keyboards' middle C apart.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MidiControlKey {
    /// MIDI port the event arrived on, by name. A renamed port is a new lane,
    /// which is the honest outcome: we cannot prove it is the same keyboard.
    pub port: String,
    /// MIDI channel, 1-16. Stored 1-based because that is what an operator reads
    /// on a controller's display.
    pub channel: u8,
    pub kind: MidiControlKind,
    /// Note number, CC number, or program number. Unused for pitch bend.
    pub number: u8,
}

impl MidiControlKey {
    pub fn new(port: impl Into<String>, channel: u8, kind: MidiControlKind, number: u8) -> Self {
        MidiControlKey { port: port.into(), channel, kind, number }
    }

    /// The cue name a recorded control gets: `C4 (60) · ch1`.
    ///
    /// The label is what the operator reads on the timeline row and in the cue
    /// list, so it names the control in the same terms as the lane header, plus
    /// the channel — two channels of one keyboard are two cues.
    pub fn cue_name(&self) -> String {
        format!("MIDI {} ({}) · ch{}", self.short(), self.number, self.channel)
    }

    /// Human label for the lane header, e.g. `C3` or `CC7`.
    pub fn short(&self) -> String {
        match self.kind {
            MidiControlKind::Note => note_name(self.number),
            MidiControlKind::ControlChange => format!("CC{}", self.number),
            MidiControlKind::PitchBend => "PB".to_string(),
            MidiControlKind::ProgramChange => format!("PC{}", self.number),
        }
    }
}

/// Scientific pitch notation, the one every controller and DAW displays.
///
/// MIDI 60 is C4 (middle C). Written out rather than tabulated so an off-by-one
/// octave convention is visible in one line instead of hiding in a table.
pub fn note_name(note: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let octave = note as i32 / 12 - 1;
    format!("{}{}", NAMES[(note % 12) as usize], octave)
}

/// A record lane, bound to exactly one control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MidiLane {
    pub id: String,
    /// Song this lane belongs to. Lanes are per song, like every other lane.
    pub folder_id: String,
    /// The `r{N}` track this lane draws on. Stored rather than re-derived: the
    /// operator may delete or reorder lanes, and a capture must keep pointing at
    /// the row it was recorded on.
    #[serde(default)]
    pub track: String,
    pub key: MidiControlKey,
}

impl MidiLane {
    /// Header text: what the control is, then where it came from.
    pub fn label(&self) -> String {
        format!("{} · {}", self.key.short(), self.key.port)
    }
}

/// One recorded gesture on a MIDI lane.
///
/// A note is a block with both a start and an end; a fader move is a ramp sampled
/// over its duration; a program change is a point, stored with the minimum length
/// so it is still visible on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MidiCapture {
    pub id: String,
    pub lane_id: String,
    pub folder_id: String,
    pub start_frame: u64,
    pub duration_frames: u64,
    /// Value at the start and end. A note uses `127` then `0` (velocity on/off);
    /// a CC uses the two controller values, so a ramp survives a round-trip.
    pub value_start: u8,
    pub value_end: u8,
    /// Recorded channel, duplicated from the lane key so a capture is readable on
    /// its own (exports, tests, the monitor).
    pub channel: u8,
    pub kind: MidiControlKind,
    /// Frames since the show started when the capture arrived, for the monitor.
    #[serde(default)]
    pub recorded_at_frame: u64,
}

impl MidiCapture {
    pub fn end_frame(&self) -> u64 {
        self.start_frame.saturating_add(self.duration_frames)
    }
}

/// Which MIDI input ports the operator has armed, by port name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MidiConfig {
    /// Armed port names. Empty means nothing is captured, which is the safe
    /// default: opening a show must not start listening to a keyboard.
    #[serde(default)]
    pub ports: Vec<String>,
    /// How long a learn window stays open after a press, in milliseconds.
    ///
    /// Short on purpose: a long window lets the next key's OSC bind itself to the
    /// key that was just learned. 200 ms is comfortably longer than one round trip
    /// to Resolume and far shorter than two notes played in succession.
    #[serde(default = "default_learn_window_ms")]
    pub learn_window_ms: u64,
}

fn default_learn_window_ms() -> u64 { 200 }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_c_is_c4() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(0), "C-1");
        assert_eq!(note_name(127), "G9");
        assert_eq!(note_name(61), "C#4");
    }

    #[test]
    fn the_same_key_on_two_ports_is_two_controls() {
        let a = MidiControlKey::new("Launchkey", 1, MidiControlKind::Note, 60);
        let b = MidiControlKey::new("APC40", 1, MidiControlKind::Note, 60);
        assert_ne!(a, b, "port is part of the control's identity");
        assert_eq!(a.short(), b.short(), "but they read the same on their own");
    }

    #[test]
    fn a_note_and_a_cc_with_the_same_number_are_different_controls() {
        let n = MidiControlKey::new("P", 1, MidiControlKind::Note, 7);
        let c = MidiControlKey::new("P", 1, MidiControlKind::ControlChange, 7);
        assert_ne!(n, c);
        assert_eq!(n.short(), "G-1");
        assert_eq!(c.short(), "CC7");
    }

    #[test]
    fn the_same_key_on_two_channels_is_two_controls() {
        let a = MidiControlKey::new("P", 1, MidiControlKind::Note, 60);
        let b = MidiControlKey::new("P", 2, MidiControlKind::Note, 60);
        assert_ne!(a, b);
    }
}
