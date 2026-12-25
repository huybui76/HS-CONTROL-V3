//! Learning a control's OSC address from Resolume.
//!
//! A MIDI key does not carry its OSC address; the operator teaches it by pressing
//! the key and then the clip. This module decides *which* of the addresses that
//! arrive during that press belongs to the armed cue, and the host writes the
//! result into the document.
//!
//! Three rules earn their complexity:
//!
//!   * **a short window, closed at its end.** Resolume echoes a command within
//!     ~20 ms, but pressing one clip can make several addresses report at once:
//!     a column trigger and every layer under it. The window (default 200 ms) is
//!     therefore a *collection* window, and the choice is made when it closes —
//!     never on the first packet that arrives.
//!   * **state decides between candidates.** `/connected` is the authority on
//!     what each clip is doing (3 = playing). A candidate that reported 3 in the
//!     window is the clip that actually started; one that did not is a claim with
//!     no evidence behind it.
//!   * **refuse rather than guess.** If two clips can equally claim the press, the
//!     operator is told which count was seen and asked to press that clip alone.
//!     A wrong binding is worse than a missing one: it fires a clip the operator
//!     never chose, on stage, for the rest of the show.

use crate::clip_state::ClipStateTable;
use crate::model::cue::OscArg;
use crate::model::midi_capture::{MidiControlKey, MidiControlKind, MidiRecSettings};
use crate::osc_in::{OscArgValue, OscEvent};

/// What kind of control is being learned, which decides what may bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LearnKind {
    /// A key: collects `connect` candidates and picks one when the window closes.
    Note,
    /// A fader: expects a float near the captured value.
    Cc,
    /// "Bấm = bản OSC": accept the next `connect` without a MIDI press.
    OscOnly,
}

/// How much the address choice is backed by Resolume's own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindConfidence {
    /// Exactly one candidate reported `connected 3` inside the window.
    State,
    /// Exactly one candidate, but it never reported a state. Kept so the operator
    /// can see the difference; the cue records it.
    Low,
}

impl BindConfidence {
    pub fn as_str(&self) -> &'static str {
        match self {
            BindConfidence::State => "state",
            BindConfidence::Low => "low",
        }
    }
}

/// One thing that can arrive at the learn state machine.
pub enum LearnInput<'a> {
    Midi { note_on: bool, kind: MidiControlKind, key: &'a MidiControlKey, value: u8, at_secs: f64 },
    Osc { event: &'a OscEvent, at_secs: f64 },
}

/// What the machine decided.
#[derive(Debug, Clone, PartialEq)]
pub enum LearnResult {
    /// Nothing happened (or the window closed with nothing to bind).
    Idle,
    /// Bind this address (and these args) to the armed cue.
    Bound { cue_id: String, address: String, args: Vec<OscArg>, confidence: BindConfidence },
    /// Several clips could be the one the operator pressed. Nothing is bound.
    Ambiguous { cue_id: String, candidates: usize },
}

/// One armed cue and its window.
#[derive(Debug, Clone)]
struct Armed {
    cue_id: String,
    kind: LearnKind,
    key: Option<MidiControlKey>,
    /// Value captured from the MIDI press, for a fader's float match.
    captured: Option<u8>,
    /// Seconds the window opened. `None` until the MIDI press arrives, which is
    /// what makes "arm now, press later" work for `OscOnly`.
    opened: Option<f64>,
}

/// Addresses heard inside an open window, awaiting the decision at its end.
#[derive(Debug, Clone)]
struct Collecting {
    cue_id: String,
    opened: f64,
    deadline: f64,
    candidates: Vec<Candidate>,
}

#[derive(Debug, Clone)]
struct Candidate {
    address: String,
    args: Vec<OscArg>,
}

/// The learn state machine. One arm at a time, by design.
#[derive(Debug)]
pub struct OscLearn {
    settings: MidiRecSettings,
    armed: Option<Armed>,
    collecting: Option<Collecting>,
    /// Recent clip `connect 1` echoes, so one that arrived a few milliseconds
    /// before the MIDI press was read still counts. The two streams are
    /// independent and measured skew is ~20 ms.
    recent_echoes: Vec<(f64, Candidate)>,
}

impl OscLearn {
    pub fn new(settings: MidiRecSettings) -> Self {
        OscLearn {
            settings, armed: None, collecting: None, recent_echoes: Vec::new(),
        }
    }

    pub fn settings(&self) -> &MidiRecSettings { &self.settings }

    /// Window length in milliseconds, for the settings UI.
    pub fn window_ms(&self) -> u64 { self.settings.bind_window_ms }

    /// Change the bind window. An open window is left alone; the next press uses
    /// the new value, so a settings change never re-times a message in flight.
    pub fn set_window_ms(&mut self, ms: u64) {
        self.settings.bind_window_ms = ms.clamp(80, 600);
    }

    pub fn arm(&mut self, cue_id: &str, key: Option<MidiControlKey>, kind: LearnKind) {
        self.armed = Some(Armed {
            cue_id: cue_id.to_string(),
            kind,
            key,
            captured: None,
            opened: None,
        });
        self.collecting = None;
    }

    pub fn disarm(&mut self) { self.armed = None; self.collecting = None; }

    pub fn armed_cue(&self) -> Option<&str> {
        self.armed.as_ref().map(|a| a.cue_id.as_str())
    }

    /// Feed one input. Returns what the host should do, if anything.
    pub fn feed(&mut self, input: LearnInput<'_>, states: &ClipStateTable) -> LearnResult {
        match input {
            LearnInput::Midi { note_on, kind, key, value, at_secs } => {
                let Some(armed) = self.armed.clone() else { return LearnResult::Idle };
                // A release is not a new gesture. The operator presses a key and
                // lets go well inside the collection window — a 100 ms tap is
                // normal — so treating the note-off as "another control arrived"
                // disarmed the window before it could close, which is why a press
                // never learned anything.
                if !note_on { return LearnResult::Idle; }
                // Any *press* of a control that is not the armed one closes the
                // window: this is the rule that stops the next key's address being
                // bound to the key that was just learned. A second press of the
                // armed control does not extend it either.
                match &armed.key {
                    Some(own) if own == key => {
                        if armed.opened.is_none() {
                            let is_fader = matches!(
                                kind, MidiControlKind::ControlChange | MidiControlKind::PitchBend);
                            if let Some(a) = self.armed.as_mut() {
                                a.opened = Some(at_secs);
                                a.captured = Some(value);
                                a.kind = if is_fader { LearnKind::Cc } else { LearnKind::Note };
                            }
                            if !is_fader {
                                self.open_collection(at_secs);
                                self.seed_from_pre_roll(at_secs);
                            }
                        } else if matches!(
                            kind, MidiControlKind::ControlChange | MidiControlKind::PitchBend)
                        {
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
                            self.disarm();
                        }
                    }
                    Some(_) => { self.disarm(); }
                    // `OscOnly` has no key: the first press or an address may bind.
                    None => {}
                }
                LearnResult::Idle
            }
            LearnInput::Osc { event, at_secs } => {
                if let Some(value) = trigger_argument(event) {
                    if value == 1 {
                        self.remember_echo(at_secs, Candidate {
                            address: event.address.trim().to_string(),
                            args: vec![OscArg::Int(1)],
                        });
                    }
                }
                if let Some(armed) = self.armed.clone() {
                    match armed.kind {
                        LearnKind::Cc => {
                            return self.feed_fader(event, &armed);
                        }
                        LearnKind::Note | LearnKind::OscOnly => {
                            let Some(opened) = armed.opened else {
                                // "Bấm = bản OSC": the arm itself is the window, so
                                // the click may come as late as the operator likes.
                                if trigger_argument(event) != Some(1) { return LearnResult::Idle; }
                                self.open_collection(at_secs);
                                self.push_candidate(event);
                                return LearnResult::Idle;
                            };
                            // Allow a candidate that echoed a moment before the press
                            // was read: the two streams are independent, and measured
                            // skew is ~20 ms. An address long after the window is a
                            // different gesture.
                            let earliest = opened - self.settings.bind_pre_roll_secs();
                            let latest = opened + self.settings.bind_window_secs();
                            if at_secs < earliest || at_secs > latest { return LearnResult::Idle; }
                            if self.collecting.is_none() { self.open_collection(opened); }
                            self.push_candidate(event);
                            return LearnResult::Idle;
                        }
                    }
                }
                // No arm: the state table is built by the host, not here.
                let _ = states;
                LearnResult::Idle
            }
        }
    }

    /// Advance the clock. When a collection window has closed, decide — with the
    /// clip states as evidence — and clear the arm.
    pub fn tick(&mut self, at_secs: f64, states: &ClipStateTable) -> LearnResult {
        let Some(c) = self.collecting.clone() else { return LearnResult::Idle };
        if at_secs < c.deadline { return LearnResult::Idle; }
        self.collecting = None;
        self.armed = None;

        let decision = decide(&c, &self.settings, states);
        match decision {
            Decision::Bind { address, args, confidence } =>
                LearnResult::Bound { cue_id: c.cue_id, address, args, confidence },
            Decision::Ambiguous { count } =>
                LearnResult::Ambiguous { cue_id: c.cue_id, candidates: count },
            Decision::Nothing => LearnResult::Idle,
        }
    }

    /// Buffered echoes remember the last couple of seconds only: an address from
    /// a press the operator has already moved on from must not leak forward.
    fn remember_echo(&mut self, at_secs: f64, candidate: Candidate) {
        self.recent_echoes.push((at_secs, candidate));
        let cutoff = at_secs - 2.0;
        self.recent_echoes.retain(|(t, _)| *t >= cutoff);
        if self.recent_echoes.len() > 32 { self.recent_echoes.remove(0); }
    }

    /// Seed a just-opened window with echoes received inside the pre-roll.
    fn seed_from_pre_roll(&mut self, opened: f64) {
        let earliest = opened - self.settings.bind_pre_roll_secs();
        let seeds: Vec<(f64, Candidate)> = self.recent_echoes.iter()
            .filter(|(t, _)| *t >= earliest && *t <= opened)
            .cloned()
            .collect();
        for (_, cand) in seeds {
            if let Some(c) = self.collecting.as_mut() {
                if c.candidates.iter().any(|x| x.address == cand.address) { continue; }
                c.candidates.push(cand);
            }
        }
    }

    fn open_collection(&mut self, opened: f64) {
        let Some(armed) = self.armed.clone() else { return };
        self.collecting = Some(Collecting {
            cue_id: armed.cue_id,
            opened,
            deadline: opened + self.settings.bind_window_secs(),
            candidates: Vec::new(),
        });
    }

    fn push_candidate(&mut self, event: &OscEvent) {
        let Some(value) = trigger_argument(event) else { return };
        if value != 1 { return; }
        let address = event.address.trim().to_string();
        let Some(c) = self.collecting.as_mut() else { return };
        // One address, one candidate: a retrigger echoes the same `connect` twice.
        if c.candidates.iter().any(|x| x.address == address) { return; }
        c.candidates.push(Candidate { address, args: vec![OscArg::Int(1)] });
    }

    /// A fader binds immediately: its gesture is a continuous stream, not a set of
    /// rival addresses, so there is nothing to decide between.
    fn feed_fader(&mut self, event: &OscEvent, armed: &Armed) -> LearnResult {
        let Some(captured) = armed.captured else { return LearnResult::Idle };
        let want = captured as f32 / 127.0;
        let Some(v) = first_float(event) else { return LearnResult::Idle };
        if (v - want).abs() > 3.0 / 127.0 { return LearnResult::Idle; }
        self.disarm();
        LearnResult::Bound {
            cue_id: armed.cue_id.clone(),
            address: event.address.trim().to_string(),
            args: vec![OscArg::Float(v)],
            confidence: BindConfidence::Low,
        }
    }
}

/// What a closed collection window resolves to.
enum Decision {
    Bind { address: String, args: Vec<OscArg>, confidence: BindConfidence },
    Ambiguous { count: usize },
    Nothing,
}

fn decide(c: &Collecting, settings: &MidiRecSettings, states: &ClipStateTable) -> Decision {
    if c.candidates.is_empty() { return Decision::Nothing; }

    // The clip that actually started is the one that reported 3. A candidate that
    // stayed at 1 (or said nothing) only echoed the command.
    let from = c.opened - settings.state_lookback_secs();
    let to = c.deadline;
    let mut running: Vec<&Candidate> = Vec::new();
    for cand in &c.candidates {
        let base = cand.address.trim_end_matches("/connect");
        if states.has_value_between(base, 3, from, to) { running.push(cand); }
    }

    match running.len() {
        1 => Decision::Bind {
            address: running[0].address.clone(),
            args: running[0].args.clone(),
            confidence: BindConfidence::State,
        },
        // Two clips claim the press and both were seen playing. Refusing is the
        // only honest answer.
        2.. => Decision::Ambiguous { count: running.len() },
        0 => match c.candidates.len() {
            // One address, no state: bind, but record that it is unverified.
            1 => Decision::Bind {
                address: c.candidates[0].address.clone(),
                args: c.candidates[0].args.clone(),
                confidence: BindConfidence::Low,
            },
            // Several addresses and no evidence to choose between them.
            n => Decision::Ambiguous { count: n },
        },
    }
}

/// Arena events may carry no argument. Never learn a release or state update.
pub fn is_event_press(ev: &OscEvent) -> bool {
    ev.args.is_empty() || button_argument(ev) == Some(1)
}

fn trigger_argument(ev: &OscEvent) -> Option<i32> {
    if is_clip_connect(ev) { return button_argument(ev); }
    (crate::model::project::group_or_column_label(&ev.address).is_some()
        && is_event_press(ev)).then_some(1)
}

fn button_argument(ev: &OscEvent) -> Option<i32> {
    match ev.args.first()? {
        OscArgValue::Int(v) => Some(*v),
        OscArgValue::Float(v) if (*v - 1.0).abs() < 0.005 => Some(1),
        OscArgValue::Float(v) if v.abs() < 0.005 => Some(0),
        OscArgValue::Bool(true) => Some(1),
        OscArgValue::Bool(false) => Some(0),
        _ => None,
    }
}

fn is_clip_connect(ev: &OscEvent) -> bool {
    let a = ev.address.trim();
    let Some(base) = a.strip_suffix("/connect") else { return false };
    crate::clip_state::parse_clip_path(base).is_some()
}

/// The first float in a message, whatever precedes it.
fn first_float(ev: &OscEvent) -> Option<f32> {
    ev.args.iter().find_map(|a| match a {
        OscArgValue::Float(v) => Some(*v),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> MidiControlKey { MidiControlKey::new("K", 1, MidiControlKind::Note, n) }

    fn osc(address: &str, arg: OscArgValue, at: f64) -> OscEvent {
        OscEvent { address: address.into(), args: vec![arg], at_secs: at, from: None }
    }

    fn settings() -> MidiRecSettings { MidiRecSettings::default() }

    fn press(l: &mut OscLearn, k: &MidiControlKey, at: f64) {
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: k,
            value: 100, at_secs: at }, &ClipStateTable::default());
    }

    fn states_with(base: &str, value: i32, at: f64) -> ClipStateTable {
        let mut t = ClipStateTable::default();
        t.push_connected(&format!("{base}/connected"), value, at);
        t
    }

    #[test]
    fn a_single_address_with_state_is_bound_when_the_window_closes() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 10.01);
        assert_eq!(l.feed(LearnInput::Osc { event: &ev, at_secs: 10.01 }, &ClipStateTable::default()),
                   LearnResult::Idle, "nothing binds before the window closes");
        let states = states_with("/composition/layers/1/clips/2", 3, 10.02);
        // 200 ms later.
        let r = l.tick(10.21, &states);
        match r {
            LearnResult::Bound { cue_id, address, confidence, .. } => {
                assert_eq!(cue_id, "c1");
                assert_eq!(address, "/composition/layers/1/clips/2/connect");
                assert_eq!(confidence, BindConfidence::State);
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn a_candidate_echoing_before_the_press_still_counts() {
        // The MIDI and OSC streams are independent; measured skew is ~20 ms.
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 9.99);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 9.99 }, &ClipStateTable::default());
        press(&mut l, &k, 10.0);
        let states = states_with("/composition/layers/1/clips/2", 3, 10.01);
        assert!(matches!(l.tick(10.21, &states), LearnResult::Bound { .. }));
    }

    #[test]
    fn an_address_after_the_window_is_never_a_candidate() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 10.30);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 10.30 }, &ClipStateTable::default());
        assert_eq!(l.tick(10.21, &ClipStateTable::default()), LearnResult::Idle,
                   "the window closed before the address arrived");
    }

    #[test]
    fn two_clips_claiming_the_press_are_refused() {
        // Measured: pressing two clips on different layers in the same millisecond
        // echoes connect 1 for both, and both report connected 3.
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        for addr in ["/composition/layers/1/clips/1/connect",
                     "/composition/layers/2/clips/1/connect"] {
            let ev = osc(addr, OscArgValue::Int(1), 10.01);
            l.feed(LearnInput::Osc { event: &ev, at_secs: 10.01 }, &ClipStateTable::default());
        }
        let mut states = ClipStateTable::default();
        states.push_connected("/composition/layers/1/clips/1/connected", 3, 10.01);
        states.push_connected("/composition/layers/2/clips/1/connected", 3, 10.01);
        match l.tick(10.21, &states) {
            LearnResult::Ambiguous { candidates, .. } => assert_eq!(candidates, 2),
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        assert!(l.armed_cue().is_none(), "a refusal still closes the arm");
    }

    #[test]
    fn two_candidates_are_separated_by_who_reported_state() {
        // Same layer, one clip wins: only the winner reports 3.
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        for c in 1..=2 {
            let ev = osc(&format!("/composition/layers/1/clips/{c}/connect"), OscArgValue::Int(1), 10.01);
            l.feed(LearnInput::Osc { event: &ev, at_secs: 10.01 }, &ClipStateTable::default());
        }
        let states = states_with("/composition/layers/1/clips/2", 3, 10.01);
        match l.tick(10.21, &states) {
            LearnResult::Bound { address, .. } =>
                assert_eq!(address, "/composition/layers/1/clips/2/connect"),
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn a_single_candidate_without_state_binds_at_low_confidence() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 10.01);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 10.01 }, &ClipStateTable::default());
        match l.tick(10.21, &ClipStateTable::default()) {
            LearnResult::Bound { confidence, .. } => assert_eq!(confidence, BindConfidence::Low),
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn learn_group_and_column_triggers() {
        for address in ["/composition/columns/2/connect", "/composition/groups/1/columns/3/connect",
                        "/composition/groups/2/disconnectlayers"] {
            let mut l = OscLearn::new(settings());
            l.arm("c1", None, LearnKind::OscOnly);
            let event = osc(address, OscArgValue::Int(1), 20.0);
            let states = ClipStateTable::default();
            l.feed(LearnInput::Osc { event: &event, at_secs: 20.0 }, &states);
            assert!(matches!(l.tick(20.21, &states), LearnResult::Bound {address: a, ..} if a == address));
        }
    }

    #[test]
    fn status_release_selected_layer_and_value_two_are_never_candidates() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        for (addr, arg) in [
            ("/composition/columns/2/connect", OscArgValue::Int(0)),
            ("/composition/columns/2/connected", OscArgValue::Int(1)),
            ("/composition/groups/2/disconnectlayers", OscArgValue::Bool(false)),
            ("/composition/groups/2/columns/0/connect", OscArgValue::Int(1)),
            ("/composition/selectedlayer/clips/1/connect", OscArgValue::Int(1)),
            ("/composition/layers/1/clips/2/connect", OscArgValue::Int(2)),
        ] {
            let ev = osc(addr, arg, 10.01);
            l.feed(LearnInput::Osc { event: &ev, at_secs: 10.01 }, &ClipStateTable::default());
        }
        assert_eq!(l.tick(10.21, &ClipStateTable::default()), LearnResult::Idle);
    }

    #[test]
    fn the_same_address_twice_is_one_candidate() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        for _ in 0..2 {
            let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 10.01);
            l.feed(LearnInput::Osc { event: &ev, at_secs: 10.01 }, &ClipStateTable::default());
        }
        let states = states_with("/composition/layers/1/clips/2", 3, 10.01);
        assert!(matches!(l.tick(10.21, &states), LearnResult::Bound { .. }),
                "an echo must not look like a second clip");
    }

    #[test]
    fn a_float_one_counts_as_a_connect() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Float(1.0), 10.01);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 10.01 }, &ClipStateTable::default());
        let states = states_with("/composition/layers/1/clips/2", 3, 10.01);
        assert!(matches!(l.tick(10.21, &states), LearnResult::Bound { .. }));
    }

    #[test]
    fn a_foreign_control_closes_the_window_and_never_binds() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        let other = key(62);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &other,
            value: 100, at_secs: 10.05 }, &ClipStateTable::default());
        let ev = osc("/composition/layers/1/clips/3/connect", OscArgValue::Int(1), 10.06);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 10.06 }, &ClipStateTable::default());
        let states = states_with("/composition/layers/1/clips/3", 3, 10.06);
        assert_eq!(l.tick(10.30, &states), LearnResult::Idle);
        assert!(l.armed_cue().is_none());
    }

    #[test]
    fn a_second_press_of_the_armed_key_abandons_the_window() {
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        press(&mut l, &k, 10.05);
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 10.06);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 10.06 }, &ClipStateTable::default());
        let states = states_with("/composition/layers/1/clips/2", 3, 10.06);
        assert_eq!(l.tick(10.30, &states), LearnResult::Idle);
    }

    #[test]
    fn a_cc_binds_only_a_float_close_to_the_captured_value() {
        let mut l = OscLearn::new(settings());
        let cc = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 1);
        l.arm("c1", Some(cc.clone()), LearnKind::Cc);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::ControlChange, key: &cc,
            value: 64, at_secs: 10.0 }, &ClipStateTable::default());
        let far = osc("/composition/layers/1/video/opacity", OscArgValue::Float(0.9), 10.01);
        assert_eq!(l.feed(LearnInput::Osc { event: &far, at_secs: 10.01 }, &ClipStateTable::default()),
                   LearnResult::Idle);
        let near = osc("/composition/layers/1/video/opacity", OscArgValue::Float(64.0 / 127.0), 10.02);
        assert!(matches!(
            l.feed(LearnInput::Osc { event: &near, at_secs: 10.02 }, &ClipStateTable::default()),
            LearnResult::Bound { .. }));
    }

    #[test]
    fn a_fader_may_move_inside_its_own_window() {
        let mut l = OscLearn::new(settings());
        let cc = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 1);
        l.arm("c1", Some(cc.clone()), LearnKind::Cc);
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::ControlChange, key: &cc,
            value: 64, at_secs: 10.0 }, &ClipStateTable::default());
        l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::ControlChange, key: &cc,
            value: 65, at_secs: 10.01 }, &ClipStateTable::default());
        let near = osc("/composition/layers/1/video/opacity", OscArgValue::Float(65.0 / 127.0), 10.02);
        assert!(matches!(
            l.feed(LearnInput::Osc { event: &near, at_secs: 10.02 }, &ClipStateTable::default()),
            LearnResult::Bound { .. }));
    }

    #[test]
    fn an_osc_only_arm_binds_the_next_connect_without_a_midi_press() {
        let mut l = OscLearn::new(settings());
        l.arm("c1", None, LearnKind::OscOnly);
        // The operator armed, then clicks the clip in Resolume. The click can come
        // long after the arm, so the first qualifying address opens the window.
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 20.0);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 20.0 }, &ClipStateTable::default());
        let states = states_with("/composition/layers/1/clips/2", 3, 20.01);
        assert!(matches!(l.tick(20.21, &states), LearnResult::Bound { .. }));
        assert!(l.armed_cue().is_none(), "a bind always clears the arm");
    }

    #[test]
    fn b13_two_controls_can_learn_the_same_clip() {
        let mut l = OscLearn::new(settings());
        let address = "/composition/layers/1/clips/2/connect";
        let mut project = crate::Project::new("Shared clip");
        let mut recorder = crate::record::MidiRecorder::new();
        let mut rows = Vec::new();
        for (index, note) in [60, 62].into_iter().enumerate() {
            let key = key(note);
            let at = 10.0 + index as f64;
            let event = crate::midi_in::decode(&key.port, &[0x90 | (key.channel - 1), note, 100], at).unwrap();
            let gesture = recorder.feed(&event, 30 * index as u64).gestures.pop().unwrap();
            let block = crate::midi_record::apply(&mut project, "main", &gesture).unwrap().unwrap();
            let cue_id = project.instances[&block].cue_id.clone();
            l.arm(&cue_id, Some(key.clone()), LearnKind::Note);
            press(&mut l, &key, at);
            let ev = osc(address, OscArgValue::Int(1), at + 0.01);
            l.feed(LearnInput::Osc { event: &ev, at_secs: at + 0.01 }, &ClipStateTable::default());
            let states = states_with("/composition/layers/1/clips/2", 3, at + 0.01);
            let LearnResult::Bound { cue_id: resolved, address: target, .. } =
                l.tick(at + 0.21, &states)
            else { panic!("control {note} should bind to the clip") };
            assert_eq!((resolved.as_str(), target.as_str()), (cue_id.as_str(), address));
            project.set_cue_osc_address(&resolved, &target).unwrap();
            assert_eq!(project.midi_osc_address(&gesture.key), Some(address));
            rows.push(project.instances[&block].track.clone());
        }
        assert_ne!(rows[0], rows[1]);
    }

    #[test]
    fn the_release_of_the_key_does_not_cancel_its_own_window() {
        // A 100 ms tap is normal, and its note-off lands well inside the 200 ms
        // window. Treating it as a foreign event disarmed the window before it
        // could close, so a press learned nothing.
        let mut l = OscLearn::new(settings());
        let k = key(60);
        l.arm("c1", Some(k.clone()), LearnKind::Note);
        press(&mut l, &k, 10.0);
        l.feed(LearnInput::Midi { note_on: false, kind: MidiControlKind::Note, key: &k,
            value: 0, at_secs: 10.1 }, &ClipStateTable::default());
        let ev = osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 10.11);
        l.feed(LearnInput::Osc { event: &ev, at_secs: 10.11 }, &ClipStateTable::default());
        let states = states_with("/composition/layers/1/clips/2", 3, 10.11);
        assert!(matches!(l.tick(10.21, &states), LearnResult::Bound { .. }),
                "the tap's release must not cancel the bind");
    }

    #[test]
    fn the_default_window_is_two_hundred_milliseconds() {
        assert_eq!(OscLearn::new(MidiRecSettings::default()).window_ms(), 200);
    }
}
