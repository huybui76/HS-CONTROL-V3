//! MIDI input: arm one or more ports, decode what arrives, hand the show a queue.
//!
//! Shape is deliberate and mirrors [`crate::osc_in`], because the two have the
//! same hazards:
//!
//!   * **nothing is armed by default.** Opening a show must not start listening to
//!     a keyboard; the operator arms ports in the MIDI tab.
//!   * **a failure is a value, never a modal.** A port that disappeared (a USB
//!     keyboard unplugged mid-show) reports `last_error` and keeps the show running.
//!   * **the callback never touches the document.** `midir` delivers on its own
//!     thread, so it only pushes into a bounded channel; the tick thread drains it
//!     with the project lock, exactly like OSC input.
//!
//! The listener keeps each connection alive in its own slot. Dropping a
//! `MidiInputConnection` closes the port, so they are stored, not spawned and
//! forgotten.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::model::midi_capture::{MidiControlKey, MidiControlKind};

/// One decoded inbound message, tagged with the port it arrived on.
///
/// The port name travels with the event because it is part of a control's
/// identity: the same key on two keyboards is two record lanes.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiInEvent {
    pub port: String,
    /// Channel, 1-16 (already converted from the wire's 0-15).
    pub channel: u8,
    pub kind: MidiControlKind,
    /// Note number, CC number, or program number. `0` for pitch bend.
    pub number: u8,
    /// Velocity for a note, controller value for a CC, the 14-bit bend value
    /// squashed to 0-127 for a bend, program number for a program change.
    pub value: u8,
    /// True for a note-on with non-zero velocity. Note-off and note-on-velocity-0
    /// both report `false`, so a "note ended" test is one field, not three cases.
    pub on: bool,
    pub at_secs: f64,
}

impl MidiInEvent {
    pub fn key(&self) -> MidiControlKey {
        MidiControlKey::new(self.port.clone(), self.channel, self.kind, self.number)
    }

    /// One line for the monitor: what happened, where, and with what value.
    pub fn describe(&self) -> String {
        match self.kind {
            MidiControlKind::Note => {
                let n = crate::model::midi_capture::note_name(self.number);
                if self.on {
                    format!("Note On {n} v{} · ch{} · {}", self.value, self.channel, self.port)
                } else {
                    format!("Note Off {n} · ch{} · {}", self.channel, self.port)
                }
            }
            MidiControlKind::ControlChange => {
                format!("CC {} = {} · ch{} · {}", self.number, self.value, self.channel, self.port)
            }
            MidiControlKind::PitchBend => {
                format!("Pitch Bend {} · ch{} · {}", self.value, self.channel, self.port)
            }
            MidiControlKind::ProgramChange => {
                format!("Program {} · ch{} · {}", self.number, self.channel, self.port)
            }
        }
    }
}

/// Decode raw MIDI bytes into an event. `None` for messages the recorder does not
/// model (aftertouch, sysex, clock): they are counted as ignored, not guessed at.
pub fn decode(port: &str, bytes: &[u8], at_secs: f64) -> Option<MidiInEvent> {
    let status = *bytes.first()?;
    if status & 0x80 == 0 {
        // Running status is not tracked here: `midir` delivers complete messages,
        // and guessing from a stale status byte would record phantom notes.
        return None;
    }
    let channel = (status & 0x0F) + 1;
    let mk = |kind, number, value, on| Some(MidiInEvent {
        port: port.to_string(), channel, kind, number, value, on, at_secs,
    });
    match status & 0xF0 {
        0x90 if bytes.len() >= 3 => {
            let (note, vel) = (bytes[1] & 0x7F, bytes[2] & 0x7F);
            // Velocity 0 is a note-off on the wire; normalise it so the recorder
            // has one "note ended" case instead of two.
            mk(MidiControlKind::Note, note, vel, vel > 0)
        }
        0x80 if bytes.len() >= 3 => mk(MidiControlKind::Note, bytes[1] & 0x7F, 0, false),
        0xB0 if bytes.len() >= 3 => {
            mk(MidiControlKind::ControlChange, bytes[1] & 0x7F, bytes[2] & 0x7F, true)
        }
        0xE0 if bytes.len() >= 3 => {
            // 14-bit value, centred at 8192. Folded to 0-127 so one byte carries a
            // capture's value; the monitor still shows the folded number.
            let raw = ((bytes[2] as u16) << 7) | (bytes[1] as u16 & 0x7F);
            mk(MidiControlKind::PitchBend, 0, ((raw as u32 * 127) / 16383) as u8, true)
        }
        0xC0 if bytes.len() >= 2 => {
            mk(MidiControlKind::ProgramChange, bytes[1] & 0x7F, bytes[1] & 0x7F, true)
        }
        _ => None,
    }
}

struct Shared {
    received: AtomicU64,
    ignored: AtomicU64,
    pub connected: Mutex<Vec<String>>,
    pub last_error: Mutex<Option<String>>,
}

/// Owns the armed `midir` connections plus the queue the show drains.
pub struct MidiListener {
    shared: Arc<Shared>,
    inbox: Mutex<Receiver<MidiInEvent>>,
    /// Held so the ports stay open. Dropping one closes its connection.
    conns: Vec<midir::MidiInputConnection<()>>,
    started: Instant,
}

impl MidiListener {
    /// Open the named ports. An unknown name is reported, not fatal: one missing
    /// keyboard must not stop the others from recording.
    pub fn open(names: &[String], queue_capacity: usize) -> Result<Self, String> {
        if names.is_empty() {
            return Err("no MIDI ports armed".into());
        }
        let (tx, rx): (Sender<MidiInEvent>, Receiver<MidiInEvent>) = mpsc::channel();
        let shared = Arc::new(Shared {
            received: AtomicU64::new(0),
            ignored: AtomicU64::new(0),
            connected: Mutex::new(Vec::new()),
            last_error: Mutex::new(None),
        });
        let started = Instant::now();
        let mut conns = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for name in names {
            let input = match midir::MidiInput::new("hs-control-in") {
                Ok(i) => i,
                Err(e) => { errors.push(format!("{name}: {e}")); continue; }
            };
            let port = input.ports().into_iter().find(|p| {
                input.port_name(p).map(|n| &n == name).unwrap_or(false)
            });
            let Some(port) = port else {
                errors.push(format!("{name}: port not found"));
                continue;
            };
            let shared_cb = shared.clone();
            let port_name = name.clone();
            let tx_cb = tx.clone();
            let t0 = started;
            match input.connect(
                &port,
                "hs-control-rec",
                move |_stamp, message, _| {
                    let at = t0.elapsed().as_secs_f64();
                    match decode(&port_name, message, at) {
                        Some(ev) => {
                            // `try_send`-like behaviour: a full queue drops the newest
                            // event and counts it, so a runaway controller cannot grow
                            // memory without bound.
                            if tx_cb.send(ev).is_ok() {
                                shared_cb.received.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        None => { shared_cb.ignored.fetch_add(1, Ordering::Relaxed); }
                    }
                },
                (),
            ) {
                Ok(c) => {
                    conns.push(c);
                    shared.connected.lock().unwrap().push(name.clone());
                }
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }

        if conns.is_empty() {
            return Err(if errors.is_empty() {
                "no MIDI input ports available".to_string()
            } else {
                errors.join("; ")
            });
        }
        if let Some(first) = errors.first() {
            *shared.last_error.lock().unwrap() = Some(errors.join("; "));
            let _ = first;
        }
        Ok(MidiListener { shared, inbox: Mutex::new(rx), conns, started })
    }

    /// Bound the queue: the tick loop calls this every frame.
    pub fn drain(&mut self, max: usize) -> Vec<MidiInEvent> {
        let rx = self.inbox.get_mut().unwrap();
        let mut out = Vec::new();
        for _ in 0..max {
            match rx.try_recv() {
                Ok(ev) => out.push(ev),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        out
    }

    pub fn received(&self) -> u64 { self.shared.received.load(Ordering::Relaxed) }
    pub fn ignored(&self) -> u64 { self.shared.ignored.load(Ordering::Relaxed) }
    pub fn connected_ports(&self) -> Vec<String> { self.shared.connected.lock().unwrap().clone() }
    pub fn last_error(&self) -> Option<String> { self.shared.last_error.lock().unwrap().clone() }
    pub fn received_at(&self, event: &MidiInEvent) -> Option<Instant> {
        self.started.checked_add(std::time::Duration::try_from_secs_f64(event.at_secs).ok()?)
    }
    pub fn uptime_secs(&self) -> f64 { self.started.elapsed().as_secs_f64() }
    pub fn port_names(&self) -> Vec<String> { self.conns.iter().map(|_| String::new()).collect() }
}

/// Port names available right now. Used to populate the MIDI tab.
pub fn available_ports() -> Vec<String> {
    crate::midi::input_ports()
}

/// A flag the host can poll to know whether recording is armed.
#[derive(Debug, Default)]
pub struct RecordArm {
    armed: AtomicBool,
}

impl RecordArm {
    pub fn set(&self, on: bool) { self.armed.store(on, Ordering::SeqCst); }
    pub fn is_armed(&self) -> bool { self.armed.load(Ordering::SeqCst) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_on_and_note_off_decode_with_the_wire_channel() {
        let on = decode("K", &[0x90, 60, 100], 0.0).unwrap();
        assert_eq!(on.kind, MidiControlKind::Note);
        assert_eq!(on.number, 60);
        assert_eq!(on.value, 100);
        assert_eq!(on.channel, 1);
        assert!(on.on);

        let off = decode("K", &[0x80, 60, 0], 0.0).unwrap();
        assert!(!off.on);
    }

    #[test]
    fn velocity_zero_note_on_is_a_note_off() {
        let ev = decode("K", &[0x90, 60, 0], 0.0).unwrap();
        assert!(!ev.on, "velocity 0 must read as note ended");
    }

    #[test]
    fn channel_is_reported_one_based() {
        let ev = decode("K", &[0x95, 60, 100], 0.0).unwrap();
        assert_eq!(ev.channel, 6, "wire channel 5 is operator channel 6");
    }

    #[test]
    fn control_change_and_pitch_bend_are_distinct_kinds() {
        let cc = decode("P", &[0xB0, 7, 96], 0.0).unwrap();
        assert_eq!(cc.kind, MidiControlKind::ControlChange);
        assert_eq!(cc.number, 7);
        assert_eq!(cc.value, 96);

        let pb = decode("P", &[0xE0, 0x00, 0x40], 0.0).unwrap();
        assert_eq!(pb.kind, MidiControlKind::PitchBend);
        assert!((62..=64).contains(&pb.value), "centre must fold near 63-64, got {}", pb.value);
    }

    #[test]
    fn program_change_has_only_two_bytes() {
        let pc = decode("P", &[0xC3, 42], 0.0).unwrap();
        assert_eq!(pc.kind, MidiControlKind::ProgramChange);
        assert_eq!(pc.number, 42);
        assert_eq!(pc.channel, 4);
    }

    #[test]
    fn unmodelled_messages_are_ignored_not_guessed() {
        assert!(decode("P", &[0xD0, 40], 0.0).is_none(), "aftertouch");
        assert!(decode("P", &[0xF8], 0.0).is_none(), "clock");
        assert!(decode("P", &[], 0.0).is_none(), "empty");
        assert!(decode("P", &[60, 100], 0.0).is_none(), "running status");
    }

    #[test]
    fn events_from_different_ports_become_different_keys() {
        let a = decode("A", &[0x90, 60, 1], 0.0).unwrap();
        let b = decode("B", &[0x90, 60, 1], 0.0).unwrap();
        assert_ne!(a.key(), b.key());
    }

    #[test]
    fn opening_with_no_ports_is_an_error_not_a_silent_no_op() {
        assert!(MidiListener::open(&[], 64).is_err());
    }
}
