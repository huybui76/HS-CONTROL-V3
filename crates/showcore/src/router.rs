//! Output router — the single choke point for every external side effect.
//!
//! SAFE mode drops all outbound traffic and records *why*, so the operator can
//! see exactly what would have been sent. LIVE mode forwards. Nothing else in
//! the engine is allowed to talk to a device directly.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputMode {
    /// No external output. The default, always.
    Safe,
    /// Real output to devices/network.
    Live,
}

impl Default for OutputMode {
    fn default() -> Self {
        OutputMode::Safe
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Osc { host: String, port: u16 },
    Midi { port: String, channel: u8 },
    Audio { device: String },
    Timecode { device: String },
}

/// A decision about one intended output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    /// Forward this to the real transport.
    Forward,
    /// Dropped because the router is in SAFE mode.
    DroppedSafe,
    /// Dropped because the specific destination is disabled.
    DroppedDestinationDisabled,
}

#[derive(Debug, Clone, Default)]
pub struct RouterStats {
    pub forwarded: u64,
    pub dropped_safe: u64,
    pub dropped_disabled: u64,
}

pub struct OutputRouter {
    mode: OutputMode,
    enabled: Vec<String>,
    stats: RouterStats,
}

impl OutputRouter {
    /// Always starts SAFE. There is deliberately no constructor that starts LIVE.
    pub fn new() -> Self {
        OutputRouter { mode: OutputMode::Safe, enabled: Vec::new(), stats: RouterStats::default() }
    }

    pub fn mode(&self) -> OutputMode {
        self.mode
    }

    /// Switching to LIVE is an explicit, auditable act.
    pub fn set_mode(&mut self, mode: OutputMode) {
        self.mode = mode;
    }

    pub fn enable_destination(&mut self, key: impl Into<String>) {
        let k = key.into();
        if !self.enabled.contains(&k) {
            self.enabled.push(k);
        }
    }

    pub fn disable_destination(&mut self, key: &str) {
        self.enabled.retain(|k| k != key);
    }

    pub fn destination_key(d: &Destination) -> String {
        match d {
            Destination::Osc { host, port } => format!("osc:{host}:{port}"),
            Destination::Midi { port, channel } => format!("midi:{port}:{channel}"),
            Destination::Audio { device } => format!("audio:{device}"),
            Destination::Timecode { device } => format!("tc:{device}"),
        }
    }

    /// Decide whether one output may proceed. Never performs I/O itself.
    pub fn route(&mut self, dest: &Destination) -> RouteDecision {
        if self.mode == OutputMode::Safe {
            self.stats.dropped_safe += 1;
            return RouteDecision::DroppedSafe;
        }
        let key = Self::destination_key(dest);
        if !self.enabled.contains(&key) {
            self.stats.dropped_disabled += 1;
            return RouteDecision::DroppedDestinationDisabled;
        }
        self.stats.forwarded += 1;
        RouteDecision::Forward
    }

    pub fn stats(&self) -> &RouterStats {
        &self.stats
    }
}

impl Default for OutputRouter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn osc() -> Destination {
        Destination::Osc { host: "127.0.0.1".into(), port: 7001 }
    }

    #[test]
    fn defaults_to_safe() {
        let r = OutputRouter::new();
        assert_eq!(r.mode(), OutputMode::Safe);
    }

    #[test]
    fn safe_mode_drops_everything_even_when_enabled() {
        let mut r = OutputRouter::new();
        r.enable_destination(OutputRouter::destination_key(&osc()));
        assert_eq!(r.route(&osc()), RouteDecision::DroppedSafe);
        assert_eq!(r.stats().forwarded, 0);
        assert_eq!(r.stats().dropped_safe, 1);
    }

    #[test]
    fn live_requires_explicit_destination_enable() {
        let mut r = OutputRouter::new();
        r.set_mode(OutputMode::Live);
        assert_eq!(r.route(&osc()), RouteDecision::DroppedDestinationDisabled);
        r.enable_destination(OutputRouter::destination_key(&osc()));
        assert_eq!(r.route(&osc()), RouteDecision::Forward);
        assert_eq!(r.stats().forwarded, 1);
    }

    #[test]
    fn disabling_restores_drop() {
        let mut r = OutputRouter::new();
        r.set_mode(OutputMode::Live);
        let k = OutputRouter::destination_key(&osc());
        r.enable_destination(&k);
        assert_eq!(r.route(&osc()), RouteDecision::Forward);
        r.disable_destination(&k);
        assert_eq!(r.route(&osc()), RouteDecision::DroppedDestinationDisabled);
    }

    #[test]
    fn destination_keys_are_distinct() {
        let a = OutputRouter::destination_key(&Destination::Osc { host: "h".into(), port: 1 });
        let b = OutputRouter::destination_key(&Destination::Osc { host: "h".into(), port: 2 });
        let c = OutputRouter::destination_key(&Destination::Midi { port: "h".into(), channel: 1 });
        assert_ne!(a, b);
        assert_ne!(a, c);
    }
}
