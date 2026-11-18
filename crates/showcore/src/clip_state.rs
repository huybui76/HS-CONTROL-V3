//! What Resolume says each clip is doing, kept as a short history.
//!
//! Resolume publishes `/composition/layers/N/clips/M/connected` whenever a clip's
//! state changes, and the value is the authority:
//!
//! | value | meaning |
//! |-------|---------|
//! | `3`   | the clip is playing |
//! | `1`   | connected but not playing |
//! | `2`   | only ever seen on `/columns/N/connected`, never on a clip |
//! | `0`   | never observed on a clip |
//!
//! A `connect 0` on the command address is **not** evidence that a clip stopped:
//! measured on Resolume Arena 7.28.1, only 6 of 24 `connect 0` commands stopped
//! their clip. `/composition/layers/N/clear 1` does stop the clip and always
//! produces `connected 1`, so it is recorded here too and used as a guard.
//!
//! This module is data and queries only: no clock of its own, no I/O, no lock. The
//! caller stamps each entry with the monotonic seconds it received the packet on,
//! which is what makes the history comparable with MIDI press timestamps.

use std::collections::VecDeque;

/// One observed `/…/connected` value.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipStateEntry {
    /// Address without the `/connected` suffix, e.g.
    /// `/composition/layers/1/clips/2`.
    pub base: String,
    pub layer: u32,
    pub clip: u32,
    pub value: i32,
    /// Monotonic seconds, supplied by the caller at receipt.
    pub at_secs: f64,
}

/// One `/composition/layers/N/clear` command, kept as a guard.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerClearEntry {
    pub layer: u32,
    pub at_secs: f64,
}

/// The clip states Resolume has reported recently.
///
/// Bounded twice on purpose: a runaway composition must not grow this without
/// limit, and stale entries are worse than none because a state from a minute ago
/// would silently classify a press.
#[derive(Debug, Clone)]
pub struct ClipStateTable {
    entries: VecDeque<ClipStateEntry>,
    clears: VecDeque<LayerClearEntry>,
    capacity: usize,
    max_age_secs: f64,
}

impl Default for ClipStateTable {
    fn default() -> Self { Self::new(2000, 30.0) }
}

impl ClipStateTable {
    pub fn new(capacity: usize, max_age_secs: f64) -> Self {
        ClipStateTable {
            entries: VecDeque::new(),
            clears: VecDeque::new(),
            capacity: capacity.max(16),
            max_age_secs: max_age_secs.max(1.0),
        }
    }

    pub fn capacity(&self) -> usize { self.capacity }
    pub fn max_age_secs(&self) -> f64 { self.max_age_secs }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }

    /// Record a `/connected` message. Returns false for anything else, so the
    /// caller can pass every inbound packet without pre-filtering.
    pub fn push_connected(&mut self, address: &str, value: i32, at_secs: f64) -> bool {
        let Some((layer, clip, base)) = parse_connected(address) else { return false };
        self.push(ClipStateEntry { base, layer, clip, value, at_secs });
        true
    }

    /// Record a `/layers/N/clear` command.
    pub fn push_clear(&mut self, address: &str, at_secs: f64) -> bool {
        let Some(layer) = parse_layer_clear(address) else { return false };
        self.clears.push_back(LayerClearEntry { layer, at_secs });
        // A clear is a guard, not history worth keeping long.
        while self.clears.len() > self.capacity { self.clears.pop_front(); }
        true
    }

    fn push(&mut self, entry: ClipStateEntry) {
        self.entries.push_back(entry);
        while self.entries.len() > self.capacity { self.entries.pop_front(); }
    }

    /// Drop everything older than `now - max_age`. Called by the host's tick, so
    /// an idle app does not keep a stale history for a clip that stopped long ago.
    pub fn prune(&mut self, now_secs: f64) {
        let oldest = now_secs - self.max_age_secs;
        while self.entries.front().is_some_and(|e| e.at_secs < oldest) {
            self.entries.pop_front();
        }
        while self.clears.front().is_some_and(|e| e.at_secs < oldest) {
            self.clears.pop_front();
        }
    }

    /// The most recent value reported at or before `at_secs`.
    pub fn last_value_at(&self, base: &str, at_secs: f64) -> Option<&ClipStateEntry> {
        self.entries.iter().rev().find(|e| e.base == base && e.at_secs <= at_secs)
    }

    /// The most recent value inside `[from, to]`, newest first.
    pub fn last_value_between(&self, base: &str, from: f64, to: f64) -> Option<&ClipStateEntry> {
        self.entries.iter().rev()
            .find(|e| e.base == base && e.at_secs >= from && e.at_secs <= to)
    }

    /// True when this clip reported the given value anywhere in the window.
    pub fn has_value_between(&self, base: &str, value: i32, from: f64, to: f64) -> bool {
        self.entries.iter()
            .any(|e| e.base == base && e.value == value && e.at_secs >= from && e.at_secs <= to)
    }

    /// True when the clip reported any state in the window.
    pub fn has_any_state_between(&self, base: &str, from: f64, to: f64) -> bool {
        self.entries.iter().any(|e| e.base == base && e.at_secs >= from && e.at_secs <= to)
    }

    /// A clip on the same layer other than `except_base` that reached `value`
    /// inside the window. This is the "replaced by a sibling" guard: when clip B
    /// takes over layer L, B reports 3 and A reports 1 with no `connect 0` of its
    /// own, so A's stop must not be read as the operator releasing a key.
    pub fn sibling_reached(&self, layer: u32, except_base: &str, value: i32,
                           from: f64, to: f64) -> Option<&ClipStateEntry> {
        self.entries.iter().find(|e| {
            e.layer == layer && e.base != except_base && e.value == value
                && e.at_secs >= from && e.at_secs <= to
        })
    }

    /// True when `/layers/N/clear` was sent to this layer inside the window.
    pub fn cleared_between(&self, layer: u32, from: f64, to: f64) -> bool {
        self.clears.iter().any(|c| c.layer == layer && c.at_secs >= from && c.at_secs <= to)
    }

    /// Whether any `/connected` has ever been recorded. The Inspector uses this to
    /// tell "Resolume is not sending enough OSC" apart from "this clip said
    /// nothing", which look identical from a single press.
    pub fn has_any_state(&self) -> bool { !self.entries.is_empty() }
}

/// `/composition/layers/L/clips/C/connected` → `(layer, clip, base)`.
fn parse_connected(address: &str) -> Option<(u32, u32, String)> {
    let a = address.trim();
    let base = a.strip_suffix("/connected")?;
    let (layer, clip) = parse_clip_path(base)?;
    Some((layer, clip, base.to_string()))
}

/// `/composition/layers/L/clips/C/connect` or `…/connected` → `(L, C)`.
pub fn parse_clip_path(path: &str) -> Option<(u32, u32)> {
    let rest = path.trim().strip_prefix("/composition/layers/")?;
    let mut parts = rest.split('/');
    let layer: u32 = parts.next()?.parse().ok()?;
    if parts.next()? != "clips" { return None; }
    let clip: u32 = parts.next()?.parse().ok()?;
    Some((layer, clip))
}

/// Layer number of a `/composition/layers/N/clear` address.
fn parse_layer_clear(address: &str) -> Option<u32> {
    let rest = address.trim().strip_prefix("/composition/layers/")?;
    let mut parts = rest.split('/');
    let layer: u32 = parts.next()?.parse().ok()?;
    if parts.next()? != "clear" { return None; }
    Some(layer)
}

/// The layer number of any clip address, when it is one.
pub fn layer_of(path: &str) -> Option<u32> {
    parse_clip_path(path).map(|(l, _)| l)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(layer: u32, clip: u32) -> String {
        format!("/composition/layers/{layer}/clips/{clip}/connected")
    }

    #[test]
    fn only_clip_connected_addresses_are_recorded() {
        let mut t = ClipStateTable::default();
        assert!(t.push_connected(&clip(1, 2), 3, 1.0));
        assert!(!t.push_connected("/composition/selectedlayer/position", 0, 1.0));
        assert!(!t.push_connected("/composition/layers/1/clips/2/connect", 1, 1.0));
        assert!(!t.push_connected("/composition/columns/2/connected", 2, 1.0));
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn the_last_value_before_an_instant_is_what_was_true_then() {
        let mut t = ClipStateTable::default();
        t.push_connected(&clip(1, 1), 3, 10.0);
        t.push_connected(&clip(1, 1), 1, 10.4);
        assert_eq!(t.last_value_at(&clip(1, 1).replace("/connected", ""), 10.2).unwrap().value, 3);
        assert_eq!(t.last_value_at("/composition/layers/1/clips/1", 10.5).unwrap().value, 1);
        assert!(t.last_value_at("/composition/layers/1/clips/1", 9.0).is_none());
    }

    #[test]
    fn a_value_inside_a_window_is_found_even_when_a_later_one_differs() {
        let mut t = ClipStateTable::default();
        let base = "/composition/layers/1/clips/1";
        t.push_connected(&clip(1, 1), 3, 10.0);
        t.push_connected(&clip(1, 1), 1, 10.1);
        assert!(t.has_value_between(base, 3, 10.0, 10.05));
        assert!(t.has_value_between(base, 1, 10.05, 10.2));
        assert!(!t.has_value_between(base, 3, 10.05, 10.2));
    }

    #[test]
    fn a_running_sibling_is_reported_and_a_silent_one_is_not() {
        let mut t = ClipStateTable::default();
        t.push_connected(&clip(1, 2), 3, 20.0);
        assert!(t.sibling_reached(1, "/composition/layers/1/clips/1", 3, 19.9, 20.1).is_some());
        assert!(t.sibling_reached(1, "/composition/layers/1/clips/2", 3, 19.9, 20.1).is_none());
        assert!(t.sibling_reached(2, "/composition/layers/1/clips/1", 3, 19.9, 20.1).is_none(),
                "another layer is not a replacement");
    }

    #[test]
    fn a_layer_clear_is_kept_as_a_guard() {
        let mut t = ClipStateTable::default();
        assert!(t.push_clear("/composition/layers/1/clear", 30.0));
        assert!(!t.push_clear("/composition/layers/1/clips/2/connect", 30.0));
        assert!(t.cleared_between(1, 29.0, 31.0));
        assert!(!t.cleared_between(2, 29.0, 31.0));
        assert!(!t.cleared_between(1, 31.0, 32.0));
    }

    #[test]
    fn the_buffer_never_grows_past_its_capacity() {
        let mut t = ClipStateTable::new(32, 30.0);
        for i in 0..500 {
            t.push_connected(&clip(1, 1), 3, i as f64 * 0.01);
        }
        assert_eq!(t.len(), 32, "a runaway stream must not grow the history");
        assert_eq!(t.last_value_at("/composition/layers/1/clips/1", 100.0).unwrap().value, 3);
    }

    #[test]
    fn entries_older_than_the_maximum_age_are_dropped() {
        let mut t = ClipStateTable::new(2000, 30.0);
        t.push_connected(&clip(1, 1), 3, 100.0);
        t.push_connected(&clip(1, 2), 3, 140.0);
        t.prune(140.0);
        assert!(t.last_value_at("/composition/layers/1/clips/1", 200.0).is_none(), "39 s old");
        assert!(t.last_value_at("/composition/layers/1/clips/2", 200.0).is_some());
        t.prune(171.0);
        assert!(t.is_empty(), "a quiet app keeps no stale history");
    }

    #[test]
    fn addresses_are_parsed_without_guessing() {
        assert_eq!(parse_clip_path("/composition/layers/12/clips/3"), Some((12, 3)));
        assert_eq!(parse_clip_path("/composition/layers/x/clips/3"), None);
        assert_eq!(parse_clip_path("/composition/layers/1/clips"), None);
        assert_eq!(parse_clip_path("/other"), None);
        assert_eq!(layer_of("/composition/layers/7/clips/1"), Some(7));
    }

    #[test]
    fn an_empty_table_says_so() {
        let t = ClipStateTable::default();
        assert!(!t.has_any_state());
        let mut t = ClipStateTable::default();
        t.push_connected(&clip(1, 1), 1, 0.0);
        assert!(t.has_any_state());
    }
}
