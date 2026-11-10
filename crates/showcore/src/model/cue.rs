use serde::{Deserialize, Serialize};

pub type CueId = String;

/// How the cue behaves once triggered.
///
/// The UI labels these Trigger / Piano / Float. `Piano` is the historical name
/// for what the data model calls `hold`; we keep the data name `hold` and the
/// label in the UI layer, matching the reference exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CueMode {
    #[default]
    Trigger,
    Hold,
    Float,
}

impl CueMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            CueMode::Trigger => "trigger",
            CueMode::Hold => "hold",
            CueMode::Float => "float",
        }
    }
    /// The operator-facing label, verified from the reference UI.
    pub fn label(&self) -> &'static str {
        match self {
            CueMode::Trigger => "Trigger",
            CueMode::Hold => "Piano",
            CueMode::Float => "Float",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum Protocol {
    #[default]
    Osc,
    Midi,
}

/// One OSC argument. The reference supports exactly these four types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum OscArg {
    Int(i32),
    Float(f32),
    Str(String),
    Bool(bool),
}

impl Default for OscArg {
    fn default() -> Self {
        OscArg::Int(1)
    }
}

impl OscArg {
    /// OSC type tag characters, in the order rosc expects.
    pub fn type_tag(&self) -> char {
        match self {
            OscArg::Int(_) => 'i',
            OscArg::Float(_) => 'f',
            OscArg::Str(_) => 's',
            OscArg::Bool(_) => 'T', // note: false is encoded as a separate 'F' tag
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CueArgs {
    pub args: Vec<OscArg>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    pub id: CueId,
    pub name: String,
    #[serde(default)]
    pub protocol: Protocol,
    #[serde(default)]
    pub mode: CueMode,
    #[serde(default)]
    pub osc_address: String,
    #[serde(default)]
    pub args: Vec<OscArg>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// How long a hold/float cue keeps its value asserted.
    #[serde(default = "default_duration")]
    pub duration_frames: u64,
    #[serde(default)]
    pub trigger_frame: u64,
    #[serde(default)]
    pub color: String,
}

fn default_true() -> bool { true }
fn default_duration() -> u64 { 90 }

impl Cue {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Cue {
            id: id.into(),
            name: name.into(),
            protocol: Protocol::Osc,
            mode: CueMode::Trigger,
            osc_address: String::new(),
            args: vec![OscArg::Int(1)],
            enabled: true,
            duration_frames: default_duration(),
            trigger_frame: 0,
            color: "#46f0b0".into(),
        }
    }

    pub fn end_frame(&self) -> u64 {
        self.trigger_frame.saturating_add(self.duration_frames)
    }

    /// A cue produces external output only when enabled and it actually targets something.
    pub fn is_emitting(&self) -> bool {
        self.enabled
            && match self.protocol {
                Protocol::Osc => !self.osc_address.trim().is_empty(),
                Protocol::Midi => !self.osc_address.trim().is_empty(),
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_reference() {
        let c = Cue::new("c1", "Cue");
        assert_eq!(c.protocol, Protocol::Osc);
        assert_eq!(c.mode, CueMode::Trigger);
        assert_eq!(c.duration_frames, 90);
        assert!(c.enabled);
        assert_eq!(c.args, vec![OscArg::Int(1)]);
        assert_eq!(c.color, "#46f0b0");
    }

    #[test]
    fn mode_labels_match_reference_ui() {
        assert_eq!(CueMode::Trigger.label(), "Trigger");
        assert_eq!(CueMode::Hold.label(), "Piano");
        assert_eq!(CueMode::Float.label(), "Float");
    }

    #[test]
    fn mode_serialises_lowercase() {
        assert_eq!(serde_json::to_string(&CueMode::Hold).unwrap(), "\"hold\"");
        let m: CueMode = serde_json::from_str("\"hold\"").unwrap();
        assert_eq!(m, CueMode::Hold);
    }

    #[test]
    fn empty_address_does_not_emit() {
        let mut c = Cue::new("c", "n");
        assert!(!c.is_emitting());
        c.osc_address = "/a".into();
        assert!(c.is_emitting());
        c.enabled = false;
        assert!(!c.is_emitting());
    }

    #[test]
    fn osc_args_roundtrip_all_four_types() {
        let args = vec![OscArg::Int(-5), OscArg::Float(1.5), OscArg::Str("x".into()), OscArg::Bool(true)];
        let j = serde_json::to_string(&args).unwrap();
        let back: Vec<OscArg> = serde_json::from_str(&j).unwrap();
        assert_eq!(args, back);
    }

    #[test]
    fn cue_end_frame() {
        let mut c = Cue::new("c", "n");
        c.trigger_frame = 100;
        c.duration_frames = 90;
        assert_eq!(c.end_frame(), 190);
    }
}
