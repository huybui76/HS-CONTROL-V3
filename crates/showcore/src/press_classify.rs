//! Deciding whether one press of a key behaves like Trigger or Piano.
//!
//! Resolume never says "this key is a Piano key". What it does say is what each
//! clip is doing, on `/composition/layers/N/clips/M/connected`: `3` while the clip
//! plays, `1` when it is connected but stopped. That is the evidence this module
//! reads, and it is why a `connect 0` is never used: measured on Arena 7.28.1 only
//! 6 of 24 `connect 0` commands actually stopped their clip.
//!
//! The shape of a press is what distinguishes the two modes:
//!
//! | what the clip did | mode |
//! |---|---|
//! | still playing at release, and stopped shortly after | Piano |
//! | still playing at release, and kept playing | Trigger |
//! | anything else | unknown |
//!
//! "Unknown" is a real answer, not a failure. Three situations force it because
//! the evidence is ambiguous rather than absent:
//!
//!   * another clip on the same layer started — the stop may be that clip taking
//!     over, not the operator letting go (measured: B reports 3 and A reports 1 at
//!     the same instant, with no `connect 0` for A);
//!   * the layer was cleared, which always stops the clip;
//!   * the key was held at least as long as the clip lasts, so it could have ended
//!     on its own.
//!
//! Nothing here sleeps or blocks: a press is classified when its window closes,
//! which the caller asks for on a later tick.

use crate::clip_state::ClipStateTable;
use crate::model::midi_capture::MidiRecSettings;

/// What one press looked like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressClass {
    /// The clip was playing at release and stopped just after: the key was held.
    Piano,
    /// The clip was playing at release and stayed playing: the key latched it.
    Trigger,
    /// Not enough unambiguous evidence; keep whatever mode the cue already has.
    Unknown,
}

impl PressClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            PressClass::Piano => "piano",
            PressClass::Trigger => "trigger",
            PressClass::Unknown => "unknown",
        }
    }
}

/// One press to classify, independent of the document.
#[derive(Debug, Clone, PartialEq)]
pub struct PressObservation {
    /// Clip address without `/connect`, e.g. `/composition/layers/1/clips/2`.
    pub base: String,
    /// Monotonic seconds at the note-on.
    pub t_on: f64,
    /// Monotonic seconds at the note-off.
    pub t_off: f64,
    /// The clip's own length, when it is known.
    pub video_len_secs: Option<f64>,
}

/// Why a press could not be classified. Reported to the Inspector so the operator
/// knows which measurement is at fault rather than being told "unknown".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownReason {
    /// No `/connected` for this clip at all inside the observation window.
    NoState,
    /// The clip was not playing at release.
    NotRunning,
    /// Another clip on the same layer started playing.
    ReplacedBySibling,
    /// `/layers/N/clear` was sent to this layer.
    LayerCleared,
    /// The key was held at least as long as the clip lasts.
    HeldToClipEnd,
}

impl UnknownReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            UnknownReason::NoState => "no_state",
            UnknownReason::NotRunning => "not_running",
            UnknownReason::ReplacedBySibling => "replaced",
            UnknownReason::LayerCleared => "cleared",
            UnknownReason::HeldToClipEnd => "held_to_end",
        }
    }
}

/// The full outcome of one observation: a class, plus the reason when ambiguous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classification {
    pub class: PressClass,
    pub reason: Option<UnknownReason>,
}

impl Classification {
    fn yes(class: PressClass) -> Self { Classification { class, reason: None } }
    fn no(reason: UnknownReason) -> Self {
        Classification { class: PressClass::Unknown, reason: Some(reason) }
    }
}

/// Classify one press against the clip states seen around it.
///
/// The windows come from `settings`, which the operator can change; this function
/// only reads them, so a show whose Resolume instance is slower can widen them
/// without touching code.
pub fn classify(
    obs: &PressObservation,
    settings: &MidiRecSettings,
    states: &ClipStateTable,
) -> Classification {
    let base = obs.base.trim();
    let Some(layer) = crate::clip_state::layer_of(&format!("{base}/connect")) else {
        return Classification::no(UnknownReason::NoState);
    };
    let lookback = settings.state_lookback_secs();
    let grace = settings.release_grace_secs();
    let post = settings.post_release_window_secs();

    // Evidence must exist at all, and inside the press: a state from minutes ago
    // describes a different gesture.
    if !states.has_any_state_between(base, obs.t_on - lookback, obs.t_off + post) {
        return Classification::no(UnknownReason::NoState);
    }

    // Guards first: when the clip was taken away, the stop is not the operator's.
    if states.sibling_reached(layer, base, 3, obs.t_on, obs.t_off + post).is_some() {
        return Classification::no(UnknownReason::ReplacedBySibling);
    }
    if states.cleared_between(layer, obs.t_on, obs.t_off + post) {
        return Classification::no(UnknownReason::LayerCleared);
    }
    if let Some(len) = obs.video_len_secs {
        let held = obs.t_off - obs.t_on;
        if held >= len - settings.end_of_clip_margin_secs() {
            return Classification::no(UnknownReason::HeldToClipEnd);
        }
    }

    // A start slightly before the MIDI event or a stop slightly before the
    // release can be normal OSC/MIDI skew. Earlier stops end the gesture.
    let release_start = obs.t_off - grace;
    let running_before_release = states.last_value_between(base, obs.t_on - lookback, release_start)
        .is_some_and(|state| state.value == 3);
    let running_at_release = states.has_value_between(base, 3, release_start, obs.t_off + grace);
    if !running_before_release && !running_at_release {
        return Classification::no(UnknownReason::NotRunning);
    }

    match states.last_value_between(base, obs.t_on - lookback, obs.t_off + post) {
        Some(state) if state.value == 1 && state.at_secs >= release_start =>
            Classification::yes(PressClass::Piano),
        Some(state) if state.value == 3 => Classification::yes(PressClass::Trigger),
        _ => Classification::no(UnknownReason::NotRunning),
    }
}

/// A press waiting for its window to close.
#[derive(Debug, Clone)]
pub struct PendingPress {
    /// What the host needs to attribute the result: the cue whose mode may change
    /// and the blocks that press created.
    pub cue_id: String,
    pub block_ids: Vec<String>,
    pub obs: PressObservation,
    /// Monotonic seconds after which the evidence is complete.
    pub deadline: f64,
}

/// A settled press.
#[derive(Debug, Clone)]
pub struct SettledPress {
    pub cue_id: String,
    pub block_ids: Vec<String>,
    pub obs: PressObservation,
    pub outcome: Classification,
}

/// Presses waiting for `t_off + post_release_window`.
///
/// A queue rather than a sleep: the host calls `settle` on the frames it already
/// owns, so nothing blocks and the order of settlement is the order of deadlines.
#[derive(Debug, Default)]
pub struct PressQueue {
    pending: Vec<PendingPress>,
}

impl PressQueue {
    pub fn new() -> Self { Self::default() }

    pub fn len(&self) -> usize { self.pending.len() }
    pub fn is_empty(&self) -> bool { self.pending.is_empty() }

    /// Queue a press. Its deadline is the release plus the post-release window.
    pub fn push(&mut self, mut press: PendingPress, settings: &MidiRecSettings) {
        press.deadline = press.obs.t_off + settings.post_release_window_secs();
        self.pending.push(press);
        // A press is a few hundred milliseconds; a queue this long means the host
        // stopped calling settle, and holding them forever would leak.
        if self.pending.len() > 512 { self.pending.remove(0); }
    }

    /// Every press whose window has closed. The queue keeps the rest.
    pub fn settle(&mut self, now: f64, settings: &MidiRecSettings, states: &ClipStateTable)
        -> Vec<SettledPress>
    {
        let mut out = Vec::new();
        let mut kept = Vec::with_capacity(self.pending.len());
        for press in self.pending.drain(..) {
            if now < press.deadline {
                kept.push(press);
                continue;
            }
            let outcome = classify(&press.obs, settings, states);
            out.push(SettledPress {
                cue_id: press.cue_id,
                block_ids: press.block_ids,
                obs: press.obs,
                outcome,
            });
        }
        self.pending = kept;
        out
    }

    /// Drop presses for a cue that no longer exists (deleted while pending).
    pub fn forget_cue(&mut self, cue_id: &str) {
        self.pending.retain(|p| p.cue_id != cue_id);
    }

    pub fn clear(&mut self) { self.pending.clear(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "/composition/layers/1/clips/2";

    fn settings() -> MidiRecSettings { MidiRecSettings::default() }

    fn states(values: &[(i32, f64)]) -> ClipStateTable {
        let mut t = ClipStateTable::default();
        for (v, at) in values {
            t.push_connected(&format!("{BASE}/connected"), *v, *at);
        }
        t
    }

    fn obs(t_on: f64, t_off: f64) -> PressObservation {
        PressObservation { base: BASE.into(), t_on, t_off, video_len_secs: None }
    }

    // Test 1: a 100 ms tap and a 2 s hold both leave the clip playing after the
    // release, so both are Trigger.
    #[test]
    fn a_tap_that_leaves_the_clip_playing_is_trigger() {
        let s = settings();
        let t = states(&[(3, 10.01)]);
        assert_eq!(classify(&obs(10.0, 10.1), &s, &t).class, PressClass::Trigger);
    }

    #[test]
    fn a_long_hold_that_leaves_the_clip_playing_is_still_trigger() {
        let s = settings();
        let t = states(&[(3, 10.01)]);
        assert_eq!(classify(&obs(10.0, 12.0), &s, &t).class, PressClass::Trigger);
    }

    // Test 2: playing at release, then 1 within the post-release window = Piano.
    #[test]
    fn a_clip_that_stops_just_after_the_release_is_piano() {
        let s = settings();
        let t = states(&[(3, 10.01), (1, 10.12)]);
        assert_eq!(classify(&obs(10.0, 10.1), &s, &t).class, PressClass::Piano);
    }

    #[test]
    fn a_stop_inside_the_grace_counts_even_if_it_arrives_first() {
        // The `connected 1` can be read a millisecond before the note-off.
        let s = settings();
        let t = states(&[(3, 10.01), (1, 10.095)]);
        assert_eq!(classify(&obs(10.0, 10.1), &s, &t).class, PressClass::Piano);
    }

    #[test]
    fn a_stop_after_the_post_release_window_is_too_late() {
        let s = settings();
        // Release at 10.1, window 300 ms → 10.4. A stop at 10.5 is a later action.
        let t = states(&[(3, 10.01), (1, 10.5)]);
        assert_eq!(classify(&obs(10.0, 10.1), &s, &t).class, PressClass::Trigger);
    }

    #[test]
    fn a_clip_that_stopped_before_the_release_is_not_confirmed_as_trigger() {
        let s = settings();
        let t = states(&[(3, 10.01), (1, 10.12)]);
        assert_eq!(classify(&obs(10.0, 10.8), &s, &t).class, PressClass::Unknown);
    }

    // Test 3: another clip on the same layer took over → never Piano.
    #[test]
    fn a_sibling_taking_over_the_layer_makes_the_press_unknown() {
        let s = settings();
        let mut t = states(&[(3, 10.01), (1, 10.12)]);
        t.push_connected("/composition/layers/1/clips/3/connected", 3, 10.12);
        let c = classify(&obs(10.0, 10.1), &s, &t);
        assert_eq!(c.class, PressClass::Unknown);
        assert_eq!(c.reason, Some(UnknownReason::ReplacedBySibling));
    }

    #[test]
    fn a_sibling_on_another_layer_is_not_a_replacement() {
        let s = settings();
        let mut t = states(&[(3, 10.01)]);
        t.push_connected("/composition/layers/2/clips/3/connected", 3, 10.12);
        assert_eq!(classify(&obs(10.0, 10.1), &s, &t).class, PressClass::Trigger);
    }

    // Test 4: a layer clear is a guard.
    #[test]
    fn a_layer_clear_makes_the_press_unknown() {
        let s = settings();
        let mut t = states(&[(3, 10.01), (1, 10.12)]);
        t.push_clear("/composition/layers/1/clear", 10.12);
        let c = classify(&obs(10.0, 10.1), &s, &t);
        assert_eq!(c.class, PressClass::Unknown);
        assert_eq!(c.reason, Some(UnknownReason::LayerCleared));
    }

    // Test 5: holding to the end of the clip is ambiguous.
    #[test]
    fn a_hold_that_reaches_the_clip_end_is_unknown() {
        let s = settings();
        let t = states(&[(3, 10.01), (1, 16.9)]);
        let mut o = obs(10.0, 16.85);
        o.video_len_secs = Some(7.0);
        let c = classify(&o, &s, &t);
        assert_eq!(c.class, PressClass::Unknown);
        assert_eq!(c.reason, Some(UnknownReason::HeldToClipEnd));
    }

    #[test]
    fn a_short_hold_on_a_long_clip_is_not_near_its_end() {
        let s = settings();
        let t = states(&[(3, 10.01)]);
        let mut o = obs(10.0, 12.0);
        o.video_len_secs = Some(60.0);
        assert_eq!(classify(&o, &s, &t).class, PressClass::Trigger);
    }

    // Test 6: no state at all.
    #[test]
    fn no_state_at_all_is_unknown() {
        let s = settings();
        let c = classify(&obs(10.0, 10.1), &s, &ClipStateTable::default());
        assert_eq!(c.class, PressClass::Unknown);
        assert_eq!(c.reason, Some(UnknownReason::NoState));
    }

    #[test]
    fn a_state_from_before_the_press_window_does_not_count() {
        let s = settings();
        // 2 s before the press: a different gesture.
        let t = states(&[(3, 8.0)]);
        let c = classify(&obs(10.0, 10.1), &s, &t);
        assert_eq!(c.class, PressClass::Unknown);
        assert_eq!(c.reason, Some(UnknownReason::NoState));
    }

    #[test]
    fn a_clip_that_was_not_playing_at_release_is_unknown() {
        let s = settings();
        let t = states(&[(1, 10.02)]);
        let c = classify(&obs(10.0, 10.1), &s, &t);
        assert_eq!(c.class, PressClass::Unknown);
        assert_eq!(c.reason, Some(UnknownReason::NotRunning));
    }

    // Test 7: a stray connect 0 never makes a Piano. There is no code path from a
    // connect value to a classification at all, so the strongest statement the
    // table allows is that a state that never says 1 stays Trigger.
    #[test]
    fn a_running_clip_with_no_stop_stays_trigger_whatever_the_commands_were() {
        let s = settings();
        let t = states(&[(3, 10.01)]);
        assert_eq!(classify(&obs(10.0, 10.1), &s, &t).class, PressClass::Trigger);
        assert_eq!(classify(&obs(10.0, 10.1), &s, &t).reason, None);
    }

    #[test]
    fn an_address_that_is_not_a_clip_is_unknown_rather_than_guessed() {
        let s = settings();
        let o = PressObservation {
            base: "/composition/columns/2".into(),
            t_on: 10.0, t_off: 10.1, video_len_secs: None,
        };
        assert_eq!(classify(&o, &s, &ClipStateTable::default()).class, PressClass::Unknown);
    }

    // --- the deadline queue -------------------------------------------------

    #[test]
    fn a_press_settles_only_after_its_window_closes() {
        let s = settings();
        let mut q = PressQueue::new();
        q.push(PendingPress {
            cue_id: "c1".into(), block_ids: vec!["b1".into()],
            obs: obs(10.0, 10.1), deadline: 0.0,
        }, &s);
        assert_eq!(q.len(), 1);
        let t = states(&[(3, 10.01), (1, 10.12)]);
        assert!(q.settle(10.3, &s, &t).is_empty(), "window ends at 10.4");
        let out = q.settle(10.41, &s, &t);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].outcome.class, PressClass::Piano);
        assert_eq!(out[0].block_ids, vec!["b1".to_string()]);
        assert!(q.is_empty(), "a settled press leaves the queue");
    }

    #[test]
    fn presses_settle_in_deadline_order_and_keep_their_own_evidence() {
        let s = settings();
        let mut q = PressQueue::new();
        for (cue, t_on, t_off) in [("a", 10.0, 10.1), ("b", 10.05, 10.2)] {
            q.push(PendingPress {
                cue_id: cue.into(), block_ids: Vec::new(),
                obs: obs(t_on, t_off), deadline: 0.0,
            }, &s);
        }
        let t = states(&[(3, 10.01)]);
        // a ends at 10.4, b at 10.5: asking in between settles only a.
        let first: Vec<String> = q.settle(10.45, &s, &t).into_iter().map(|x| x.cue_id).collect();
        assert_eq!(first, vec!["a".to_string()], "b's window ends at 10.5");
        let second: Vec<String> = q.settle(10.55, &s, &t).into_iter().map(|x| x.cue_id).collect();
        assert_eq!(second, vec!["b".to_string()]);
    }

    #[test]
    fn a_deleted_cue_stops_holding_a_pending_press() {
        let s = settings();
        let mut q = PressQueue::new();
        q.push(PendingPress {
            cue_id: "gone".into(), block_ids: Vec::new(),
            obs: obs(10.0, 10.1), deadline: 0.0,
        }, &s);
        q.forget_cue("gone");
        assert!(q.is_empty());
    }

    #[test]
    fn a_queue_that_is_never_drained_does_not_grow_without_bound() {
        let s = settings();
        let mut q = PressQueue::new();
        for i in 0..600 {
            q.push(PendingPress {
                cue_id: format!("c{i}"), block_ids: Vec::new(),
                obs: obs(10.0, 10.1), deadline: 0.0,
            }, &s);
        }
        assert!(q.len() <= 512);
    }
}
