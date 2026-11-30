//! What Resolume already knows about a clip's MIDI key.
//!
//! Resolume stores every MIDI assignment in `Shortcuts/MIDI/*.xml`, and the
//! operator has usually wired the controller there long before opening this app.
//! Reading that file is the only way to answer "which key drives this clip?"
//! without asking the operator to press it: the clip's OSC address appears in the
//! file next to the encoded MIDI message.
//!
//! One key may be bound to several addresses — `CC40` on this show drives both
//! `/composition/layers/1/connectspecificclip` and `/composition/layers/1/video/opacity`
//! — so the mapping is one-to-many and the caller must not assume otherwise.
//!
//! The file is a side channel, never the authority: it describes what Resolume
//! *will* do with a key, while the clip state table describes what it *did*. A
//! learn still comes from the wire, and a key read here only prefills a cue.

use std::collections::HashMap;

use crate::model::midi_capture::{MidiControlKey, MidiControlKind};

/// An absolute Layer or Clip address, stable even after changing the selection.
pub struct EffectControl<'a> {
    layer: u32,
    clip: Option<u32>,
    effect: &'a str,
    parameter: &'a str,
    key: &'a str,
}

impl<'a> EffectControl<'a> {
    pub fn from_address(address: &'a str) -> Option<Self> {
        let path = address.trim().strip_prefix("/composition/layers/")?;
        let (layer, rest) = path.split_once('/')?;
        let layer = effect_index(layer)?;
        let (clip, key) = if let Some(rest) = rest.strip_prefix("clips/") {
            let (clip, key) = rest.split_once('/')?;
            (Some(effect_index(clip)?), key)
        } else {
            (None, rest)
        };
        let (effect, parameter) = effect_parts(key)?;
        Some(Self { layer, clip, effect, parameter, key })
    }

    pub fn label(&self) -> String {
        let mut scope = format!("Layer {}", self.layer);
        if let Some(clip) = self.clip { scope.push_str(&format!(" · Clip {clip}")); }
        let effect = if self.effect == "hswipepro" { "HS Wipe Pro" } else { self.effect };
        format!("{scope} · {effect} · {}", self.parameter.to_uppercase())
    }
}

fn effect_index(number: &str) -> Option<u32> {
    if !number.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    number.parse().ok().filter(|index| *index != 0)
}

fn effect_parts(key: &str) -> Option<(&str, &str)> {
    let (media, path) = key.split_once("/effects/")?;
    if !matches!(media, "video" | "audio") { return None; }
    let (effect, parameter) = path.split_once("/effect/")?;
    (!effect.is_empty() && !parameter.is_empty() && !effect.contains(['/', '*'])
        && !parameter.contains(['/', '*'])).then_some((effect, parameter))
}

/// Parameter types Resolume has already exported in its shortcut presets.
#[derive(Default)]
pub struct EffectButtons(HashMap<String, bool>);

impl EffectButtons {
    pub fn load(settings: Option<&std::path::Path>) -> Self {
        let mut types = Self::default();
        let Some(settings) = settings else { return types };
        for kind in ["MIDI", "OSC", "Keyboard"] {
            let Ok(entries) = std::fs::read_dir(settings.join("Shortcuts").join(kind)) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "xml")
                    || entry.metadata().map_or(true, |meta| !meta.is_file() || meta.len() > 2 * 1024 * 1024)
                { continue; }
                if let Ok(xml) = std::fs::read_to_string(path) { types.read_shortcut_types(&xml); }
            }
        }
        types
    }

    fn read_shortcut_types(&mut self, xml: &str) {
        use quick_xml::events::Event;
        use crate::resolume_map::xml_attr;
        let mut reader = quick_xml::Reader::from_str(xml);
        let mut button = None;
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) if e.local_name().as_ref() == "Shortcut" => {
                    button = xml_attr(&e, "paramNodeName").filter(|kind| !kind.is_empty())
                        .map(|kind| matches!(kind.as_str(), "ParamEvent" | "ParamTrigger"));
                }
                Ok(Event::End(e)) if e.local_name().as_ref() == "Shortcut" => button = None,
                Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == "ShortcutPath" => {
                    let Some(button) = button else { continue };
                    if xml_attr(&e, "name").as_deref() != Some("InputPath") { continue; }
                    let Some(path) = xml_attr(&e, "path") else { continue };
                    let Some(start) = path.rfind("/video/effects/").or_else(|| path.rfind("/audio/effects/")) else { continue };
                    let key = &path[start + 1..];
                    if effect_parts(key).is_some() {
                        self.0.entry(key.to_owned()).and_modify(|prior| *prior &= button).or_insert(button);
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }

    pub fn is_button(&self, control: &EffectControl<'_>, no_arguments: bool) -> bool {
        self.0.get(control.key).copied().unwrap_or_else(|| {
            no_arguments || (control.effect == "hswipepro" && matches!(control.parameter,
                "up" | "down" | "left" | "right" | "shapewipe" | "all" | "random" | "stop"))
        })
    }
}

/// One `<Shortcut>` that maps a MIDI message to an OSC address.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiShortcut {
    /// MIDI port the operator mapped, by name. Empty when Resolume stored none.
    pub port: String,
    pub key: MidiControlKey,
    /// The address Resolume sends when the control moves, e.g.
    /// `/composition/layers/1/clips/2/connect`.
    pub address: String,
}

/// Every MIDI assignment Resolume has stored.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShortcutMap {
    pub shortcuts: Vec<MidiShortcut>,
    /// File that was read, for the Inspector's provenance line.
    pub file: Option<std::path::PathBuf>,
    /// Why there is nothing to show, when there is nothing to show.
    pub error: Option<String>,
}

impl ShortcutMap {
    /// The key that drives `address`, if exactly one does.
    ///
    /// `None` for "no key" and for "several keys", because a cue can hold only one
    /// and picking one of two would be a guess the operator cannot see.
    pub fn unique_key_for(&self, address: &str) -> Option<&MidiControlKey> {
        self.unique_key_for_clip(address, None)
    }

    /// A "This Clip" shortcut can address the same clip by its stable ID.
    pub fn unique_key_for_clip(&self, address: &str, id: Option<u64>) -> Option<&MidiControlKey> {
        let want = address.trim();
        let by_id = id.map(|id| format!("/composition/clips/by-id/{id}/connect"));
        let mut found: Option<&MidiControlKey> = None;
        for s in self.shortcuts.iter().filter(|s| {
            let addr = s.address.trim();
            addr == want || by_id.as_deref() == Some(addr)
        }) {
            match found {
                None => found = Some(&s.key),
                Some(existing) if existing == &s.key => {}
                Some(_) => return None,
            }
        }
        found
    }

    /// Every address driven by one key, in file order.
    pub fn addresses_for(&self, key: &MidiControlKey) -> Vec<&str> {
        self.shortcuts.iter()
            .filter(|s| &s.key == key)
            .map(|s| s.address.as_str())
            .collect()
    }

    /// True when this key appears in the file at all.
    pub fn has_key(&self, key: &MidiControlKey) -> bool {
        self.shortcuts.iter().any(|s| &s.key == key)
    }

    /// How many addresses one key drives. The Inspector warns above one, because
    /// the operator may not have realised they copied a key across controls.
    pub fn count_for(&self, key: &MidiControlKey) -> usize {
        self.shortcuts.iter().filter(|s| &s.key == key).count()
    }
}

/// Read the selected preset from a Resolume settings directory. The composition
/// records the last preset saved with it when the global selection is unavailable.
pub fn load_active(root: &std::path::Path, saved_preset: Option<&str>) -> ShortcutMap {
    let shortcuts = root.join("Shortcuts");
    read_selected(&shortcuts.join("MIDI"), saved_preset)
}

pub fn load(dir: Option<&std::path::Path>) -> ShortcutMap {
    if let Some(midi) = dir {
        return read_selected(midi, None);
    }
    let composition = crate::resolume_map::load(None);
    composition.settings_root.as_deref()
        .map(|root| load_active(root, composition.midi_preset.as_deref()))
        .unwrap_or_default()
}

fn read_selected(midi: &std::path::Path, saved_preset: Option<&str>) -> ShortcutMap {
    let active = midi.parent()
        .and_then(|dir| std::fs::read_to_string(dir.join("activePresets.xml")).ok())
        .and_then(|xml| {
            let mut reader = quick_xml::Reader::from_str(&xml);
            loop {
                match reader.read_event().ok()? {
                    quick_xml::events::Event::Start(ev) | quick_xml::events::Event::Empty(ev)
                        if ev.local_name().as_ref() == "ShortcutPresetManager" =>
                    {
                        break crate::resolume_map::xml_attr(&ev, "MidiShortcutPreset")
                            .filter(|name| !name.is_empty());
                    }
                    quick_xml::events::Event::Eof => break None,
                    _ => {}
                }
            }
        });
    let Some(name) = active.as_deref().or(saved_preset) else {
        return ShortcutMap {
            error: Some("không xác định được preset MIDI đang dùng".into()),
            ..ShortcutMap::default()
        };
    };
    // The XML supplies a preset name. Keep the lookup in Shortcuts/MIDI.
    let file = format!("{name}.xml");
    let file_name = std::path::Path::new(&file);
    if name.contains(['/', '\\']) || file_name.file_name() != Some(file_name.as_os_str()) {
        return ShortcutMap { error: Some("tên preset MIDI không hợp lệ".into()), ..ShortcutMap::default() };
    }
    let path = midi.join(file);
    match std::fs::read_to_string(&path) {
        Ok(xml) => ShortcutMap { shortcuts: parse(&xml), file: Some(path), error: None },
        Err(e) => ShortcutMap {
            error: Some(format!("không đọc được preset MIDI {name}: {e}")),
            file: Some(path),
            ..ShortcutMap::default()
        },
    }
}

/// Parse one Resolume shortcuts file.
///
/// Only `<Shortcut>` elements that carry both a `RawInputMessage` and an
/// `InputPath` are assignments: the file also stores UI actions and empty rows.
pub fn parse(xml: &str) -> Vec<MidiShortcut> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut out = Vec::new();
    let mut device = String::new();
    let mut address: Option<String> = None;
    let mut raw: Option<(i64, u8)> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                match e.name().local_name().into_inner() {
                    "Shortcut" => {
                        device.clear();
                        address = None;
                        raw = None;
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == "inputDeviceName" {
                                device = attr.unescape_value().unwrap_or_default().to_string();
                            }
                        }
                    }
                    "ShortcutPath" => {
                        let mut is_input = false;
                        let mut path = String::new();
                        for attr in e.attributes().flatten() {
                            match attr.key.as_ref() {
                                "name" => is_input = attr.unescape_value().unwrap_or_default() == "InputPath",
                                "path" => path = attr.unescape_value().unwrap_or_default().to_string(),
                                _ => {}
                            }
                        }
                        if is_input && !path.is_empty() { address = Some(path); }
                    }
                    "RawInputMessage" => {
                        let mut key_raw: Option<i64> = None;
                        let mut value: u8 = 0;
                        for attr in e.attributes().flatten() {
                            match attr.key.as_ref() {
                                "key" => key_raw = attr.unescape_value().ok().and_then(|v| v.parse().ok()),
                                "value" => {
                                    value = attr.unescape_value().ok()
                                        .and_then(|v| v.trim().parse::<f64>().ok())
                                        .map(|v| v.clamp(0.0, 127.0) as u8)
                                        .unwrap_or(0);
                                }
                                _ => {}
                            }
                        }
                        if let Some(k) = key_raw { raw = Some((k, value)); }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) if e.name().local_name().into_inner() == "Shortcut" => {
                if let (Some(addr), Some((key_raw, value))) = (address.take(), raw.take()) {
                    if let Some(key) = decode_key(&device, key_raw, value) {
                        out.push(MidiShortcut { port: device.clone(), key, address: addr });
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    out
}

/// Decode Resolume's packed key into a control.
///
/// The low three bytes are the MIDI message itself: status, data 1, data 2. The
/// upper bytes identify the device and are not needed, because the port name is
/// stored separately on the element. Examples from a real file:
///
/// | raw                  | bytes          | meaning          |
/// |----------------------|----------------|------------------|
/// | `0x…3a001090`        | `90 10 00`     | note 16 on ch 1  |
/// | `0x…d8002bb0`        | `B0 2B 00`     | CC 43 on ch 1    |
pub fn decode_key(port: &str, raw: i64, value: u8) -> Option<MidiControlKey> {
    let bytes = (raw as u64).to_le_bytes();
    // Resolume writes the message least-significant byte first in the packed
    // integer, so `bytes[0]` is the status and `bytes[1]` is data 1.
    let status = bytes[0];
    if status & 0x80 == 0 { return None; }
    let channel = (status & 0x0F) + 1;
    let number = bytes[1] & 0x7F;
    let _ = value;
    let kind = match status & 0xF0 {
        0x90 | 0x80 => MidiControlKind::Note,
        0xB0 => MidiControlKind::ControlChange,
        0xE0 => MidiControlKind::PitchBend,
        0xC0 => MidiControlKind::ProgramChange,
        _ => return None,
    };
    Some(MidiControlKey::new(port, channel, kind, number))
}

/// Addresses driven by one key, grouped for the caller that has to create a cue
/// per address.
pub fn group_by_key(map: &ShortcutMap) -> HashMap<MidiControlKey, Vec<String>> {
    let mut out: HashMap<MidiControlKey, Vec<String>> = HashMap::new();
    for s in &map.shortcuts {
        out.entry(s.key.clone()).or_default().push(s.address.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Shortcuts>
  <Shortcut name="Shortcut" behaviour="1028" inputDeviceName="SMC-Mixer Bluetooth">
    <ShortcutPath name="InputPath" path="/composition/layers/1/clips/2/connect"/>
    <RawInputMessage key="82569505993132176" value="0" numSteps="128"/>
  </Shortcut>
  <Shortcut name="Shortcut" behaviour="1028" inputDeviceName="SMC-Mixer Bluetooth">
    <ShortcutPath name="InputPath" path="/composition/layers/1/video/opacity"/>
    <RawInputMessage key="154627100031068336" value="0" numSteps="128"/>
  </Shortcut>
  <Shortcut name="Shortcut" behaviour="1028" inputDeviceName="SMC-Mixer Bluetooth">
    <ShortcutPath name="InputPath" path="/composition/layers/2/video/opacity"/>
    <RawInputMessage key="154627100031068336" value="0" numSteps="128"/>
  </Shortcut>
  <Shortcut name="Shortcut" behaviour="1028"/>
</Shortcuts>"#;

    #[test]
    fn reads_the_active_preset_without_combining_other_assignments() {
        let dir = tempfile::tempdir().unwrap();
        let shortcuts = dir.path().join("Shortcuts");
        let midi = shortcuts.join("MIDI");
        std::fs::create_dir_all(&midi).unwrap();
        std::fs::write(shortcuts.join("activePresets.xml"),
            r#"<ShortcutPresetManager MidiShortcutPreset="Current"/>"#).unwrap();
        let make_preset = |name: &str, note: u8| {
            let key = u32::from(note) * 256 + 0x90;
            let xml = format!(r#"<MidiShortcutPreset name="{name}">
                <Shortcut inputDeviceName="Controller">
                    <ShortcutPath name="InputPath" path="/composition/layers/1/clips/2/connect"/>
                    <RawInputMessage key="{key}" value="127"/>
                </Shortcut></MidiShortcutPreset>"#);
            std::fs::write(midi.join(format!("{name}.xml")), xml).unwrap();
        };
        make_preset("Old", 40);
        make_preset("Current", 16);
        let map = load(Some(&midi));
        let key = map.unique_key_for("/composition/layers/1/clips/2/connect").unwrap();
        assert_eq!(key.number, 16);
    }

    #[test]
    fn a_note_shortcut_decodes_to_the_key_resolume_means() {
        let map = parse(SAMPLE);
        let s = map.iter().find(|s| s.address.ends_with("/clips/2/connect")).unwrap();
        assert_eq!(s.key.kind, MidiControlKind::Note);
        // The raw value is copied from a real Shortcuts/MIDI file: 82569505993132176
        // is note 8 on channel 1, which Resolume itself shows as C-1 (8).
        assert_eq!(s.key.number, 8);
        assert_eq!(s.key.channel, 1);
        assert_eq!(s.port, "SMC-Mixer Bluetooth");
    }

    #[test]
    fn a_cc_shortcut_decodes_to_the_controller_number() {
        let map = parse(SAMPLE);
        let s = map.iter().find(|s| s.address.ends_with("layers/1/video/opacity")).unwrap();
        assert_eq!(s.key.kind, MidiControlKind::ControlChange);
        assert_eq!(s.key.number, 40);
    }

    #[test]
    fn one_key_may_drive_several_addresses() {
        let map = parse(SAMPLE);
        let key = map.iter()
            .find(|s| s.address.ends_with("layers/1/video/opacity")).unwrap().key.clone();
        let addresses = map.iter()
            .filter(|s| s.key == key).map(|s| s.address.as_str()).collect::<Vec<_>>();
        assert_eq!(addresses.len(), 2, "CC40 drives both layers' opacity here");
    }

    #[test]
    fn a_shortcut_without_a_raw_message_is_not_an_assignment() {
        // The file stores UI actions and empty rows too; they must not become keys.
        let map = parse(SAMPLE);
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn a_unique_key_for_an_address_is_found_and_an_ambiguous_one_is_not() {
        let mut map = ShortcutMap { shortcuts: parse(SAMPLE), file: None, error: None };
        assert_eq!(map.unique_key_for("/composition/layers/1/clips/2/connect")
                       .map(|k| k.number), Some(8));
        assert!(map.unique_key_for("/composition/nothing/here").is_none());
        // Two different keys on one address would be ambiguous; make one.
        map.shortcuts.push(MidiShortcut {
            port: "other".into(),
            key: MidiControlKey::new("other", 1, MidiControlKind::Note, 33),
            address: "/composition/layers/1/clips/2/connect".into(),
        });
        assert!(map.unique_key_for("/composition/layers/1/clips/2/connect").is_none(),
                "picking one of two keys would be a guess");
    }

    #[test]
    fn the_addresses_of_a_key_are_reported_together() {
        let map = ShortcutMap { shortcuts: parse(SAMPLE), file: None, error: None };
        let key = MidiControlKey::new("SMC-Mixer Bluetooth", 1, MidiControlKind::ControlChange, 40);
        assert_eq!(map.count_for(&key), 2);
        assert_eq!(map.addresses_for(&key).len(), 2);
    }

    #[test]
    fn a_key_that_is_not_in_the_file_is_reported_as_absent() {
        let map = ShortcutMap { shortcuts: parse(SAMPLE), file: None, error: None };
        let key = MidiControlKey::new("x", 1, MidiControlKind::Note, 99);
        assert!(!map.has_key(&key));
        assert_eq!(map.count_for(&key), 0);
    }

    #[test]
    fn grouping_puts_every_address_under_its_own_key() {
        let map = ShortcutMap { shortcuts: parse(SAMPLE), file: None, error: None };
        let groups = group_by_key(&map);
        assert_eq!(groups.len(), 2, "one note and one CC");
        let cc = MidiControlKey::new("SMC-Mixer Bluetooth", 1, MidiControlKind::ControlChange, 40);
        assert_eq!(groups[&cc].len(), 2);
    }

    #[test]
    fn garbage_is_skipped_rather_than_fatal() {
        assert!(parse("not xml at all").is_empty());
        assert!(parse("").is_empty());
        assert!(decode_key("d", 0, 0).is_none(), "a key with no status byte is not a message");
    }
}
