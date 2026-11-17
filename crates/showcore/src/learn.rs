//! Learning a control's OSC address from Resolume.
//!
//! A MIDI key does not carry its OSC address; the operator teaches it by pressing
//! the key and then the clip. This module is that state machine and nothing else:
//! it decides *which* inbound message belongs to the armed cue, and the host writes
//! the result into the document.
//!
//! Two rules earn their complexity:
//!
//!   * **a short window.** 200 ms is longer than one round trip to Resolume and far
//!     shorter than two notes played in succession, so the next key cannot inherit
//!     this key's address. It is configurable, and it closes immediately on an event
//!     from any other control.
//!   * **a narrow discriminator.** Only `/composition/…/connect` with an `int 1`
//!     (or `float 1.0` — Resolume sends either depending on its output setting) can
//!     bind a key, and only a float close to the captured value can bind a fader.
//!     Position or opacity feedback from another layer is logged and ignored.

use crate::model::cue::OscArg;
use crate::model::midi_capture::{MidiControlKey, MidiControlKind};
use crate::osc_in::{OscArgValue, OscEvent};

/// What kind of control is being learned, which decides what may bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LearnKind {
    /// A key: expects a momentary `connect`.
    Note,
    /// A fader: expects a float near the captured value.
    Cc,
    /// "Bấm = bản OSC": accept the next `connect` without a MIDI press.
    OscOnly,
}

/// One thing that can arrive at the learn state machine.
pub enum LearnInput<'a> {
    Midi { note_on: bool, kind: MidiControlKind, key: &'a MidiControlKey, value: u8, frame: u64 },
    Osc { event: &'a OscEvent, frame: u64 },
}

/// What the machine decided.
#[derive(Debug, Clone, PartialEq)]
pub enum LearnResult {
    /// Nothing happened (or the window closed).
    Idle,
    /// Bind this address (and these args) to the armed cue.
    Bound { cue_id: String, address: String, args: Vec<OscArg> },
    /// The address answered `connect 0` while held: the control is momentary, so
    /// the cue should suggest Piano.
    PianoHint { cue_id: String },
}

/// One armed cue and its window.
#[derive(Debug, Clone)]
struct Armed {
    cue_id: String,
    kind: LearnKind,
    key: Option<MidiControlKey>,
    /// Value captured from the MIDI press, for a fader's float match.
    captured: Option<u8>,
    /// Frame the window opened. `None` until the MIDI press arrives, which is what
    /// makes "arm now, press later" work for `OscOnly`.
    opened: Option<u64>,
}

/// Last bound address, watched for a `connect 0` that proves Piano.
#[derive(Debug, Clone)]
struct PianoWatch {
    cue_id: String,
    address: String,
    until: u64,
}

/// The learn state machine. One arm at a time, by design.
#[derive(Debug)]
pub struct OscLearn {
    rate: u32,
    window_frames: u64,
    armed: Option<Armed>,
    watch: Option<PianoWatch>,
}

impl OscLearn {
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(1);
        OscLearn {
            rate,
            window_frames: frames_for_ms(200, rate),
            armed: None,
            watch: None,
        }
    }

    /// Change the window. An open window is left alone; the next press uses the
    /// new value, so a settings change never re-times a message already in flight.
    pub fn set_window_ms(&mut self, ms: u64) {
        self.window_frames = frames_for_ms(ms.clamp(80, 600), self.rate);
    }

    pub fn window_frames(&self) -> u64 { self.window_frames }

    pub fn arm(&mut self, cue_id: &str, key: Option<MidiControlKey>, kind: LearnKind) {
        self.armed = Some(Armed {
            cue_id: cue_id.to_string(),
            kind,
            key,
            captured: None,
            opened: None,
        });
        self.watch = None;
    }

    pub fn disarm(&mut self) { self.armed = None; self.watch = None; }

    pub fn armed_cue(&self) -> Option<&str> {
        self.armed.as_ref().map(|a| a.cue_id.as_str())
    }

    /// Feed one input. Returns what the host should do, if anything.
    pub fn feed(&mut self, input: LearnInput<'_>) -> LearnResult {
        match input {
            LearnInput::Midi { note_on: _, kind, key, value, frame } => {
                let Some(armed) = self.armed.clone() else {
                    self.expire(frame);
                    return LearnResult::Idle;
                };
                // Any event from a control that is not the armed one closes the
                // window: this is the rule that stops the next key's address being
                // bound to the key that was just learned. A second event from the
                // armed control does not extend it either.
                match &armed.key {
                    Some(own) if own == key => {
                        if armed.opened.is_none() {
                            if let Some(a) = self.armed.as_mut() {
                                a.opened = Some(frame);
                                a.captured = Some(value);
                                a.kind = if matches!(kind, MidiControlKind::ControlChange | MidiControlKind::PitchBend) {
                                    LearnKind::Cc
                                } else {
                                    LearnKind::Note
                                };
                            }
                        } else if matches!(kind, MidiControlKind::ControlChange | MidiControlKind::PitchBend) {
                            // A fader is a *stream*: its own later values are the
                            // gesture being learned, not a rival control stealing
                            // the window. Refresh what the OSC reply must match
                            // (the hand keeps moving) and leave the window open.
                            if let Some(a) = self.armed.as_mut() {
                                a.captured = Some(value);
                            }
                        } else {
                            // A second press of a key means the operator moved on;
                            // the address that arrives now belongs to whatever they
                            // play next, so it must not bind this cue.
                            self.armed = None;
                        }
                    }
                    Some(_) => { self.armed = None; }
                    // `OscOnly` has no key: the first press or an address may bind.
                    None => {}
                }
                // Bound the elapsed time even when the event was the armed key's.
                self.expire(frame);
                LearnResult::Idle
            }
            LearnInput::Osc { event, frame } => {
                if self.expire(frame) { return LearnResult::Idle; }

                // A released "connect 1" on the address we just learned proves the
                // control is momentary. This outlives the learn window on purpose.
                if let Some(w) = self.watch.clone() {
                    if event.address.trim() == w.address && frame <= w.until {
                        if connect_value(event) == Some(0) {
                            self.watch = None;
                            return LearnResult::PianoHint { cue_id: w.cue_id };
                        }
                    }
                }

                let Some(armed) = self.armed.clone() else { return LearnResult::Idle };
                // "Bấm = bản OSC" has no MIDI press to open a window: the arm itself
                // is the window, so the click may come as late as the operator likes.
                let opened = match armed.opened {
                    Some(f) => f,
                    None if armed.kind == LearnKind::OscOnly => frame,
                    None => return LearnResult::Idle,
                };
                if frame > opened + self.window_frames { self.armed = None; return LearnResult::Idle; }

                match armed.kind {
                    LearnKind::Note | LearnKind::OscOnly => {
                        if connect_value(event) != Some(1) && connect_value(event) != Some(2) {
                            return LearnResult::Idle;
                        }
                        self.armed = None;
                        self.watch = Some(PianoWatch {
                            cue_id: armed.cue_id.clone(),
                            address: event.address.clone(),
                            // Five seconds: a release can come far later than the
                            // learn window, and it is the only proof of Piano.
                            until: frame + 5 * self.rate as u64,
                        });
                        LearnResult::Bound {
                            cue_id: armed.cue_id,
                            address: event.address.clone(),
                            args: vec![OscArg::Int(1)],
                        }
                    }
                    LearnKind::Cc => {
                        let Some(captured) = armed.captured else { return LearnResult::Idle };
                        let want = captured as f32 / 127.0;
                        let Some(v) = first_float(event) else { return LearnResult::Idle };
                        if (v - want).abs() > 3.0 / 127.0 { return LearnResult::Idle; }
                        self.armed = None;
                        LearnResult::Bound {
                            cue_id: armed.cue_id,
                            address: event.address.clone(),
                            args: vec![OscArg::Float(v)],
                        }
                    }
                }
            }
        }
    }

    /// Close an expired window. Returns true when the window was open and has now
    /// closed, which lets a caller stop treating the cue as "learning".
    fn expire(&mut self, frame: u64) -> bool {
        let mut closed = false;
        if let Some(a) = &self.armed {
            if let Some(opened) = a.opened {
                if frame > opened + self.window_frames { closed = true; }
            }
        }
        if closed { self.armed = None; }
        if let Some(w) = &self.watch {
            if frame > w.until { self.watch = None; }
        }
        closed
    }

    /// Close an expired window.
    pub fn tick(&mut self, frame: u64) -> LearnResult {
        self.expire(frame);
        LearnResult::Idle
    }
}

/// The value of a `connect` message, when this event is one.
///
/// Both encodings count: Resolume sends an `int` on some outputs and a `float` on
/// others, and a float `1.0` means exactly what an int `1` means here.
fn connect_value(ev: &OscEvent) -> Option<i32> {
    let a = ev.address.trim();
    if !a.starts_with("/composition/") || !a.ends_with("/connect") { return None; }
    match ev.args.first()? {
        OscArgValue::Int(v) => Some(*v),
        OscArgValue::Float(v) if (*v - 1.0).abs() < 0.005 => Some(1),
        OscArgValue::Float(v) if v.abs() < 0.005 => Some(0),
        OscArgValue::Bool(true) => Some(1),
        OscArgValue::Bool(false) => Some(0),
        _ => None,
    }
}

/// The first float in a message, whatever precedes it.
fn first_float(ev: &OscEvent) -> Option<f32> {
    ev.args.iter().find_map(|a| match a {
        OscArgValue::Float(v) => Some(*v),
        _ => None,
    })
}

/// Milliseconds as frames, never zero: a zero-frame window could never bind.
pub fn frames_for_ms(ms: u64, rate: u32) -> u64 {
    ((ms as u64 * rate.max(1) as u64) / 1000).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> MidiControlKey { MidiControlKey::new("K", 1, MidiControlKind::Note, n) }

    fn osc(address: &str, arg: OscArgValue, at: f64) -> OscEvent {
        OscEvent { address: address.into(), args: vec![arg], at_secs: at, from: None }
    }

    #[test]
    fn a_bound_key_takes_the_connect_address_inside_the_window() {
        let mut l = OscLearn::new(30);
        l.arm("c1", Some(key(60)), LearnKind::Note);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
        let r = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 0.0), frame: 1,
        });
        match r {
            LearnResult::Bound { cue_id, address, .. } => {
                assert_eq!(cue_id, "c1");
                assert_eq!(address, "/composition/layers/1/clips/2/connect");
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn float_one_counts_as_a_connect() {
        let mut l = OscLearn::new(30);
        l.arm("c1", Some(key(60)), LearnKind::Note);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
        let r = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Float(1.0), 0.0), frame: 1,
        });
        assert!(matches!(r, LearnResult::Bound { .. }));
    }

    #[test]
    fn an_address_outside_the_window_is_ignored() {
        let mut l = OscLearn::new(30);
        l.arm("c1", Some(key(60)), LearnKind::Note);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
        // 200 ms at 30 fps = 6 frames
        let r = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 0.0), frame: 7,
        });
        assert!(matches!(r, LearnResult::Idle), "window closed at 6 frames, got {r:?}");
    }

    #[test]
    fn a_foreign_control_closes_the_window_and_never_binds() {
        let mut l = OscLearn::new(30);
        l.arm("c1", Some(key(60)), LearnKind::Note);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(62), value: 100, frame: 1 });
        let r = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/clips/3/connect", OscArgValue::Int(1), 0.0), frame: 2,
        });
        assert!(matches!(r, LearnResult::Idle), "the other key must not inherit this address");
        assert!(l.armed_cue().is_none());
    }

    #[test]
    fn a_cc_binds_only_a_float_close_to_the_captured_value() {
        let mut l = OscLearn::new(30);
        let cc = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 1);
        l.arm("c1", Some(cc.clone()), LearnKind::Cc);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::ControlChange, key: &cc, value: 64, frame: 0 });
        let far = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/video/opacity", OscArgValue::Float(0.9), 0.0), frame: 1,
        });
        assert!(matches!(far, LearnResult::Idle));
        let near = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/video/opacity", OscArgValue::Float(64.0 / 127.0), 0.0), frame: 2,
        });
        assert!(matches!(near, LearnResult::Bound { .. }));
    }

    #[test]
    fn a_connect_zero_after_the_bind_is_a_piano_hint() {
        let mut l = OscLearn::new(30);
        l.arm("c1", Some(key(60)), LearnKind::Note);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
        l.feed(LearnInput::Osc { event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 0.0), frame: 1 });
        let r = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(0), 0.0), frame: 40,
        });
        assert!(matches!(r, LearnResult::PianoHint { .. }));
    }

    #[test]
    fn the_window_is_two_hundred_milliseconds_by_default() {
        assert_eq!(OscLearn::new(30).window_frames(), 6);
        assert_eq!(OscLearn::new(25).window_frames(), 5);
        assert_eq!(frames_for_ms(0, 30), 1, "a zero-frame window would never bind");
    }

    #[test]
    fn an_osc_only_arm_binds_the_next_connect_without_a_midi_press() {
        let mut l = OscLearn::new(30);
        l.arm("c1", None, LearnKind::OscOnly);
        // "Bấm = bản OSC": the operator arms, then clicks the clip in Resolume.
        // There is no MIDI press to open a window, and the click can come long
        // after 200 ms, so the first qualifying address is the whole window.
        let r = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 0.0),
            frame: 300,
        });
        assert!(matches!(r, LearnResult::Bound { .. }), "got {r:?}");
        assert!(l.armed_cue().is_none(), "a bind always clears the arm");
    }

    #[test]
    fn a_fader_may_move_inside_its_own_window() {
        let mut l = OscLearn::new(30);
        let cc = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 1);
        l.arm("c1", Some(cc.clone()), LearnKind::Cc);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::ControlChange, key: &cc, value: 64, frame: 0 });
        // A real fader sends a stream, not one message. The same control's later
        // values are the gesture being learned, not a rival control stealing the
        // window, and the float match compares against the latest one.
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::ControlChange, key: &cc, value: 65, frame: 1 });
        let near = l.feed(LearnInput::Osc {
            event: &osc("/composition/layers/1/video/opacity", OscArgValue::Float(65.0 / 127.0), 0.0),
            frame: 2,
        });
        assert!(matches!(near, LearnResult::Bound { .. }), "got {near:?}");
    }
}
