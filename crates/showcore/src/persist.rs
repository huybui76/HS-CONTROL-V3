//! Project persistence: package layout, atomic save, schema migration, recovery.
//!
//! Layout (deliberately *not* the reference's single JSON with base64 audio):
//!
//! ```text
//! Show.showproj/                 (a directory package)
//! ├── project.json               manifest, schemaVersion stamped
//! ├── media/<sha256>.<ext>       content-addressed media
//! ├── cache/peaks/<sha256>.pk    regenerable waveform pyramids
//! └── autosave/                  session mirror for crash recovery
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::model::project::{Project, ProjectError, SCHEMA_VERSION};

pub const MANIFEST: &str = "project.json";
pub const AUTOSAVE_DIR: &str = "autosave";

/// Result of loading a document, reporting whether a migration ran.
#[derive(Debug)]
pub struct Loaded {
    pub project: Project,
    pub migrated_from: Option<u32>,
}

/// Migrate a raw JSON value up to the current schema version.
///
/// Rules:
///  * a document from the future is refused (never silently downgraded);
///  * every step is explicit and additive;
///  * unknown fields survive because they are carried in `Project::unknown`.
pub fn migrate(mut value: serde_json::Value) -> Result<Loaded, ProjectError> {
    let found = value
        .get("schema_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;

    if found > SCHEMA_VERSION {
        return Err(ProjectError::SchemaTooNew { found, supported: SCHEMA_VERSION });
    }

    let migrated_from = if found == SCHEMA_VERSION { None } else { Some(found) };

    // v0 -> v1: a v0 document had no `media` table and stored `tracks` at the
    // top level; lift them into the active folder and add an empty media list.
    if found < 1 {
        if value.get("media").is_none() {
            value["media"] = serde_json::json!([]);
        }
        if let (Some(top_tracks), None) = (value.get("tracks").cloned(), value.get("folders")) {
            let folder = serde_json::json!({
                "id": "main",
                "name": "Chính",
                "offset_frames": 0,
                "children": [],
                "tracks": top_tracks,
            });
            value["folders"] = serde_json::json!([folder]);
            value["active_folder_id"] = serde_json::json!("main");
            value.as_object_mut().map(|o| o.remove("tracks"));
        }
        value["schema_version"] = serde_json::json!(1);
    }

    // v1 -> v2: `placed` and `folder_id` were added to Cue. A v1 document has
    // neither, and serde would default `placed` to false, silently removing every
    // existing cue from the timeline. Any cue that already carried a trigger frame
    // or a clip was, by definition, on the timeline.
    if found < 2 {
        let clip_cues: std::collections::HashSet<String> = value
            .get("clips")
            .and_then(|c| c.as_object())
            .map(|m| m.values()
                .filter_map(|c| c.get("cue_id").and_then(|v| v.as_str()).map(str::to_string))
                .collect())
            .unwrap_or_default();

        let in_folder: std::collections::HashSet<String> = value
            .get("folders")
            .and_then(|f| f.as_array())
            .map(|folders| folders.iter()
                .flat_map(|f| f.get("children").and_then(|c| c.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>())
                    .unwrap_or_default())
                .collect())
            .unwrap_or_default();

        if let Some(cues) = value.get_mut("cues").and_then(|c| c.as_object_mut()) {
            for (id, cue) in cues.iter_mut() {
                if let Some(o) = cue.as_object_mut() {
                    if !o.contains_key("placed") {
                        // placed unless it lives only inside a folder with no clip
                        let on_timeline = clip_cues.contains(id)
                            || in_folder.contains(id) == false
                            || o.get("trigger_frame").and_then(|v| v.as_u64()).unwrap_or(0) > 0;
                        o.insert("placed".into(), serde_json::json!(on_timeline));
                    }
                }
            }
        }
        value["schema_version"] = serde_json::json!(2);
    }

    let project: Project = serde_json::from_value(value)
        .map_err(|e| ProjectError::Malformed(e.to_string()))?;
    project.validate()?;
    Ok(Loaded { project, migrated_from })
}

/// Serialize with the schema version stamped and keys in a stable order.
pub fn to_json(project: &Project) -> Result<String, ProjectError> {
    let mut v = serde_json::to_value(project).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    if let Some(o) = v.as_object_mut() {
        o.insert("schema_version".into(), serde_json::json!(SCHEMA_VERSION));
    }
    // Pretty, but with a fixed key order for diff-friendliness.
    let ordered = order_keys(v);
    serde_json::to_string_pretty(&ordered).map_err(|e| ProjectError::Malformed(e.to_string()))
}

fn order_keys(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Object(map) => {
            let priority = [
                "schema_version", "name", "rate", "drop_frame", "offset_frames",
                "active_folder_id", "folders", "cues", "clips", "media",
                "osc_outputs", "osc_inputs",
            ];
            let mut out = serde_json::Map::new();
            for k in priority {
                if let Some(val) = map.get(k) {
                    out.insert(k.to_string(), order_keys(val.clone()));
                }
            }
            let mut rest: BTreeMap<String, Value> = BTreeMap::new();
            for (k, val) in map {
                if !priority.contains(&k.as_str()) {
                    rest.insert(k, order_keys(val));
                }
            }
            for (k, val) in rest {
                out.insert(k, val);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(order_keys).collect()),
        other => other,
    }
}

/// Write the manifest atomically: temp file in the same directory, then rename.
pub fn save_package(dir: &Path, project: &Project) -> Result<PathBuf, ProjectError> {
    project.validate()?;
    std::fs::create_dir_all(dir).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    std::fs::create_dir_all(dir.join("media")).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    let json = to_json(project)?;
    let final_path = dir.join(MANIFEST);
    let tmp_path = dir.join(format!(".{MANIFEST}.tmp{}", std::process::id()));
    std::fs::write(&tmp_path, json.as_bytes()).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    // fsync the file, then atomically replace.
    if let Ok(f) = std::fs::File::open(&tmp_path) {
        let _ = f.sync_all();
    }
    std::fs::rename(&tmp_path, &final_path).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    Ok(final_path)
}

pub fn load_package(dir: &Path) -> Result<Loaded, ProjectError> {
    let path = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&path).map_err(|e| ProjectError::Malformed(format!("{path:?}: {e}")))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| ProjectError::Malformed(e.to_string()))?;
    migrate(value)
}

/// Autosave mirror — separate from user saves so a crash never corrupts the document.
pub fn write_autosave(dir: &Path, project: &Project) -> Result<PathBuf, ProjectError> {
    let ad = dir.join(AUTOSAVE_DIR);
    std::fs::create_dir_all(&ad).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    let json = to_json(project)?;
    let p = ad.join("session.json");
    std::fs::write(&p, json.as_bytes()).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    Ok(p)
}

/// True when an autosave exists that is newer than the saved manifest.
pub fn autosave_is_newer(dir: &Path) -> bool {
    let a = dir.join(AUTOSAVE_DIR).join("session.json");
    let b = dir.join(MANIFEST);
    match (std::fs::metadata(&a), std::fs::metadata(&b)) {
        (Ok(ma), Ok(mb)) => match (ma.modified(), mb.modified()) {
            (Ok(ta), Ok(tb)) => ta > tb,
            _ => false,
        },
        (Ok(_), Err(_)) => true,
        _ => false,
    }
}

pub fn recover_autosave(dir: &Path) -> Result<Loaded, ProjectError> {
    let p = dir.join(AUTOSAVE_DIR).join("session.json");
    let text = std::fs::read_to_string(&p).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| ProjectError::Malformed(e.to_string()))?;
    migrate(value)
}

/// Resolve a media reference to an absolute path, preferring the package copy.
pub fn resolve_media(dir: &Path, media: &crate::model::project::MediaRef) -> Option<PathBuf> {
    let in_pkg = dir.join(&media.relative_path);
    if in_pkg.exists() { return Some(in_pkg); }
    media.original_path.as_ref().map(PathBuf::from).filter(|p| p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::Cue;
    use crate::time::Rate;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("showcore-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn save_and_load_roundtrip() {
        let d = tmpdir("rt");
        let mut p = Project::new("My Show");
        p.add_cue(Cue::new("c1", "Cue 1")).unwrap();
        save_package(&d, &p).unwrap();
        let loaded = load_package(&d).unwrap();
        assert_eq!(loaded.project, p);
        assert_eq!(loaded.migrated_from, None);
        assert!(d.join("media").is_dir());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn manifest_is_valid_json_with_schema_first() {
        let d = tmpdir("json");
        let p = Project::new("X");
        save_package(&d, &p).unwrap();
        let text = std::fs::read_to_string(d.join(MANIFEST)).unwrap();
        assert!(text.starts_with("{\n  \"schema_version\""), "got: {}", &text[..40.min(text.len())]);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["schema_version"], SCHEMA_VERSION);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn future_schema_is_refused() {
        let mut v = serde_json::to_value(Project::new("x")).unwrap();
        v["schema_version"] = serde_json::json!(SCHEMA_VERSION + 1);
        assert!(matches!(migrate(v), Err(ProjectError::SchemaTooNew { .. })));
    }

    #[test]
    fn v0_document_is_migrated() {
        // A v0-shaped document: top-level tracks, no folders, no media.
        let v0 = serde_json::json!({
            "name": "Legacy",
            "rate": {"num": 30, "den": 1},
            "tracks": [
                {"id": "v1", "name": "V1", "kind": "video"},
                {"id": "a1", "name": "A1", "kind": "audio"}
            ],
            "cues": {},
            "clips": {}
        });
        let loaded = migrate(v0).unwrap();
        assert_eq!(loaded.migrated_from, Some(0));
        assert_eq!(loaded.project.schema_version, SCHEMA_VERSION);
        assert_eq!(loaded.project.active_folder_id, "main");
        assert_eq!(loaded.project.folders[0].tracks.len(), 2);
        assert!(loaded.project.media.is_empty());
    }

    #[test]
    fn autosave_is_separate_and_detected() {
        let d = tmpdir("auto");
        let p = Project::new("A");
        save_package(&d, &p).unwrap();
        assert!(!autosave_is_newer(&d));
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_autosave(&d, &p).unwrap();
        assert!(autosave_is_newer(&d));
        let r = recover_autosave(&d).unwrap();
        assert_eq!(r.project.name, "A");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn malformed_document_reports_error() {
        let d = tmpdir("bad");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(MANIFEST), b"{ not json").unwrap();
        assert!(matches!(load_package(&d), Err(ProjectError::Malformed(_))));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn save_refuses_invalid_project() {
        let d = tmpdir("inv");
        let mut p = Project::new("x");
        p.active_folder_id = "missing".into();
        assert!(save_package(&d, &p).is_err());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn rate_and_dropframe_survive_disk() {
        let d = tmpdir("rate");
        let mut p = Project::new("NTSC");
        p.rate = Rate::FPS_29_97;
        p.drop_frame = true;
        save_package(&d, &p).unwrap();
        let l = load_package(&d).unwrap();
        assert_eq!(l.project.rate, Rate::FPS_29_97);
        assert!(l.project.drop_frame);
        std::fs::remove_dir_all(&d).ok();
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    /// A v1 document as it was actually written before `placed` existed.
    fn v1_doc(cue_on_timeline: bool) -> serde_json::Value {
        let cue = serde_json::json!({
            "id": "cue-1", "name": "Cue 1", "protocol": "osc", "mode": "trigger",
            "osc_address": "/x", "args": [{"type": "int", "value": 1}],
            "enabled": true, "duration_frames": 90,
            "trigger_frame": if cue_on_timeline { 0 } else { 300 },
            "color": "#46f0b0"
        });
        serde_json::json!({
            "schema_version": 1,
            "name": "old",
            "rate": {"num": 30, "den": 1},
            "drop_frame": false,
            "offset_frames": 0,
            "active_folder_id": "main",
            "folders": [{ "id": "main", "name": "Chính", "color": "",
                          "offset_frames": 0, "children": [], "tracks": [] }],
            "cues": { "cue-1": cue },
            "clips": {},
            "media": []
        })
    }

    #[test]
    fn a_v1_document_still_loads() {
        let loaded = migrate(v1_doc(true)).expect("a v1 file must open in a v2 app");
        assert_eq!(loaded.project.cues.len(), 1);
    }

    #[test]
    fn v1_is_reported_as_migrated_from() {
        let loaded = migrate(v1_doc(true)).unwrap();
        assert_eq!(loaded.migrated_from, Some(1), "the caller must be able to say which version it came from");
    }

    #[test]
    fn a_fresh_document_reports_no_migration() {
        let loaded = migrate(v1_doc(true)).unwrap();
        let fresh = serde_json::to_value(&loaded.project).unwrap();
        let again = migrate(fresh).unwrap();
        assert_eq!(again.migrated_from, None);
    }

    #[test]
    fn migration_keeps_existing_cues_visible_on_the_timeline() {
        // THE BUG THIS FIXES: `placed` defaults to false, so without the migration
        // every cue from a v1 file disappears from the timeline.
        let loaded = migrate(v1_doc(true)).unwrap();
        let cue = &loaded.project.cues["cue-1"];
        assert!(cue.placed, "a v1 cue must not silently leave the timeline");
    }

    #[test]
    fn a_v1_cue_with_a_nonzero_trigger_is_placed() {
        let loaded = migrate(v1_doc(false)).unwrap();
        assert!(loaded.project.cues["cue-1"].placed,
                "a cue at frame 300 was placed by definition");
    }

    #[test]
    fn a_v1_document_gets_the_current_schema_version_written_back() {
        let loaded = migrate(v1_doc(true)).unwrap();
        let json = to_json(&loaded.project).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schema_version"], serde_json::json!(crate::model::project::SCHEMA_VERSION));
    }

    #[test]
    fn a_document_newer_than_the_app_is_refused_not_guessed() {
        let mut doc = v1_doc(true);
        doc["schema_version"] = serde_json::json!(999);
        assert!(matches!(migrate(doc), Err(ProjectError::SchemaTooNew { .. })));
    }

    #[test]
    fn a_v0_document_is_lifted_into_a_folder() {
        let v0 = serde_json::json!({
            "name": "ancient",
            "rate": {"num": 25, "den": 1},
            "drop_frame": false,
            "cues": {},
            "clips": {},
            "tracks": [{"id": "v1", "name": "V1", "kind": "video",
                        "locked": false, "muted": false, "gain_db": 0.0}]
        });
        let loaded = migrate(v0).expect("a v0 file must still open");
        assert_eq!(loaded.project.folders.len(), 1);
        assert_eq!(loaded.project.folders[0].tracks.len(), 1,
                   "top-level tracks must move into the folder, not be lost");
        assert_eq!(loaded.migrated_from, Some(0));
    }
}
