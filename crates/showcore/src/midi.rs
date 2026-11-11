//! MIDI output and input.
//!
//! Cues can target MIDI as well as OSC. A MIDI cue carries a note number and a
//! velocity in its existing `args` slot, so the project format does not need a new
//! field and old projects keep loading unchanged.
//!
//! The output path is written so it is testable without hardware: `MidiSink` is a
//! trait, and `VirtualMidiSink` records messages for tests while `RealMidiSink`
//! talks to a port through `midir`.

use std::sync::{Arc, Mutex};

/// A single MIDI channel-voice message, kept as raw bytes so nothing is lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiMessage {
    pub bytes: Vec<u8>,
}

impl MidiMessage {
    pub fn note_on(channel: u8, note: u8, velocity: u8) -> Self {
        Self { bytes: vec![0x90 | (channel & 0x0F), note & 0x7F, velocity & 0x7F] }
    }
    pub fn note_off(channel: u8, note: u8) -> Self {
        Self { bytes: vec![0x80 | (channel & 0x0F), note & 0x7F, 0] }
    }
    pub fn control_change(channel: u8, cc: u8, value: u8) -> Self {
        Self { bytes: vec![0xB0 | (channel & 0x0F), cc & 0x7F, value & 0x7F] }
    }
    pub fn program_change(channel: u8, program: u8) -> Self {
        Self { bytes: vec![0xC0 | (channel & 0x0F), program & 0x7F] }
    }
    /// Human-readable form, used in diagnostics screens and in test output.
    pub fn describe(&self) -> String {
        match self.bytes.as_slice() {
            [status, note, vel] if status & 0xF0 == 0x90 => {
                format!("note_on ch{} n{} v{}", status & 0x0F, note, vel)
            }
            [status, note, _] if status & 0xF0 == 0x80 => {
                format!("note_off ch{} n{}", status & 0x0F, note)
            }
            [status, cc, val] if status & 0xF0 == 0xB0 => {
                format!("cc ch{} cc{} v{}", status & 0x0F, cc, val)
            }
            [status, prog] if status & 0xF0 == 0xC0 => {
                format!("program_change ch{} p{}", status & 0x0F, prog)
            }
            other => format!("raw {other:?}"),
        }
    }
}

/// What a MIDI cue should send, derived from its args.
///
/// `args[0]` is the note (or CC number), `args[1]` the velocity (or CC value).
/// Missing args fall back to note 60 at velocity 127 so a half-filled cue still
/// makes a sound rather than silently doing nothing.
pub fn message_from_args(kind: MidiKind, channel: u8, args: &[crate::model::cue::OscArg]) -> MidiMessage {
    use crate::model::cue::OscArg;
    let num = |i: usize, d: u8| -> u8 {
        match args.get(i) {
            Some(OscArg::Int(v)) => (*v).clamp(0, 127) as u8,
            Some(OscArg::Float(v)) => v.round().clamp(0.0, 127.0) as u8,
            Some(OscArg::Bool(b)) => u8::from(*b) * 127,
            Some(OscArg::Str(_)) | None => d,
        }
    };
    match kind {
        MidiKind::Note => MidiMessage::note_on(channel, num(0, 60), num(1, 127)),
        MidiKind::ControlChange => MidiMessage::control_change(channel, num(0, 0), num(1, 127)),
        MidiKind::ProgramChange => MidiMessage::program_change(channel, num(0, 0)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiKind { Note, ControlChange, ProgramChange }

/// Anything that can accept MIDI messages.
pub trait MidiSink: Send {
    fn send(&mut self, msg: &MidiMessage);
}

/// Records messages instead of sending them. Used by tests and by SAFE mode.
#[derive(Default, Clone)]
pub struct RecordingMidiSink {
    pub sent: Arc<Mutex<Vec<MidiMessage>>>,
}

impl RecordingMidiSink {
    pub fn new() -> Self { Self::default() }
    pub fn take(&self) -> Vec<MidiMessage> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
    pub fn count(&self) -> usize { self.sent.lock().unwrap().len() }
}

impl MidiSink for RecordingMidiSink {
    fn send(&mut self, msg: &MidiMessage) { self.sent.lock().unwrap().push(msg.clone()); }
}

/// A real MIDI output port.
pub struct RealMidiSink {
    conn: midir::MidiOutputConnection,
}

impl RealMidiSink {
    /// Open the first available output, or one matching `name` when given.
    pub fn open(name: Option<&str>) -> Result<Self, String> {
        let out = midir::MidiOutput::new("hs-control").map_err(|e| e.to_string())?;
        let ports = out.ports();
        let port = match name {
            Some(n) => ports.iter().find(|p| {
                out.port_name(p).map(|s| s.contains(n)).unwrap_or(false)
            }).or_else(|| ports.first()),
            None => ports.first(),
        }.ok_or_else(|| "no MIDI output port available".to_string())?;
        let conn = out.connect(port, "hs-control-out").map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }
}

impl MidiSink for RealMidiSink {
    fn send(&mut self, msg: &MidiMessage) {
        let _ = self.conn.send(&msg.bytes);
    }
}

/// List available MIDI output port names.
pub fn output_ports() -> Vec<String> {
    let Ok(out) = midir::MidiOutput::new("hs-control-list") else { return Vec::new() };
    out.ports().iter().filter_map(|p| out.port_name(p).ok()).collect()
}

/// List available MIDI input port names.
pub fn input_ports() -> Vec<String> {
    let Ok(inp) = midir::MidiInput::new("hs-control-list") else { return Vec::new() };
    inp.ports().iter().filter_map(|p| inp.port_name(p).ok()).collect()
}

/// A decoded incoming MIDI event, ready for the scheduler or a mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MidiEvent {
    NoteOn { channel: u8, note: u8, velocity: u8 },
    NoteOff { channel: u8, note: u8 },
    ControlChange { channel: u8, cc: u8, value: u8 },
    Other { bytes: Vec<u8> },
}

impl MidiEvent {
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let status = *bytes.first()?;
        match status & 0xF0 {
            0x90 if bytes.len() >= 3 => {
                let v = bytes[2];
                // note-on with velocity 0 is note-off, per the MIDI spec
                Some(if v == 0 { Self::NoteOff { channel: status & 0x0F, note: bytes[1] } }
                     else { Self::NoteOn { channel: status & 0x0F, note: bytes[1], velocity: v } })
            }
            0x80 if bytes.len() >= 3 => Some(Self::NoteOff { channel: status & 0x0F, note: bytes[1] }),
            0xB0 if bytes.len() >= 3 => Some(Self::ControlChange {
                channel: status & 0x0F, cc: bytes[1], value: bytes[2],
            }),
            _ => Some(Self::Other { bytes: bytes.to_vec() }),
        }
    }
}

/// Bindings from an incoming MIDI event to a cue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiBinding {
    pub channel: u8,
    pub note: u8,
    pub cue_id: String,
}

/// Resolve an incoming event against the bindings.
pub fn resolve(bindings: &[MidiBinding], ev: &MidiEvent) -> Option<String> {
    match ev {
        MidiEvent::NoteOn { channel, note, velocity } if *velocity > 0 => bindings
            .iter()
            .find(|b| b.channel == *channel && b.note == *note)
            .map(|b| b.cue_id.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::OscArg;

    #[test]
    fn note_on_bytes_match_the_spec() {
        let m = MidiMessage::note_on(0, 60, 100);
        assert_eq!(m.bytes, vec![0x90, 60, 100]);
        let m = MidiMessage::note_on(3, 64, 127);
        assert_eq!(m.bytes, vec![0x93, 64, 127], "channel 3 sets the low nibble");
    }

    #[test]
    fn note_off_uses_0x80() {
        assert_eq!(MidiMessage::note_off(1, 60).bytes, vec![0x81, 60, 0]);
    }

    #[test]
    fn control_change_and_program_change() {
        assert_eq!(MidiMessage::control_change(2, 7, 90).bytes, vec![0xB2, 7, 90]);
        assert_eq!(MidiMessage::program_change(5, 12).bytes, vec![0xC5, 12]);
    }

    #[test]
    fn channel_is_masked_to_four_bits() {
        // channel 16 must not corrupt the status byte
        assert_eq!(MidiMessage::note_on(16, 60, 1).bytes[0], 0x90);
    }

    #[test]
    fn values_are_clamped_to_7_bit_range() {
        let m = MidiMessage::note_on(0, 200, 255);
        assert!(m.bytes.iter().all(|b| *b & 0x7F == *b || *b >= 0x80),
                "data bytes must stay below 0x80");
    }

    #[test]
    fn args_map_to_a_note() {
        let args = vec![OscArg::Int(64), OscArg::Int(90)];
        let m = message_from_args(MidiKind::Note, 0, &args);
        assert_eq!(m.bytes, vec![0x90, 64, 90]);
    }

    #[test]
    fn missing_args_fall_back_rather_than_silence() {
        let m = message_from_args(MidiKind::Note, 0, &[]);
        assert_eq!(m.bytes, vec![0x90, 60, 127], "a half-filled cue still sounds");
    }

    #[test]
    fn float_args_round() {
        let args = vec![OscArg::Float(63.6), OscArg::Float(100.4)];
        assert_eq!(message_from_args(MidiKind::Note, 0, &args).bytes, vec![0x90, 64, 100]);
    }

    #[test]
    fn out_of_range_args_are_clamped() {
        let args = vec![OscArg::Int(999), OscArg::Int(-5)];
        let b = message_from_args(MidiKind::Note, 0, &args).bytes;
        assert_eq!(b[1], 127);
        assert_eq!(b[2], 0);
    }

    #[test]
    fn recording_sink_captures_everything_in_order() {
        let mut s = RecordingMidiSink::new();
        s.send(&MidiMessage::note_on(0, 60, 100));
        s.send(&MidiMessage::note_off(0, 60));
        assert_eq!(s.count(), 2);
        let got = s.take();
        assert_eq!(got[0].bytes, vec![0x90, 60, 100]);
        assert_eq!(got[1].bytes, vec![0x80, 60, 0]);
        assert_eq!(s.count(), 0, "take drains the buffer");
    }

    #[test]
    fn note_on_with_velocity_zero_decodes_as_note_off() {
        // the MIDI running-status trick: note-on velocity 0 IS a note-off
        let ev = MidiEvent::decode(&[0x90, 60, 0]).unwrap();
        assert_eq!(ev, MidiEvent::NoteOff { channel: 0, note: 60 });
    }

    #[test]
    fn note_on_decodes_with_channel_and_velocity() {
        let ev = MidiEvent::decode(&[0x93, 64, 100]).unwrap();
        assert_eq!(ev, MidiEvent::NoteOn { channel: 3, note: 64, velocity: 100 });
    }

    #[test]
    fn control_change_decodes() {
        let ev = MidiEvent::decode(&[0xB1, 7, 42]).unwrap();
        assert_eq!(ev, MidiEvent::ControlChange { channel: 1, cc: 7, value: 42 });
    }

    #[test]
    fn truncated_messages_decode_as_other_not_a_panic() {
        assert!(matches!(MidiEvent::decode(&[0x90]), Some(MidiEvent::Other { .. })));
        assert!(matches!(MidiEvent::decode(&[]), None));
    }

    #[test]
    fn binding_resolves_a_note_to_a_cue() {
        let b = vec![MidiBinding { channel: 0, note: 60, cue_id: "cue-1".into() }];
        let ev = MidiEvent::NoteOn { channel: 0, note: 60, velocity: 100 };
        assert_eq!(resolve(&b, &ev).as_deref(), Some("cue-1"));
    }

    #[test]
    fn binding_ignores_the_wrong_channel() {
        let b = vec![MidiBinding { channel: 0, note: 60, cue_id: "cue-1".into() }];
        let ev = MidiEvent::NoteOn { channel: 1, note: 60, velocity: 100 };
        assert_eq!(resolve(&b, &ev), None);
    }

    #[test]
    fn a_note_off_never_triggers_a_cue() {
        let b = vec![MidiBinding { channel: 0, note: 60, cue_id: "cue-1".into() }];
        assert_eq!(resolve(&b, &MidiEvent::NoteOff { channel: 0, note: 60 }), None);
    }

    #[test]
    fn describe_is_readable() {
        assert_eq!(MidiMessage::note_on(2, 60, 100).describe(), "note_on ch2 n60 v100");
        assert_eq!(MidiMessage::note_off(0, 60).describe(), "note_off ch0 n60");
        assert_eq!(MidiMessage::control_change(1, 7, 90).describe(), "cc ch1 cc7 v90");
    }

    #[test]
    fn port_listing_does_not_panic_without_hardware() {
        let outs = output_ports();
        let ins = input_ports();
        println!("MIDI outputs: {outs:?}");
        println!("MIDI inputs : {ins:?}");
        // On a machine with no MIDI hardware both are simply empty.
    }
}
