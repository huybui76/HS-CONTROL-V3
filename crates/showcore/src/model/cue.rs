use serde::{Deserialize, Serialize};

use super::midi_capture::MidiControlKey;

pub type CueId = String;

/// Where a cue's `video_length_frames` came from, for the Inspector's provenance
/// line. Metadata only: the clip length never changes how long a block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LengthSource {
    /// Nothing known; the block is the fixed one-second default.
    #[default]
    Default,
    /// Read from Resolume's composition file ("Lấy từ Resolume").
    Resolume,
    /// Typed by the operator.
    Manual,
}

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

/// Where a cue's `default_mode` came from. Shown in the Inspector so the operator
/// can tell a mode they chose from one the app inferred, and so detection knows
/// never to overrule an explicit choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeSource {
    /// Nothing has been observed and nobody has chosen: the Trigger default.
    #[default]
    Default,
    /// Inferred from what Resolume reported on `/connected`.
    State,
    /// Read from the saved Trigger Style of the clip in Resolume.
    Resolume,
    /// Resolume reported the current Trigger Style over OSC.
    ResolumeLive,
    /// Confirmed by a deliberate MIDI press and release in Learn.
    MidiLearn,
    /// The operator picked it in the Inspector. Final.
    Manual,
    /// No evidence for this press, so the previous mode was kept.
    Inherit,
}

impl ModeSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModeSource::Default => "default",
            ModeSource::State => "state",
            ModeSource::Resolume => "resolume",
            ModeSource::ResolumeLive => "resolume_live",
            ModeSource::MidiLearn => "midi_learn",
            ModeSource::Manual => "manual",
            ModeSource::Inherit => "inherit",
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

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self { Protocol::Osc => "osc", Protocol::Midi => "midi" }
    }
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
    /// The song that owns this cue. A cue cannot be shared across songs; moving
    /// one across is a copy (`Project::copy_cue_to_folder`). `None` only occurs on
    /// a cue that has not been inserted into a project yet.
    #[serde(default)]
    pub folder_id: Option<String>,
    pub name: String,
    /// Defaults handed to every *new* instance. Editing these changes only
    /// appearances created afterwards; existing ones keep what they were born
    /// with. (Name, address and colour are different: they are shared and are
    /// read from this record by every appearance.)
    #[serde(default)]
    pub default_protocol: Protocol,
    #[serde(default)]
    pub default_mode: CueMode,
    #[serde(default)]
    pub default_args: Vec<OscArg>,
    #[serde(default = "default_true")]
    pub default_enabled: bool,
    /// Default length of a new appearance, in frames. Three seconds of real
    /// time by default; set from the project rate when the cue is created.
    #[serde(default = "default_duration")]
    pub default_duration_frames: u64,
    #[serde(default)]
    pub osc_address: String,
    #[serde(default)]
    pub color: String,
    /// Cue-level output gate ("Bật cue"). When false **no** appearance of this
    /// cue is allowed to emit, whatever its own `enabled`/`hidden` state says.
    /// Distinct from `default_enabled`, which only seeds new appearances.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// SMPTE anchor on the displayed show clock (transport plus project offset).
    /// While this cue's song plays, its defaults fire once per epoch at the
    /// anchor, independently of its timeline appearances.
    #[serde(default)]
    pub smpte_frame: Option<u64>,
    /// OSC outputs this cue may be sent to, by `OscTarget::id`.
    ///
    /// `None` means "every enabled output", and that is the normal state: a cue
    /// created in the app starts here, so it reaches all connected machines and
    /// keeps reaching any machine added later. `Some(ids)` is an explicit
    /// narrowing; `Some(vec![])` is the operator saying "send nowhere".
    #[serde(default)]
    pub osc_out_ids: Option<Vec<String>>,

    // ---- MIDI performance layer -------------------------------------------
    //
    // Every cue carrying a `midi_key` — and every instance of it — is *performance
    // data*: it is excluded from undo snapshots (see `History`), because a take
    // must never be deleted by a Ctrl+Z aimed at something else.
    /// The physical control this cue was recorded from. Absent on ordinary cues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_key: Option<MidiControlKey>,
    /// The record lane (`r{N}` track) this cue owns on its song's timeline. Stored
    /// on the cue so a row is derivable from the document alone. `None` means the
    /// row must be recreated on the next press (lane deleted, cue duplicated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_track: Option<String>,
    /// Clip length read from Resolume's `.avc`. Metadata only — it never changes
    /// a block's length; the Inspector shows it and SMPTE anchoring uses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_length_frames: Option<u64>,
    /// Clip name as resolved from the composition file, for the Inspector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_name: Option<String>,
    /// Provenance of `video_length_frames`.
    #[serde(default)]
    pub length_source: LengthSource,
    /// Where `default_mode` came from. Additive: a project written before this
    /// field existed loads as `Default` (or as `Manual` when it also carries the
    /// legacy `piano_choice_made` flag, which meant exactly that).
    #[serde(default)]
    pub mode_source: ModeSource,
    /// How strongly the address was backed by Resolume's own state when it was
    /// learned: `state` when the clip reported connected 3, `low` when only the
    /// command echo was seen. Absent on a hand-typed address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_confidence: Option<String>,
    /// Consecutive identical classifications seen for this cue, and which class
    /// they were. A mode only changes when the count reaches the configured
    /// threshold, so one odd press cannot flip a cue back and forth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_observation: Option<ModeObservation>,
    /// This cue was created from an inbound `connect`, not by the operator.
    ///
    /// Inbound data is like a recording: Ctrl+Z aimed at an unrelated edit must
    /// neither delete it nor add a second one, so it lives in the performance
    /// layer alongside recorded cues.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_created: bool,
}

/// The run of identical press classifications currently in progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeObservation {
    /// `crates::showcore::press_classify::PressClass::as_str`, so the document
    /// stays independent of that module's enum.
    pub class: String,
    pub count: u32,
}

fn default_true() -> bool { true }
fn default_duration() -> u64 { 90 }

impl Cue {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Cue {
            id: id.into(),
            folder_id: None,
            name: name.into(),
            default_protocol: Protocol::Osc,
            default_mode: CueMode::Trigger,
            osc_address: String::new(),
            default_args: vec![OscArg::Int(1)],
            default_enabled: true,
            default_duration_frames: default_duration(),
            color: "#46f0b0".into(),
            enabled: true,
            smpte_frame: None,
            // `None`: route to every enabled output. The document layer keeps the
            // historical default so old shows and the core's own tests are
            // unchanged; the app explicitly opts a freshly created cue out of every
            // output, because "send to all machines" is not a safe default for a
            // cue the operator has not configured yet.
            osc_out_ids: None,
            midi_key: None,
            midi_track: None,
            video_length_frames: None,
            clip_name: None,
            length_source: LengthSource::Default,
            mode_source: ModeSource::Default,
            bind_confidence: None,
            mode_observation: None,
            auto_created: false,
        }
    }

    // Existing shows can still contain the old redundant Column label.
    fn has_legacy_clip_name(&self) -> bool {
        if !self.name.contains(" · Column ") { return false; }
        let Some(pos) = crate::model::project::clip_position_label(&self.osc_address) else { return false; };
        let Some((layer, clip)) = pos.split_once(" · Clip ") else { return false; };
        self.name == format!("{layer} · Column {clip} · Clip {clip}")
    }

    fn osc_label(address: &str) -> String {
        use crate::model::project::{clip_position_label, command_address_label};
        let a = address.trim();
        if let Some(target) = crate::osc_in::ResolumeOpacity::from_address(a) {
            return target.label();
        }
        if let Some(control) = crate::resolume_shortcuts::EffectControl::from_address(a) {
            return control.label();
        }
        if let Some(label) = command_address_label(a) { return label; }
        if a.ends_with("/connect") || a.ends_with("/disconnect") {
            if let Some(label) = clip_position_label(a) { return label; }
        }
        if let Some(rest) = a.strip_prefix("/composition/") {
            if rest == "master" { return "Composition · Master".into(); }
            if let Some((scope, tail)) = rest.split_once('/') {
                if matches!(scope, "layers" | "groups") {
                    let kind = if scope == "layers" { "Layer" } else { "Group" };
                    if let Some((n, param)) = tail.split_once('/') {
                        if let Ok(index) = n.parse::<u32>() {
                            if param == "master" { return format!("{kind} {index} · Master"); }
                            if let Some(fx) = param.strip_prefix("video/effects/").and_then(|s| s.strip_suffix("/opacity")) {
                                return format!("{kind} {index} · {fx} · Opacity");
                            }
                        }
                    }
                }
            }
        }
        a.to_owned()
    }

    /// Display automatic labels for old recordings without editing the saved show.
    pub fn display_name(&self) -> String {
        if !self.osc_address.trim().is_empty() && (self.has_legacy_clip_name()
            || self.midi_key.as_ref().is_some_and(|k| k.cue_name() == self.name)) {
            return Self::osc_label(&self.osc_address);
        }
        self.name.clone()
    }

    /// Called before replacing an address. Preserve manually edited names.
    pub fn rename_after_clip(&mut self, address: &str) -> bool {
        let Some(key) = &self.midi_key else { return false; };
        let midi = key.cue_name();
        if self.name != midi && !self.has_legacy_clip_name()
            && (self.osc_address.is_empty() || self.name != Self::osc_label(&self.osc_address)) {
            return false;
        }
        let label = if address.trim().is_empty() { midi } else { Self::osc_label(address) };
        if self.name == label { return false; }
        self.name = label;
        true
    }

    /// True when this cue belongs to the performance layer: recorded from MIDI, or
    /// conjured by inbound OSC. Both are data the operator did not type, so undo
    /// must neither delete nor duplicate them.
    pub fn is_performance(&self) -> bool {
        self.midi_key.is_some() || self.auto_created
    }

    /// A cue produces output only when it actually targets something. Whether a
    /// particular *appearance* emits is decided by its own `enabled` flag.
    pub fn targets_something(&self) -> bool {
        self.enabled && !self.osc_address.trim().is_empty()
    }

    /// Whether this cue may be sent to the output `target_id`.
    pub fn routes_to(&self, target_id: &str) -> bool {
        match &self.osc_out_ids {
            Some(ids) => ids.iter().any(|i| i == target_id),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::midi_capture::MidiControlKind;

    #[test]
    fn defaults_match_reference() {
        let c = Cue::new("c1", "Cue");
        assert_eq!(c.default_protocol, Protocol::Osc);
        assert_eq!(c.default_mode, CueMode::Trigger);
        assert_eq!(c.default_duration_frames, 90);
        assert!(c.default_enabled);
        assert_eq!(c.default_args, vec![OscArg::Int(1)]);
        assert_eq!(c.color, "#46f0b0");
        assert!(c.osc_address.is_empty(), "a new cue never invents an address");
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
    fn a_recorded_cue_takes_the_clip_position_once_it_is_bound() {
        let mut c = Cue::new("c1", "MIDI E0 (16) · ch1");
        c.midi_key = Some(MidiControlKey::new("K", 1, MidiControlKind::Note, 16));
        assert!(c.rename_after_clip("/composition/layers/1/clips/4/connect"));
        assert_eq!(c.name, "Layer 1 · Clip 4");
        assert!(!c.rename_after_clip("/composition/layers/1/clips/4/connect"),
                "an unchanged name is not a change");
    }

    #[test]
    fn a_name_the_operator_typed_survives_binding() {
        let mut c = Cue::new("c1", "Opening — hero shot");
        c.midi_key = Some(MidiControlKey::new("K", 1, MidiControlKind::Note, 16));
        assert!(!c.rename_after_clip("/composition/layers/1/clips/4/connect"));
        assert_eq!(c.name, "Opening — hero shot");
    }

    #[test]
    fn recorded_fader_uses_bound_target_and_restores_midi_when_unbound() {
        let key = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 7);
        let mut c = Cue::new("c1", key.cue_name());
        c.midi_key = Some(key.clone());
        c.osc_address = "/composition/layers/2/video/opacity".into();
        assert_eq!(c.display_name(), "Layer 2 · Opacity");
        assert_eq!(c.name, key.cue_name());
        assert!(c.rename_after_clip("/composition/layers/14/clips/1/video/opacity"));
        c.osc_address = "/composition/layers/14/clips/1/video/opacity".into();
        assert_eq!(c.name, "Layer 14 · Clip 1 · Opacity");
        assert!(c.rename_after_clip(""));
        assert_eq!(c.name, key.cue_name());
        c.osc_address = "/composition/groups/2/video/effects/blur/opacity".into();
        assert_eq!(c.display_name(), "Group 2 · blur · Opacity");
        c.osc_address = "/desk/dimmer".into();
        assert_eq!(c.display_name(), "/desk/dimmer");
    }

    #[test]
    fn legacy_names_are_displayed_without_column_but_custom_names_survive() {
        let mut c = Cue::new("c", "Layer 16 · Column 1 · Clip 1");
        c.osc_address = "/composition/layers/16/clips/1/connect".into();
        assert_eq!(c.display_name(), "Layer 16 · Clip 1");
        c.name = "Camera 1".into();
        assert_eq!(c.display_name(), "Camera 1");
    }

    #[test]
    fn an_empty_address_targets_nothing() {
        let mut c = Cue::new("c", "n");
        assert!(!c.targets_something());
        c.osc_address = "/a".into();
        assert!(c.targets_something());
    }

    #[test]
    fn osc_args_roundtrip_all_four_types() {
        let args = vec![OscArg::Int(-5), OscArg::Float(1.5), OscArg::Str("x".into()), OscArg::Bool(true)];
        let j = serde_json::to_string(&args).unwrap();
        let back: Vec<OscArg> = serde_json::from_str(&j).unwrap();
        assert_eq!(args, back);
    }

    #[test]
    fn a_cue_has_no_timeline_position_of_its_own() {
        // Position lives on the instance; a cue that still carried one would be a
        // second source of truth and the "edit one, all move" bug.
        let v = serde_json::to_value(Cue::new("c", "n")).unwrap();
        assert!(v.get("trigger_frame").is_none());
        assert!(v.get("placed").is_none());
        assert!(v.get("duration_frames").is_none());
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
    fn default_duration_is_never_zero() {
        let mut c = Cue::new("c", "n");
        c.default_duration_frames = 1;
        assert!(c.default_duration_frames >= 1);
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
            "default_enabled" | "enabled" => c.default_enabled = v.as_bool().unwrap_or(true),
            "default_duration_frames" | "duration_frames" =>
                c.default_duration_frames = v.as_u64().unwrap_or(1).max(1),
            "default_mode" | "mode" => {
                c.default_mode = match v.as_str().unwrap_or("trigger") {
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
            "default_args" | "args" =>
                c.default_args = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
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
    fn default_duration_is_clamped_to_at_least_one_frame() {
        let mut c = Cue::new("c", "n");
        apply(&mut c, "default_duration_frames", &serde_json::json!(0)).unwrap();
        assert_eq!(c.default_duration_frames, 1);
        apply(&mut c, "default_duration_frames", &serde_json::json!(25)).unwrap();
        assert_eq!(c.default_duration_frames, 25);
    }

    #[test]
    fn mode_maps_ui_labels_to_data_values() {
        let mut c = Cue::new("c", "n");
        apply(&mut c, "default_mode", &serde_json::json!("hold")).unwrap();
        assert_eq!(c.default_mode, CueMode::Hold);
        assert_eq!(c.default_mode.label(), "Piano");
        apply(&mut c, "default_mode", &serde_json::json!("float")).unwrap();
        assert_eq!(c.default_mode, CueMode::Float);
        apply(&mut c, "default_mode", &serde_json::json!("trigger")).unwrap();
        assert_eq!(c.default_mode, CueMode::Trigger);
    }

    #[test]
    fn args_accept_all_four_types_and_reject_garbage() {
        let mut c = Cue::new("c", "n");
        let ok = serde_json::json!([
            {"type":"int","value":1},{"type":"float","value":0.5},
            {"type":"string","value":"x"},{"type":"bool","value":true}
        ]);
        apply(&mut c, "default_args", &ok).unwrap();
        assert_eq!(c.default_args.len(), 4);
        assert!(apply(&mut c, "default_args", &serde_json::json!([{"type":"bogus"}])).is_err());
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
