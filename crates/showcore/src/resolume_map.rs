//! Resolume composition map: clip names and durations read from `.avc` XML.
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
}

/// The whole composition, plus why it is empty when it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompositionMap {
    pub file: Option<std::path::PathBuf>,
    pub clips: Vec<ResolumeClip>,
    pub error: Option<String>,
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
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut clips: Vec<ResolumeClip> = Vec::new();
    // The clip currently open, if any. Attributes are read on the `Clip` start
    // tag; the name, file and duration arrive as nested elements afterwards.
    let mut open: Option<ResolumeClip> = None;

    loop {
        match reader.read_event() {
            Err(e) => return Err(format!("xml: {e}")),
            Ok(Event::Eof) => break,
            Ok(Event::Start(ev)) | Ok(Event::Empty(ev)) => {
                let name = ev.name();
                let local = name.local_name();
                match local.as_ref() {
                    "Clip" => {
                        let mut clip = ResolumeClip {
                            layer: 0, column: 0, name: String::new(),
                            duration_secs: 0.0, file: None,
                        };
                        for attr in ev.attributes().flatten() {
                            let key = attr.key.local_name();
                            let val = attr.unescape_value().unwrap_or_default().to_string();
                            match key.as_ref() {
                                "layerIndex" => clip.layer = val.parse().unwrap_or(0),
                                "columnIndex" => clip.column = val.parse().unwrap_or(0),
                                _ => {}
                            }
                        }
                        open = Some(clip);
                    }
                    "VideoFile" => {
                        if let Some(clip) = open.as_mut() {
                            for attr in ev.attributes().flatten() {
                                if attr.key.local_name().as_ref() == "value" {
                                    let v = attr.unescape_value().unwrap_or_default().to_string();
                                    if !v.is_empty() { clip.file = Some(v); }
                                }
                            }
                        }
                    }
                    "Param" => {
                        // The clip's display name is a Param named "Name".
                        if let Some(clip) = open.as_mut() {
                            let mut is_name = false;
                            let mut value = String::new();
                            for attr in ev.attributes().flatten() {
                                let key = attr.key.local_name();
                                let val = attr.unescape_value().unwrap_or_default().to_string();
                                match key.as_ref() {
                                    "name" if val == "Name" => is_name = true,
                                    "value" => value = val,
                                    _ => {}
                                }
                            }
                            if is_name && !value.is_empty() { clip.name = value; }
                        }
                    }
                    "DurationSource" => {
                        if let Some(clip) = open.as_mut() {
                            for attr in ev.attributes().flatten() {
                                if attr.key.local_name().as_ref() == "defaultDuration" {
                                    let raw = attr.unescape_value().unwrap_or_default();
                                    clip.duration_secs = parse_duration(&raw);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(ev)) => {
                if ev.name().local_name().as_ref() == "Clip" {
                    if let Some(clip) = open.take() {
                        clips.push(clip);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(clips)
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
        if !env.is_empty() { out.push(std::path::PathBuf::from(env)); }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        for app in ["Resolume Arena", "Resolume Avenue"] {
            out.push(home.join("Documents").join(app).join("Compositions"));
        }
    }
    out
}

/// The newest `.avc` in `dir`, else the usual Resolume folders.
pub fn locate(dir: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for d in candidates(dir) {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()).map(|e| !e.eq_ignore_ascii_case("avc")) != Some(false) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() { continue; }
            let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            if best.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
                best = Some((modified, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Locate, read and parse. Never fails: the reason lands in `error`.
pub fn load(dir: Option<&std::path::Path>) -> CompositionMap {
    let Some(path) = locate(dir) else {
        return CompositionMap {
            file: None,
            clips: Vec::new(),
            error: Some("không tìm thấy file .avc nào".into()),
        };
    };
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) => {
            return CompositionMap { file: Some(path), clips: Vec::new(), error: Some(format!("không đọc được file: {e}")) };
        }
    };
    if meta.len() > MAX_FILE_BYTES {
        return CompositionMap {
            file: Some(path),
            clips: Vec::new(),
            error: Some(format!("file quá lớn ({:.1} MB)", meta.len() as f64 / (1024.0 * 1024.0))),
        };
    }
    match std::fs::read_to_string(&path) {
        Ok(xml) => match parse_avc(&xml) {
            Ok(clips) => CompositionMap { file: Some(path), clips, error: None },
            Err(e) => CompositionMap { file: Some(path), clips: Vec::new(), error: Some(e) },
        },
        Err(e) => CompositionMap { file: Some(path), clips: Vec::new(), error: Some(format!("{e}")) },
    }
}

/// The clip an OSC address points at, if any.
///
/// Only `/composition/layers/<L>/clips/<C>/…` can match; a column address
/// (`/composition/columns/<C>/connect`) has no single clip behind it.
pub fn clip_for_address<'a>(clips: &'a [ResolumeClip], address: &str) -> Option<&'a ResolumeClip> {
    let parts: Vec<&str> = address.trim().split('/').filter(|p| !p.is_empty()).collect();
    // composition / layers / L / clips / C / …
    if parts.len() < 5 || parts[0] != "composition" || parts[1] != "layers" || parts[3] != "clips" {
        return None;
    }
    let layer: u16 = parts[2].parse().ok()?;
    let column: u16 = parts[4].parse().ok()?;
    // The file is zero-based; the address is one-based.
    let (layer, column) = (layer.checked_sub(1)?, column.checked_sub(1)?);
    clips.iter().find(|c| c.layer == layer && c.column == column)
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
