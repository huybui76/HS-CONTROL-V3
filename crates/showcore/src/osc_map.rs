//! Mapping from inbound OSC addresses to transport actions.
//!
//! Safety model, and the reason this module exists separately from the listener:
//! an OSC port is reachable by anything on the network. A show must never be
//! startable or stoppable by an unconfigured packet. Therefore:
//!
//!   * the map starts **empty** — an inbound address does nothing unless bound;
//!   * bindings are explicit and auditable (address → action);
//!   * every accepted action is counted and logged for the diagnostics panel;
//!   * nothing in this module performs I/O; it returns decisions.

use serde::{Deserialize, Serialize};

use crate::osc_in::{OscArgValue, OscEvent};

/// What an inbound OSC address is allowed to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum OscAction {
    Play,
    Pause,
    Stop,
    TogglePlay,
    /// Jump to an absolute frame.
    SeekFrame(u64),
    /// Nudge by seconds (positive or negative), matching the transport keys.
    NudgeSeconds(i64),
}

impl OscAction {
    pub fn label(&self) -> String {
        match self {
            OscAction::Play => "play".into(),
            OscAction::Pause => "pause".into(),
            OscAction::Stop => "stop".into(),
            OscAction::TogglePlay => "toggle".into(),
            OscAction::SeekFrame(f) => format!("seek {f}"),
            OscAction::NudgeSeconds(s) => format!("nudge {s:+}s"),
        }
    }
}

/// When a binding may fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerOn {
    /// Fire on every matching message (default for transport buttons).
    EveryMessage,
    /// Fire only when the first integer argument is non-zero (Resolume-style
    /// `connect` addresses send 1/0).
    FirstArgTruthy,
    /// Fire on the first matching message, then ignore until reset.
    Once,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OscBinding {
    pub address: String,
    pub action: OscAction,
    #[serde(default = "default_trigger")]
    pub trigger: TriggerOn,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_trigger() -> TriggerOn { TriggerOn::EveryMessage }
fn default_true() -> bool { true }

impl OscBinding {
    pub fn new(address: impl Into<String>, action: OscAction) -> Self {
        OscBinding {
            address: address.into(),
            action,
            trigger: TriggerOn::EveryMessage,
            enabled: true,
        }
    }
    pub fn with_trigger(mut self, t: TriggerOn) -> Self { self.trigger = t; self }
}

/// One action the engine should perform, produced by [`OscMap::apply`].
#[derive(Debug, Clone, PartialEq)]
pub struct MappedAction {
    pub action: OscAction,
    pub address: String,
    pub at_secs: f64,
}

/// Result of feeding one event to the map.
#[derive(Debug, Clone, PartialEq)]
pub enum MapResult {
    /// A binding matched and produced an action.
    Fired(MappedAction),
    /// The address matched a binding but the trigger condition did not hold.
    Suppressed { address: String, reason: &'static str },
    /// No binding for this address. The event is still logged by the caller.
    Unmapped,
}

#[derive(Debug, Clone, Default)]
pub struct OscMap {
    bindings: Vec<OscBinding>,
    fired_once: Vec<String>,
    pub matched: u64,
    pub suppressed: u64,
    pub unmapped: u64,
}

impl OscMap {
    /// An empty map. Nothing is controllable until something is bound.
    pub fn new() -> Self { Self::default() }

    pub fn bind(&mut self, b: OscBinding) {
        // One binding per address keeps behaviour predictable; rebinding replaces.
        self.bindings.retain(|x| x.address != b.address);
        self.bindings.push(b);
    }

    pub fn unbind(&mut self, address: &str) {
        self.bindings.retain(|x| x.address != address);
    }

    pub fn bindings(&self) -> &[OscBinding] { &self.bindings }

    pub fn is_empty(&self) -> bool { self.bindings.is_empty() }

    /// Install a conservative default set. Deliberately uses a private prefix so
    /// it cannot collide with a media server's own address space.
    pub fn with_defaults() -> Self {
        let mut m = Self::new();
        m.bind(OscBinding::new("/showcontrol/play", OscAction::Play));
        m.bind(OscBinding::new("/showcontrol/pause", OscAction::Pause));
        m.bind(OscBinding::new("/showcontrol/stop", OscAction::Stop));
        m.bind(OscBinding::new("/showcontrol/toggle", OscAction::TogglePlay));
        m
    }

    pub fn reset_once_flags(&mut self) { self.fired_once.clear(); }

    /// Resolve one inbound event to an action, honouring the trigger rule.
    pub fn apply(&mut self, ev: &OscEvent) -> MapResult {
        let Some(b) = self.bindings.iter().find(|b| b.enabled && b.address == ev.address).cloned() else {
            self.unmapped += 1;
            return MapResult::Unmapped;
        };
        self.matched += 1;

        match b.trigger {
            TriggerOn::EveryMessage => {}
            TriggerOn::FirstArgTruthy => {
                let truthy = match ev.args.first() {
                    Some(OscArgValue::Int(v)) => *v != 0,
                    Some(OscArgValue::Float(v)) => *v != 0.0,
                    Some(OscArgValue::Bool(v)) => *v,
                    _ => false,
                };
                if !truthy {
                    self.suppressed += 1;
                    return MapResult::Suppressed { address: ev.address.clone(), reason: "first argument falsy" };
                }
            }
            TriggerOn::Once => {
                if self.fired_once.iter().any(|a| a == &ev.address) {
                    self.suppressed += 1;
                    return MapResult::Suppressed { address: ev.address.clone(), reason: "once: already fired" };
                }
                self.fired_once.push(ev.address.clone());
            }
        }

        MapResult::Fired(MappedAction {
            action: b.action,
            address: ev.address.clone(),
            at_secs: ev.at_secs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc_in::OscEvent;

    fn ev(addr: &str, args: Vec<OscArgValue>) -> OscEvent {
        OscEvent { address: addr.into(), args, at_secs: 1.0, from: None }
    }

    #[test]
    fn empty_map_maps_nothing() {
        let mut m = OscMap::new();
        assert!(m.is_empty());
        assert_eq!(m.apply(&ev("/showcontrol/play", vec![])), MapResult::Unmapped);
        assert_eq!(m.unmapped, 1);
    }

    #[test]
    fn bound_address_fires_its_action() {
        let mut m = OscMap::new();
        m.bind(OscBinding::new("/showcontrol/play", OscAction::Play));
        match m.apply(&ev("/showcontrol/play", vec![])) {
            MapResult::Fired(a) => assert_eq!(a.action, OscAction::Play),
            other => panic!("expected Fired, got {other:?}"),
        }
    }

    #[test]
    fn unrelated_address_is_not_mapped() {
        let mut m = OscMap::with_defaults();
        assert_eq!(m.apply(&ev("/composition/layers/1/clips/1/connect", vec![])), MapResult::Unmapped);
    }

    #[test]
    fn truthy_trigger_requires_nonzero_first_arg() {
        let mut m = OscMap::new();
        m.bind(OscBinding::new("/c/connect", OscAction::TogglePlay).with_trigger(TriggerOn::FirstArgTruthy));
        assert!(matches!(m.apply(&ev("/c/connect", vec![OscArgValue::Int(0)])), MapResult::Suppressed { .. }));
        assert!(matches!(m.apply(&ev("/c/connect", vec![OscArgValue::Int(1)])), MapResult::Fired(_)));
        assert!(matches!(m.apply(&ev("/c/connect", vec![])), MapResult::Suppressed { .. }),
                "no argument must not fire a truthy trigger");
    }

    #[test]
    fn once_trigger_fires_only_once_until_reset() {
        let mut m = OscMap::new();
        m.bind(OscBinding::new("/advance", OscAction::TogglePlay).with_trigger(TriggerOn::Once));
        assert!(matches!(m.apply(&ev("/advance", vec![])), MapResult::Fired(_)));
        assert!(matches!(m.apply(&ev("/advance", vec![])), MapResult::Suppressed { .. }));
        m.reset_once_flags();
        assert!(matches!(m.apply(&ev("/advance", vec![])), MapResult::Fired(_)));
    }

    #[test]
    fn disabled_binding_never_fires() {
        let mut m = OscMap::new();
        let mut b = OscBinding::new("/x", OscAction::Stop);
        b.enabled = false;
        m.bind(b);
        assert_eq!(m.apply(&ev("/x", vec![])), MapResult::Unmapped);
    }

    #[test]
    fn rebinding_an_address_replaces_the_old_action() {
        let mut m = OscMap::new();
        m.bind(OscBinding::new("/x", OscAction::Play));
        m.bind(OscBinding::new("/x", OscAction::Stop));
        assert_eq!(m.bindings().len(), 1);
        match m.apply(&ev("/x", vec![])) {
            MapResult::Fired(a) => assert_eq!(a.action, OscAction::Stop),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unbind_removes_it() {
        let mut m = OscMap::new();
        m.bind(OscBinding::new("/x", OscAction::Play));
        m.unbind("/x");
        assert!(m.is_empty());
        assert_eq!(m.apply(&ev("/x", vec![])), MapResult::Unmapped);
    }

    #[test]
    fn defaults_use_private_prefix_only() {
        let m = OscMap::with_defaults();
        for b in m.bindings() {
            assert!(b.address.starts_with("/showcontrol/"),
                    "default bindings must not squat a media server's address space: {}", b.address);
        }
    }

    #[test]
    fn bindings_serialise_for_persistence() {
        let mut m = OscMap::new();
        m.bind(OscBinding::new("/showcontrol/play", OscAction::Play));
        m.bind(OscBinding::new("/cue/5", OscAction::SeekFrame(150)));
        let json = serde_json::to_string(m.bindings()).unwrap();
        let back: Vec<OscBinding> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, m.bindings());
    }
}
