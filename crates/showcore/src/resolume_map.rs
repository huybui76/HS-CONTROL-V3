//! Resolume composition map: the saved deck and its clip metadata from `.avc` XML.
//!
//! Resolume does **not** publish clip length over OSC, and the operator does not
//! run its web server. What it does write, on every save, is the composition file
//! itself: an XML document whose `Clip` elements carry `layerIndex`,
//! `columnIndex`, a `Name` param and a `DurationSource defaultDuration`. Reading
//! that file is how the reference fills in "6.999 s" and "Layer 1 · Clip 2"
//! without any network dependency.
//!
//! Everything here is a value, never a panic: a missing directory, an unreadable
//! file, malformed XML and an oversized file are all reported in
//! [`CompositionMap::error`] so the Inspector can fall back to manual entry.

use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerStyle {
    Normal,
    Piano,
    Toggle,
}

impl TriggerStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "1" | "Normal" => Some(Self::Normal),
            "2" | "Piano" => Some(Self::Piano),
            "3" | "Toggle" => Some(Self::Toggle),
            _ => None,
        }
    }

    pub fn cue_mode(self) -> crate::CueMode {
        match self {
            Self::Normal | Self::Toggle => crate::CueMode::Trigger,
            Self::Piano => crate::CueMode::Hold,
        }
    }
}

/// One clip, keyed by the layer and column Resolume's OSC address uses.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolumeClip {
    /// Zero-based, as stored in the file (`layerIndex`). OSC addresses are
    /// one-based, so [`clip_for_address`] adds one when comparing.
    pub layer: u16,
    /// Zero-based `columnIndex`.
    pub column: u16,
    pub name: String,
    pub duration_secs: f64,
    /// Source file path, when the clip has one. Informational only.
    pub file: Option<String>,
    pub trigger_style: Option<TriggerStyle>,
    pub unique_id: Option<u64>,
    /// Clip video opacity is driven by Arena’s timeline.
    pub timeline_opacity: bool,
}

/// The whole composition, plus why it is empty when it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompositionMap {
    pub file: Option<PathBuf>,
    pub settings_root: Option<PathBuf>,
    pub midi_preset: Option<String>,
    pub clips: Vec<ResolumeClip>,
    pub error: Option<String>,
    source_modified: Option<std::time::SystemTime>,
}

/// Environment override, mirroring the reference's `TC404_RESOLUME_DIR`.
pub const DIR_ENV: &str = "TC404_RESOLUME_DIR";

/// A composition file bigger than this is refused rather than read: Resolume
/// compositions with many clips grow, and a multi-hundred-megabyte parse would
/// stall the tick thread it runs on.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Parse `.avc` XML into clips. Errors are strings: a malformed document must not
/// take the app down.
pub fn parse_avc(xml: &str) -> Result<Vec<ResolumeClip>, String> {
    Ok(parse_composition(xml)?.clips)
}

pub(crate) fn xml_attr(element: &BytesStart<'_>, key: &str) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attr| attr.key.local_name().as_ref() == key)
        .and_then(|attr| {
            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
        })
        .map(|value| value.into_owned())
}

fn parse_composition(xml: &str) -> Result<CompositionMap, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut map = CompositionMap::default();
    let mut depth = 0usize;
    let mut path = Vec::new();
    let mut active_deck = 0u16;
    let mut next_deck = 0u16;
    let mut deck = None;
    let mut composition_style = Some(TriggerStyle::Normal);
    let mut inherited = Vec::new();
    let mut open: Option<(usize, ResolumeClip, bool)> = None;

    loop {
        let event = reader.read_event().map_err(|e| format!("xml: {e}"))?;
        match event {
            Event::Eof => break,
            Event::Start(ref ev) | Event::Empty(ref ev) => {
                let name = ev.local_name();
                match name.as_ref() {
                    "Composition" if depth == 0 => {
                        active_deck = xml_attr(ev, "currentDeckIndex")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                    }
                    "Deck" if depth == 1 => {
                        if matches!(event, Event::Start(_)) {
                            deck = Some(
                                xml_attr(ev, "deckIndex")
                                    .and_then(|v| v.parse().ok())
                                    .unwrap_or(next_deck),
                            );
                        }
                        next_deck = next_deck.saturating_add(1);
                    }
                    "Clip"
                        if open.is_none()
                            && deck.is_none_or(|index| index == active_deck)
                            && matches!(event, Event::Start(_)) =>
                    {
                        if let (Some(layer), Some(column)) = (
                            xml_attr(ev, "layerIndex").and_then(|v| v.parse().ok()),
                            xml_attr(ev, "columnIndex").and_then(|v| v.parse().ok()),
                        ) {
                            open = Some((
                                depth,
                                ResolumeClip {
                                    layer,
                                    column,
                                    name: String::new(),
                                    duration_secs: 0.0,
                                    file: None,
                                    trigger_style: None,
                                    timeline_opacity: false,
                                    unique_id: xml_attr(ev, "uniqueId")
                                        .and_then(|v| v.parse().ok()),
                                },
                                true,
                            ));
                        }
                    }
                    "Param" | "ParamChoice" if path.last() == Some(&"Params") => {
                        let param = xml_attr(ev, "name").unwrap_or_default();
                        let value = xml_attr(ev, "value").unwrap_or_default();
                        let style = matches!(
                            param.as_str(),
                            "Clip Trigger Style"
                                | "Trigger Style"
                                | "ClipTriggerStyle"
                                | "cliptriggerstyle"
                        );
                        if let Some((clip_depth, clip, inherits)) = &mut open {
                            if depth == *clip_depth + 2 {
                                if param == "Name" {
                                    clip.name = value;
                                } else if style {
                                    *inherits = value == "0";
                                    clip.trigger_style = TriggerStyle::parse(&value);
                                }
                            }
                        } else if depth == 2 && deck.is_none() {
                            if style {
                                composition_style = TriggerStyle::parse(&value);
                            } else if param == "MidiShortcutPreset" && !value.is_empty() {
                                map.midi_preset = Some(value);
                            }
                        }
                    }
                    "PhaseSourceTimeline" => {
                        if let Some((start, clip, _)) = &mut open {
                            if path[*start + 1..] == ["VideoTrack", "Params", "Opacity"] {
                                clip.timeline_opacity = true;
                            }
                        }
                    }
                    "VideoFile" => {
                        if let Some((_, clip, _)) = &mut open {
                            clip.file = xml_attr(ev, "value").filter(|value| !value.is_empty());
                        }
                    }
                    "DurationSource" => {
                        if let Some((_, clip, _)) = &mut open {
                            clip.duration_secs = xml_attr(ev, "defaultDuration")
                                .map_or(0.0, |value| parse_duration(&value));
                        }
                    }
                    _ => {}
                }
                if matches!(event, Event::Start(_)) {
                    path.push(match name.as_ref() {
                        "VideoTrack" => "VideoTrack",
                        "Params" => "Params",
                        "ParamRange" if open.is_some() && path.ends_with(&["VideoTrack", "Params"])
                            && xml_attr(ev, "name").as_deref() == Some("Opacity") => "Opacity",
                        _ => "",
                    });
                    depth += 1;
                }
            }
            Event::End(ev) => {
                depth = depth.saturating_sub(1);
                path.pop();
                match ev.local_name().as_ref() {
                    "Clip" if open.as_ref().is_some_and(|(start, _, _)| *start == depth) => {
                        let (_, clip, inherits) = open.take().unwrap();
                        if inherits {
                            inherited.push(map.clips.len());
                        }
                        map.clips.push(clip);
                    }
                    "Deck" if depth == 1 => deck = None,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    for index in inherited {
        map.clips[index].trigger_style = composition_style;
    }
    Ok(map)
}

/// `"7.0000000000000008882s"` → `7.0`. A value without a unit is accepted too,
/// and anything unreadable is `0.0` rather than an error: a missing duration is
/// "unknown", which the Inspector already handles.
fn parse_duration(raw: &str) -> f64 {
    let t = raw.trim().trim_end_matches(['s', 'S']);
    t.parse::<f64>().unwrap_or(0.0).max(0.0)
}

/// Candidate directories, most specific first.
fn candidates(dir: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    // An explicit directory (or the env override) is authoritative: falling back
    // to the operator's real compositions after being pointed somewhere else
    // would report a *different* show's clips as if they were the requested ones.
    if let Some(d) = dir {
        out.push(d.to_path_buf());
        return out;
    }
    if let Some(env) = std::env::var_os(DIR_ENV) {
        if !env.is_empty() {
            out.push(PathBuf::from(env));
            return out;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        for app in ["Resolume Arena", "Resolume Avenue"] {
            out.push(home.join("Documents").join(app).join("Compositions"));
        }
    }
    out
}

fn current_composition(xml: &str) -> Option<PathBuf> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().ok()? {
            Event::Start(ev) | Event::Empty(ev)
                if ev.local_name().as_ref() == "Param"
                    && xml_attr(&ev, "name").as_deref() == Some("CurrentCompositionFile") =>
            {
                return xml_attr(&ev, "value").map(PathBuf::from);
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

fn is_avc(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("avc"))
}

fn locate_source(dir: Option<&Path>) -> Option<(PathBuf, PathBuf)> {
    let dirs = candidates(dir);
    // Resolume's preference identifies the open composition even when an unrelated
    // file was saved more recently. Explicit fixture/directory overrides stay scoped.
    if dir.is_none() && std::env::var_os(DIR_ENV).is_none_or(|value| value.is_empty()) {
        if let Some((_, root, composition)) = dirs
            .iter()
            .filter_map(|dir| {
                let root = dir.parent()?;
                let preferences = root.join("Preferences/config.xml");
                let composition =
                    current_composition(&std::fs::read_to_string(&preferences).ok()?)?;
                if !composition.is_absolute() || !is_avc(&composition) || !composition.is_file() {
                    return None;
                }
                Some((
                    preferences.metadata().ok()?.modified().ok()?,
                    root.to_path_buf(),
                    composition,
                ))
            })
            .max_by_key(|(modified, _, _)| *modified)
        {
            return Some((root, composition));
        }
    }

    let mut best = None;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_avc(&path) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            if best.as_ref().is_none_or(|(time, _, _)| modified > *time) {
                let root = if dir.join("Shortcuts").is_dir() {
                    dir.clone()
                } else {
                    dir.parent().unwrap_or(&dir).to_path_buf()
                };
                best = Some((modified, root, path));
            }
        }
    }
    best.map(|(_, root, path)| (root, path))
}

/// Find the current saved composition, falling back to the latest saved file.
pub fn locate(dir: Option<&Path>) -> Option<PathBuf> {
    locate_source(dir).map(|(_, path)| path)
}

/// Locate, read and parse. Never fails: the reason lands in `error`.
pub fn load(dir: Option<&Path>) -> CompositionMap {
    read_source(locate_source(dir))
}

impl CompositionMap {
    /// Poll the saved source without reparsing the same file in the show loop.
    pub fn refresh(&mut self) {
        let source = locate_source(None);
        if let Some((root, path)) = &source {
            if self.settings_root.as_ref() == Some(root)
                && self.file.as_ref() == Some(path)
                && self.source_modified.is_some()
                && path.metadata().and_then(|meta| meta.modified()).ok() == self.source_modified
            {
                return;
            }
        } else if self.file.is_none() && self.error.is_some() {
            return;
        }
        *self = read_source(source);
    }
}

fn read_source(source: Option<(PathBuf, PathBuf)>) -> CompositionMap {
    let Some((root, path)) = source else {
        return CompositionMap {
            error: Some("không tìm thấy file .avc nào".into()),
            ..CompositionMap::default()
        };
    };
    let read = || {
        let meta = path
            .metadata()
            .map_err(|e| format!("không đọc được file: {e}"))?;
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!(
                "file quá lớn ({:.1} MB)",
                meta.len() as f64 / (1024.0 * 1024.0)
            ));
        }
        let mut map =
            parse_composition(&std::fs::read_to_string(&path).map_err(|e| e.to_string())?)?;
        map.source_modified = meta.modified().ok();
        Ok(map)
    };
    let mut result = match read() {
        Ok(map) => map,
        Err(error) => CompositionMap {
            error: Some(error),
            ..CompositionMap::default()
        },
    };
    result.file = Some(path);
    result.settings_root = Some(root);
    result
}

/// The clip an OSC address points at, if any.
///
/// Only `/composition/layers/<L>/clips/<C>/…` can match; a column address
/// (`/composition/columns/<C>/connect`) has no single clip behind it.
pub fn clip_for_address<'a>(clips: &'a [ResolumeClip], address: &str) -> Option<&'a ResolumeClip> {
    let parts: Vec<&str> = address
        .trim()
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    // composition / layers / L / clips / C / …
    if parts.len() < 5 || parts[0] != "composition" || parts[1] != "layers" || parts[3] != "clips" {
        return None;
    }
    let layer: u16 = parts[2].parse().ok()?;
    let column: u16 = parts[4].parse().ok()?;
    // The file is zero-based; the address is one-based.
    let (layer, column) = (layer.checked_sub(1)?, column.checked_sub(1)?);
    clips
        .iter()
        .find(|c| c.layer == layer && c.column == column)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_avc() -> &'static str {
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Composition>
  <Layer uniqueId="1">
    <Clip name="Clip" uniqueId="11" layerIndex="0" columnIndex="0">
      <PreloadData><VideoFile value="/media/a.mov"/></PreloadData>
      <Params name="Params"><Param name="Name" T="STRING" default="A" value="A"/></Params>
      <Transport name="Transport"><Params name="Params">
        <ParamRange name="Position" T="DOUBLE" default="0" value="0">
          <DurationSource defaultDuration="7.0s"/>
        </ParamRange>
      </Params></Transport>
    </Clip>
    <Clip name="Clip" uniqueId="12" layerIndex="1" columnIndex="2">
      <Params name="Params"><Param name="Name" T="STRING" default="B" value="B"/></Params>
      <Transport name="Transport"><Params name="Params">
        <ParamRange name="Position" T="DOUBLE" default="0" value="0">
          <DurationSource defaultDuration="10s"/>
        </ParamRange>
      </Params></Transport>
    </Clip>
  </Layer>
</Composition>"#
    }

    #[test]
    fn a_position_is_resolved_in_the_saved_deck() {
        let xml = r#"<Composition currentDeckIndex="1">
            <Deck deckIndex="0"><Clip layerIndex="0" columnIndex="0">
                <Params><Param name="Name" value="Other deck"/></Params></Clip></Deck>
            <Deck deckIndex="1"><Clip layerIndex="0" columnIndex="0">
                <Params><Param name="Name" value="Active deck"/></Params></Clip></Deck>
        </Composition>"#;
        let clips = parse_avc(xml).unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].name, "Active deck");
    }

    #[test]
    fn reads_explicit_and_inherited_trigger_styles() {
        let xml = r#"<Composition>
            <Params><ParamChoice name="Clip Trigger Style" value="2"/>
                <Param name="MidiShortcutPreset" value="Mixer"/></Params>
            <Deck deckIndex="0">
                <Clip layerIndex="0" columnIndex="0"><Params>
                    <ParamChoice name="Clip Trigger Style" value="0"/>
                </Params></Clip>
                <Clip layerIndex="0" columnIndex="1"><Params>
                    <ParamChoice name="Clip Trigger Style" value="1"/>
                </Params></Clip>
                <Clip layerIndex="0" columnIndex="2"><Params>
                    <ParamChoice name="Clip Trigger Style" value="3"/>
                </Params></Clip>
                <Clip layerIndex="0" columnIndex="3"><Params>
                    <ParamChoice name="Clip Trigger Style" value="99"/>
                </Params></Clip>
            </Deck>
        </Composition>"#;
        let map = parse_composition(xml).unwrap();
        assert_eq!(map.midi_preset.as_deref(), Some("Mixer"));
        assert_eq!(
            map.clips
                .iter()
                .map(|clip| clip.trigger_style)
                .collect::<Vec<_>>(),
            vec![
                Some(TriggerStyle::Piano),
                Some(TriggerStyle::Normal),
                Some(TriggerStyle::Toggle),
                None
            ]
        );
    }

    #[test]
    fn parses_layer_column_name_and_duration() {
        let clips = parse_avc(sample_avc()).unwrap();
        assert_eq!(clips.len(), 2);
        assert_eq!((clips[0].layer, clips[0].column), (0, 0));
        assert_eq!(clips[0].name, "A");
        assert_eq!(clips[0].duration_secs, 7.0);
        assert_eq!(clips[0].file.as_deref(), Some("/media/a.mov"));
        assert_eq!((clips[1].layer, clips[1].column), (1, 2));
        assert_eq!(clips[1].duration_secs, 10.0);
    }

    #[test]
    fn malformed_xml_is_an_error_not_a_panic() {
        assert!(parse_avc("<Composition><Clip").is_err());
    }

    #[test]
    fn a_clip_without_a_duration_source_still_parses() {
        let xml = r#"<Composition><Clip layerIndex="0" columnIndex="3">
            <Params><Param name="Name" value="NoDur"/></Params></Clip></Composition>"#;
        let clips = parse_avc(xml).unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].duration_secs, 0.0);
        assert_eq!(clips[0].name, "NoDur");
    }

    #[test]
    fn address_lookup_maps_layer_and_clip_one_based() {
        let clips = parse_avc(sample_avc()).unwrap();
        let c = clip_for_address(&clips, "/composition/layers/1/clips/1/connect").unwrap();
        assert_eq!(c.name, "A");
        let c = clip_for_address(&clips, "/composition/layers/2/clips/3/connect").unwrap();
        assert_eq!(c.name, "B");
        assert!(clip_for_address(&clips, "/composition/columns/2/connect").is_none());
        assert!(clip_for_address(&clips, "/composition/layers/9/clips/9/connect").is_none());
    }

    #[test]
    fn a_missing_directory_is_reported_as_a_value() {
        let m = load(Some(std::path::Path::new("/definitely/not/here")));
        assert!(m.clips.is_empty());
        assert!(m.error.is_some());
    }
}
