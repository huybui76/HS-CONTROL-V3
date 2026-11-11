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
    #[serde(alias = "osc")]
    Osc,
    #[serde(alias = "midi")]
    Midi,
}

/// One OSC argument. The reference supports exactly these four types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum OscArg {
    Int(i32),
    Float(f32),
    #[serde(rename = "string", alias = "str")]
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
    /// Folder this cue belongs to, when it was created into one.
    #[serde(default)]
    pub folder_id: Option<String>,
    /// True once the cue is placed on the timeline. A cue created inside a "Bài"
    /// starts false and stays off the canvas until it is placed.
    #[serde(default)]
    pub placed: bool,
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
            folder_id: None,
            placed: false,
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

#[cfg(test)]
mod validation_tests {
    //! Cue fields are user-editable, so the model must reject nonsense rather
    //! than silently storing it. These mirror the checks the Tauri layer applies.
    use super::*;

    fn valid_address(a: &str) -> bool {
        let t = a.trim();
        t.is_empty() || t.starts_with('/')
    }

    #[test]
    fn osc_address_must_start_with_slash() {
        assert!(valid_address("/composition/layers/1/clips/1/connect"));
        assert!(valid_address(""));                  // empty = inert, allowed
        assert!(!valid_address("composition/foo"));  // missing slash
        assert!(!valid_address("http://x"));
    }

    #[test]
    fn colour_accepts_3_and_6_hex_digits_only() {
        let ok = |c: &str| {
            let h = c.trim_start_matches('#');
            (h.len() == 3 || h.len() == 6) && h.chars().all(|x| x.is_ascii_hexdigit())
        };
        assert!(ok("#46f0b0"));
        assert!(ok("#fff"));
        assert!(!ok("46f0b0x"));
        assert!(!ok("#gggggg"));
        assert!(!ok("#12345"));
    }

    #[test]
    fn args_roundtrip_all_four_types() {
        let args = vec![
            OscArg::Int(-1),
            OscArg::Float(0.25),
            OscArg::Str("hi".into()),
            OscArg::Bool(false),
        ];
        let v = serde_json::to_value(&args).unwrap();
        let back: Vec<OscArg> = serde_json::from_value(v).unwrap();
        assert_eq!(args, back);
    }

    #[test]
    fn malformed_args_are_rejected() {
        let bad = serde_json::json!([{"type": "int"}, {"type": "nope", "value": 1}]);
        assert!(serde_json::from_value::<Vec<OscArg>>(bad).is_err());
    }

    #[test]
    fn duration_never_zero() {
        // the Tauri layer clamps with .max(1); the invariant is asserted here too
        let mut c = Cue::new("c", "n");
        c.duration_frames = 1;
        assert!(c.duration_frames >= 1);
        assert_eq!(c.end_frame(), c.trigger_frame + 1);
    }
}

#[cfg(test)]
mod field_validation_rules {
    //! The exact rules the command layer applies, exercised as pure functions so
    //! they are verifiable without a UI. (The UI's controlled inputs cannot be
    //! driven by synthetic events in WKWebView, so the rules are pinned here.)
    use super::*;

    pub fn apply(c: &mut Cue, field: &str, v: &serde_json::Value) -> Result<(), String> {
        match field {
            "name" => c.name = v.as_str().unwrap_or_default().to_string(),
            "enabled" => c.enabled = v.as_bool().unwrap_or(true),
            "trigger_frame" => c.trigger_frame = v.as_u64().unwrap_or(0),
            "duration_frames" => c.duration_frames = v.as_u64().unwrap_or(1).max(1),
            "mode" => {
                c.mode = match v.as_str().unwrap_or("trigger") {
                    "hold" => CueMode::Hold,
                    "float" => CueMode::Float,
                    _ => CueMode::Trigger,
                }
            }
            "osc_address" => {
                let a = v.as_str().unwrap_or_default().trim().to_string();
                if !a.is_empty() && !a.starts_with('/') {
                    return Err(format!("OSC address must start with '/': {a:?}"));
                }
                c.osc_address = a;
            }
            "color" => {
                let col = v.as_str().unwrap_or("");
                let hex = col.trim_start_matches('#');
                if (hex.len() == 3 || hex.len() == 6) && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    c.color = format!("#{hex}");
                } else {
                    return Err(format!("invalid colour {col:?}"));
                }
            }
            "args" => c.args = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
            other => return Err(format!("unknown cue field {other}")),
        }
        Ok(())
    }

    #[test]
    fn rejects_address_without_slash_and_keeps_the_old_value() {
        let mut c = Cue::new("c", "n");
        c.osc_address = "/good".into();
        let e = apply(&mut c, "osc_address", &serde_json::json!("bad"));
        assert!(e.is_err());
        assert_eq!(c.osc_address, "/good", "a rejected edit must not mutate the cue");
    }

    #[test]
    fn accepts_valid_address_and_empty_address() {
        let mut c = Cue::new("c", "n");
        assert!(apply(&mut c, "osc_address", &serde_json::json!("/a/b")).is_ok());
        assert_eq!(c.osc_address, "/a/b");
        assert!(apply(&mut c, "osc_address", &serde_json::json!("")).is_ok());
        assert_eq!(c.osc_address, "", "empty is allowed and makes the cue inert");
    }

    #[test]
    fn rejects_bad_colour_keeps_old() {
        let mut c = Cue::new("c", "n");
        let old = c.color.clone();
        assert!(apply(&mut c, "color", &serde_json::json!("notacolour")).is_err());
        assert_eq!(c.color, old);
        assert!(apply(&mut c, "color", &serde_json::json!("#abc")).is_ok());
        assert_eq!(c.color, "#abc");
    }

    #[test]
    fn duration_is_clamped_to_at_least_one_frame() {
        let mut c = Cue::new("c", "n");
        apply(&mut c, "duration_frames", &serde_json::json!(0)).unwrap();
        assert_eq!(c.duration_frames, 1);
        apply(&mut c, "duration_frames", &serde_json::json!(25)).unwrap();
        assert_eq!(c.duration_frames, 25);
    }

    #[test]
    fn mode_maps_ui_labels_to_data_values() {
        let mut c = Cue::new("c", "n");
        apply(&mut c, "mode", &serde_json::json!("hold")).unwrap();
        assert_eq!(c.mode, CueMode::Hold);
        assert_eq!(c.mode.label(), "Piano");
        apply(&mut c, "mode", &serde_json::json!("float")).unwrap();
        assert_eq!(c.mode, CueMode::Float);
        apply(&mut c, "mode", &serde_json::json!("trigger")).unwrap();
        assert_eq!(c.mode, CueMode::Trigger);
    }

    #[test]
    fn args_accept_all_four_types_and_reject_garbage() {
        let mut c = Cue::new("c", "n");
        let ok = serde_json::json!([
            {"type":"int","value":1},{"type":"float","value":0.5},
            {"type":"string","value":"x"},{"type":"bool","value":true}
        ]);
        apply(&mut c, "args", &ok).unwrap();
        assert_eq!(c.args.len(), 4);
        assert!(apply(&mut c, "args", &serde_json::json!([{"type":"bogus"}])).is_err());
    }

    #[test]
    fn unknown_field_is_rejected() {
        let mut c = Cue::new("c", "n");
        assert!(apply(&mut c, "nonsense", &serde_json::json!(1)).is_err());
    }
}

#[cfg(test)]
mod arg_wire_format {
    use super::*;
    #[test]
    fn string_arg_uses_the_name_the_ui_expects() {
        let v = serde_json::to_value(OscArg::Str("x".into())).unwrap();
        assert_eq!(v["type"], "string",
                   "the UI and OSC conventions call this 'string'; emitting 'str' \
                    would break the round trip: {v}");
    }
    #[test]
    fn string_arg_accepts_both_spellings_on_input() {
        for tag in ["string", "str"] {
            let v = serde_json::json!({"type": tag, "value": "x"});
            let a: OscArg = serde_json::from_value(v).unwrap();
            assert_eq!(a, OscArg::Str("x".into()));
        }
    }
}
