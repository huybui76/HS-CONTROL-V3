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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MidiConfig {
    /// Armed port names. Empty means nothing is captured, which is the safe
    /// default: opening a show must not start listening to a keyboard.
    #[serde(default)]
    pub ports: Vec<String>,
    /// How long a learn window stays open after a press, in milliseconds.
    ///
    /// Short on purpose: a long window lets the next key's OSC bind itself to the
    /// key that was just learned. 200 ms is comfortably longer than one round trip
    /// to Resolume and far shorter than two notes in succession.
    #[serde(default = "default_learn_window_ms")]
    pub learn_window_ms: u64,
    /// How much earlier than the note-on an OSC echo may have been received.
    ///
    /// The two streams are independent: a `connect` can be read a few milliseconds
    /// before the MIDI press that caused it. Measured skew is ~20 ms, so 30 ms
    /// leaves room without admitting the previous press's echo.
    #[serde(default = "default_bind_pre_roll_ms")]
    pub bind_pre_roll_ms: u64,
    /// How far back before the press a clip state still counts as "before".
    #[serde(default = "default_state_lookback_ms")]
    pub state_lookback_ms: u64,
    /// How long after the release a clip may still report that it stopped.
    #[serde(default = "default_post_release_window_ms")]
    pub post_release_window_ms: u64,
    /// Slack around the release instant when reading states.
    #[serde(default = "default_release_grace_ms")]
    pub release_grace_ms: u64,
    /// Distance from the end of the clip inside which a release is ambiguous:
    /// the clip could have ended on its own rather than because the key came up.
    #[serde(default = "default_end_of_clip_margin_ms")]
    pub end_of_clip_margin_ms: u64,
    /// Entries kept in the clip-state history.
    #[serde(default = "default_state_ring_capacity")]
    pub state_ring_capacity: u64,
    /// How long a clip state stays useful, in seconds.
    #[serde(default = "default_state_max_age_secs")]
    pub state_max_age_secs: f64,
    /// Identical classifications needed before a cue's mode is changed.
    #[serde(default = "default_consistent_observations")]
    pub consistent_observations: u32,
}

fn default_learn_window_ms() -> u64 { 200 }
fn default_bind_pre_roll_ms() -> u64 { 30 }
fn default_state_lookback_ms() -> u64 { 100 }
fn default_post_release_window_ms() -> u64 { 300 }
fn default_release_grace_ms() -> u64 { 30 }
fn default_end_of_clip_margin_ms() -> u64 { 300 }
fn default_state_ring_capacity() -> u64 { 2000 }
fn default_state_max_age_secs() -> f64 { 30.0 }
fn default_consistent_observations() -> u32 { 2 }

/// Written out rather than derived: `#[serde(default)]` only applies while
/// *deserialising*, so a derived `Default` would hand a fresh project zeroes and
/// every window would be zero milliseconds wide.
impl Default for MidiConfig {
    fn default() -> Self {
        MidiConfig {
            ports: Vec::new(),
            learn_window_ms: default_learn_window_ms(),
            bind_pre_roll_ms: default_bind_pre_roll_ms(),
            state_lookback_ms: default_state_lookback_ms(),
            post_release_window_ms: default_post_release_window_ms(),
            release_grace_ms: default_release_grace_ms(),
            end_of_clip_margin_ms: default_end_of_clip_margin_ms(),
            state_ring_capacity: default_state_ring_capacity(),
            state_max_age_secs: default_state_max_age_secs(),
            consistent_observations: default_consistent_observations(),
        }
    }
}

impl MidiConfig {
    /// The thresholds as one value, for the pure showcore functions.
    pub fn settings(&self) -> MidiRecSettings {
        MidiRecSettings {
            bind_window_ms: self.learn_window_ms,
            bind_pre_roll_ms: self.bind_pre_roll_ms,
            state_lookback_ms: self.state_lookback_ms,
            post_release_window_ms: self.post_release_window_ms,
            release_grace_ms: self.release_grace_ms,
            end_of_clip_margin_ms: self.end_of_clip_margin_ms,
            state_ring_capacity: self.state_ring_capacity,
            state_max_age_secs: self.state_max_age_secs,
            consistent_observations: self.consistent_observations,
        }
    }

    /// Accept thresholds from the UI without letting them reach values that make
    /// the classifier meaningless (a zero window classifies nothing).
    pub fn clamp(&mut self) {
        self.learn_window_ms = self.learn_window_ms.clamp(80, 600);
        self.bind_pre_roll_ms = self.bind_pre_roll_ms.clamp(0, 200);
        self.state_lookback_ms = self.state_lookback_ms.clamp(0, 1000);
        self.post_release_window_ms = self.post_release_window_ms.clamp(50, 2000);
        self.release_grace_ms = self.release_grace_ms.clamp(0, 200);
        self.end_of_clip_margin_ms = self.end_of_clip_margin_ms.clamp(0, 5000);
        self.state_ring_capacity = self.state_ring_capacity.clamp(64, 100_000);
        self.state_max_age_secs = self.state_max_age_secs.clamp(2.0, 300.0);
        self.consistent_observations = self.consistent_observations.clamp(1, 50);
    }
}

/// The thresholds the learn and classification functions take, in milliseconds.
///
/// A plain copied value rather than a borrow of the project: the pure functions in
/// `learn` and `midi_record` must not reach into the document, and a copy means a
/// settings change mid-press cannot alter a decision already in flight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MidiRecSettings {
    pub bind_window_ms: u64,
    pub bind_pre_roll_ms: u64,
    pub state_lookback_ms: u64,
    pub post_release_window_ms: u64,
    pub release_grace_ms: u64,
    pub end_of_clip_margin_ms: u64,
    pub state_ring_capacity: u64,
    pub state_max_age_secs: f64,
    pub consistent_observations: u32,
}

impl Default for MidiRecSettings {
    fn default() -> Self { MidiConfig::default().settings() }
}

impl MidiRecSettings {
    pub fn bind_window_secs(&self) -> f64 { self.bind_window_ms as f64 / 1000.0 }
    pub fn bind_pre_roll_secs(&self) -> f64 { self.bind_pre_roll_ms as f64 / 1000.0 }
    pub fn state_lookback_secs(&self) -> f64 { self.state_lookback_ms as f64 / 1000.0 }
    pub fn post_release_window_secs(&self) -> f64 { self.post_release_window_ms as f64 / 1000.0 }
    pub fn release_grace_secs(&self) -> f64 { self.release_grace_ms as f64 / 1000.0 }
    pub fn end_of_clip_margin_secs(&self) -> f64 { self.end_of_clip_margin_ms as f64 / 1000.0 }
}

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
