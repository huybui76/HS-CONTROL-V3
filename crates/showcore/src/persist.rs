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

    // v6 -> v7: a cue's mode gained a provenance (`mode_source`). Documents written
    // before it distinguished nothing, except that the legacy `piano_choice_made`
    // flag meant "the operator chose this mode" — that is exactly `manual`, so it
    // is translated here instead of being lost. Everything else reads as the
    // `default` above, which is the truth: nobody chose and nothing was observed.
    if found < 7 {
        if let Some(cues) = value.get_mut("cues").and_then(|c| c.as_object_mut()) {
            for cue in cues.values_mut() {
                let Some(o) = cue.as_object_mut() else { continue };
                let chosen = o.get("piano_choice_made")
                    .and_then(|v| v.as_bool()).unwrap_or(false);
                if chosen {
                    o.insert("mode_source".into(), serde_json::json!("manual"));
                }
                o.remove("piano_choice_made");
                o.remove("piano_detected");
            }
        }
        value["schema_version"] = serde_json::json!(7);
    }

    // v2 -> v3: cue instances became a first-class table. A v2 document put every
    // cue straight on the timeline (`placed` + `trigger_frame`), with `Clip` rows
    // as a second, parallel way to do the same for cues and the only way to do it
    // for audio. v3 keeps one table per concern: `instances` for cue appearances,
    // `clips` for audio only.
    if found < 3 {
        migrate_v2_to_v3(&mut value);
        value["schema_version"] = serde_json::json!(3);
    }

    // v3 -> v4: a cue written by v3 carries `osc_out_ids: []`, which reads as
    // "send nowhere". That was the old *default*, not a decision: the v3 UI created
    // every cue with an empty list and offered no way to choose "nowhere" other than
    // that default, so a show wired to several machines had a board full of cues that
    // silently sent nothing. v4 resets those cues to "follow every connected output",
    // which is what creating a cue now does.
    //
    // A real schema step, not an in-place rewrite, so it runs exactly once: after
    // this, an empty list is only ever written by an operator unticking every
    // machine, and must survive every subsequent load.
    if found < 4 {
        if let Some(cues) = value.get_mut("cues").and_then(|c| c.as_object_mut()) {
            for cue in cues.values_mut() {
                if let Some(o) = cue.as_object_mut() {
                    let empty = matches!(
                        o.get("osc_out_ids"),
                        Some(serde_json::Value::Array(a)) if a.is_empty()
                    );
                    if empty {
                        o.remove("osc_out_ids");
                    }
                }
            }
        }
        value["schema_version"] = serde_json::json!(4);
    }

    // v5 -> v6: recorded MIDI captures became real cues. The conversion itself is
    // a model operation (`Project::migrate_midi_captures`) because it needs the
    // typed document, not a JSON tree; this step only records the version.
    if found < 6 {
        value["schema_version"] = serde_json::json!(6);
    }

    // v4 -> v5: instances gained an optional `color`. Absent means "follow the
    // cue", which is exactly how every v4 block behaved, so nothing is written:
    // the serde default is the migration. The step exists so `migrated_from` is
    // honest and a v4 file is not mistaken for a v5 one.
    if found < 5 {
        value["schema_version"] = serde_json::json!(5);
    }

    // Every step above is additive, but the document must still claim the version
    // this binary writes. Stamping it here keeps `migrated_from` honest and makes
    // a second pass a no-op.
    value["schema_version"] = serde_json::json!(SCHEMA_VERSION);

    let mut project: Project = serde_json::from_value(value)
        .map_err(|e| ProjectError::Malformed(e.to_string()))?;
    // A song without lanes cannot be drawn: the timeline falls back to the five
    // reference lanes while the model would only gain one when +V ran, which was
    // how the default lanes disappeared. Normalise on every load.
    project.ensure_default_lanes();
    project.normalise_record_lane_names();
    project.migrate_midi_captures();
    project.load_midi_osc_bindings(found < 8);
    project.validate()?;
    Ok(Loaded { project, migrated_from })
}

/// Turn a v2 document's cue-on-timeline representation into `instances`.
///
/// Rules, in order of authority:
///  * `placed == true` means the cue is visible on the timeline at
///    `trigger_frame`; that becomes one instance on V1 with the cue's duration.
///  * A `Clip` that points at a cue is the same statement made twice. If it
///    duplicates an instance we already minted at the same start, it is merged,
///    not added — otherwise every migrated document would double up.
///  * A `Clip` with media is audio: it stays in `clips`, gains the folder it
///    belongs to, and keeps its trim as `source_in_secs`/`source_out_secs`.
///  * A cue with no folder adopts the active folder, so it is never orphaned.
fn migrate_v2_to_v3(value: &mut serde_json::Value) {
    use serde_json::{json, Map, Value};

    let folder_id = value.get("active_folder_id").and_then(|v| v.as_str())
        .unwrap_or("main").to_string();
    let fps = value.get("rate")
        .and_then(|r| {
            let num = r.get("num").and_then(|v| v.as_f64())?;
            let den = r.get("den").and_then(|v| v.as_f64()).unwrap_or(1.0);
            if den > 0.0 { Some(num / den) } else { None }
        })
        .filter(|f| *f > 0.0)
        .unwrap_or(30.0);

    // --- 1. adopt orphan cues so nothing disappears -----------------------
    let folder_ids: Vec<String> = value.get("folders").and_then(|f| f.as_array())
        .map(|a| a.iter().filter_map(|f| f.get("id").and_then(|v| v.as_str()).map(str::to_string)).collect())
        .unwrap_or_default();
    if let Some(cues) = value.get_mut("cues").and_then(|c| c.as_object_mut()) {
        for cue in cues.values_mut() {
            let Some(o) = cue.as_object_mut() else { continue };
            let owner = o.get("folder_id").and_then(|v| v.as_str())
                .filter(|s| !s.is_empty() && folder_ids.iter().any(|f| f == s))
                .map(str::to_string);
            let owner = match owner {
                Some(f) => f,
                None => { o.insert("folder_id".into(), json!(folder_id)); folder_id.clone() }
            };
            let _ = owner;
        }
    }
    // Ensure every cue appears in its folder's ordered child list exactly once,
    // otherwise the sidebar would not show it.
    let cue_owner: Vec<(String, String)> = value.get("cues").and_then(|c| c.as_object())
        .map(|m| m.iter().filter_map(|(id, c)| {
            c.get("folder_id").and_then(|v| v.as_str()).map(|f| (id.clone(), f.to_string()))
        }).collect())
        .unwrap_or_default();
    if let Some(folders) = value.get_mut("folders").and_then(|f| f.as_array_mut()) {
        for folder in folders.iter_mut() {
            let Some(o) = folder.as_object_mut() else { continue };
            let fid = o.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let mut children: Vec<String> = o.get("children").and_then(|c| c.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            for (cue_id, owner) in &cue_owner {
                if owner == &fid && !children.contains(cue_id) {
                    children.push(cue_id.clone());
                }
            }
            o.insert("children".into(), json!(children));
        }
    }

    // --- 2. seed instances from cues that were on the timeline ------------
    let mut instances: Map<String, Value> = Map::new();
    let mut minted: std::collections::HashSet<(String, u64)> = std::collections::HashSet::new();
    let cue_snapshot: Vec<(String, Value)> = value.get("cues").and_then(|c| c.as_object())
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    let mut n = 0u64;
    for (cue_id, cue) in &cue_snapshot {
        let placed = cue.get("placed").and_then(|v| v.as_bool()).unwrap_or(false);
        if !placed { continue; }
        let start = cue.get("trigger_frame").and_then(|v| v.as_u64()).unwrap_or(0);
        let dur = cue.get("duration_frames").and_then(|v| v.as_u64()).unwrap_or(90).max(1);
        let owner = cue.get("folder_id").and_then(|v| v.as_str()).unwrap_or(&folder_id).to_string();
        n += 1;
        let id = format!("inst-{n}");
        instances.insert(id.clone(), json!({
            "id": id,
            "folder_id": owner,
            "cue_id": cue_id,
            "start_frame": start,
            "duration_frames": dur,
            "track": "v1",
            "args": cue.get("args").cloned().unwrap_or_else(|| json!([])),
            "mode": cue.get("mode").cloned().unwrap_or_else(|| json!("trigger")),
            "enabled": cue.get("enabled").cloned().unwrap_or_else(|| json!(true)),
            "protocol": cue.get("protocol").cloned().unwrap_or_else(|| json!("osc")),
        }));
        minted.insert((cue_id.clone(), start));
    }

    // --- 3. fold cue clips in, and keep audio clips -----------------------
    let clips_snapshot: Vec<(String, Value)> = value.get("clips").and_then(|c| c.as_object())
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    let mut audio: Map<String, Value> = Map::new();
    for (clip_id, clip) in &clips_snapshot {
        let cue_ref = clip.get("cue_id").and_then(|v| v.as_str()).map(str::to_string);
        let media_ref = clip.get("media_id").and_then(|v| v.as_str()).map(str::to_string);
        if let Some(cue_id) = cue_ref {
            let start = clip.get("start_frame").and_then(|v| v.as_u64()).unwrap_or(0);
            if minted.contains(&(cue_id.clone(), start)) { continue; }
            let owner = clip.get("folder_id").and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| value.get("cues").and_then(|c| c.get(&cue_id))
                    .and_then(|c| c.get("folder_id")).and_then(|v| v.as_str()).map(str::to_string))
                .unwrap_or_else(|| folder_id.clone());
            n += 1;
            let id = format!("inst-{n}");
            instances.insert(id.clone(), json!({
                "id": id,
                "folder_id": owner,
                "cue_id": cue_id,
                "start_frame": start,
                "duration_frames": clip.get("duration_frames").and_then(|v| v.as_u64()).unwrap_or(0).max(1),
                "track": clip.get("track").and_then(|v| v.as_str()).unwrap_or("v1"),
                "args": [],
                "mode": "trigger",
                "enabled": true,
                "protocol": "osc",
            }));
            minted.insert((cue_id, start));
            continue;
        }
        if media_ref.is_some() {
            let mut c = clip.as_object().cloned().unwrap_or_default();
            c.remove("cue_id");
            if c.get("folder_id").and_then(|v| v.as_str()).is_none() {
                c.insert("folder_id".into(), json!(folder_id));
            }
            if c.get("source_in_secs").is_none() {
                let legacy = c.get("audio_offset_secs").and_then(|v| v.as_f64()).unwrap_or(0.0);
                c.insert("source_in_secs".into(), json!(legacy));
            }
            c.remove("audio_offset_secs");
            if c.get("source_out_secs").is_none() {
                let in_secs = c.get("source_in_secs").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let dur = c.get("duration_frames").and_then(|v| v.as_u64()).unwrap_or(0);
                if dur > 0 {
                    let out = in_secs + dur as f64 / fps;
                    c.insert("source_out_secs".into(), json!(out));
                }
            }
            if c.get("track").and_then(|v| v.as_str()).is_none() {
                c.insert("track".into(), json!("a1"));
            }
            audio.insert(clip_id.clone(), Value::Object(c));
        }
    }

    if let Some(o) = value.as_object_mut() {
        o.insert("instances".into(), Value::Object(instances));
        o.insert("clips".into(), Value::Object(audio));
    }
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
    backup_v7(dir).map_err(io_error)?;
    write_atomic(&final_path, json.as_bytes()).map_err(io_error)?;
    Ok(final_path)
}

/// Preserve the unmodified package before publishing its new manifest.
fn backup_v7(dir: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;
    let manifest = match std::fs::read(dir.join(MANIFEST)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let Ok(raw) = serde_json::from_slice::<serde_json::Value>(&manifest) else { return Ok(()) };
    if raw["schema_version"].as_u64() != Some(7) { return Ok(()); }

    let dir = dir.canonicalize()?;
    let parent = dir.parent().ok_or(ErrorKind::InvalidInput)?;
    let base = dir.file_name().ok_or(ErrorKind::InvalidInput)?;
    let staging = tempfile::Builder::new().prefix(".showproj-v7-backup-").tempdir_in(parent)?;
    copy_package_contents(&dir, staging.path())?;
    if std::fs::read(staging.path().join(MANIFEST))? != manifest {
        return Err(std::io::Error::other("Manifest v7 đã thay đổi trong lúc sao lưu"));
    }
    let mut number: u64 = 1;
    loop {
        let mut name = base.to_os_string();
        name.push(".v7.bak");
        if number > 1 { name.push(format!(".{number}")); }
        match publish_package(staging.path(), &parent.join(name)) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                number = number.checked_add(1).ok_or_else(|| std::io::Error::other("Hết tên bản sao v7"))?;
            }
            Err(error) => return Err(error),
        }
    }
}

fn copy_package_contents(source: &Path, destination: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            std::fs::create_dir(&target)?;
            copy_package_contents(&entry.path(), &target)?;
            std::fs::set_permissions(&target, entry.metadata()?.permissions())?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
            std::fs::File::open(&target)?.sync_all()?;
        } else {
            copy_package_link(&entry, &target)?;
        }
    }
    Ok(())
}

fn copy_package_link(entry: &std::fs::DirEntry, destination: &Path) -> std::io::Result<()> {
    if !entry.file_type()?.is_symlink() {
        return Err(std::io::Error::other(format!("Không hỗ trợ sao lưu {:?}", entry.path())));
    }
    let target = std::fs::read_link(entry.path())?;
    #[cfg(unix)]
    { std::os::unix::fs::symlink(target, destination) }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if entry.file_type()?.is_symlink_dir() {
            std::os::windows::fs::symlink_dir(target, destination)
        } else {
            std::os::windows::fs::symlink_file(target, destination)
        }
    }
}

fn io_error(error: std::io::Error) -> ProjectError {
    ProjectError::Malformed(error.to_string())
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct SaveProgress {
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

pub fn save_snapshot(source: Option<&Path>, destination: &Path, project: &Project) -> Result<(), ProjectError> {
    save_snapshot_with_progress(source, destination, project, |_| Ok(()))
}

pub fn save_snapshot_with_progress(
    source: Option<&Path>, destination: &Path, project: &Project,
    report: impl FnMut(SaveProgress) -> std::io::Result<()>,
) -> Result<(), ProjectError> {
    if source.is_some_and(|path| {
        path == destination || path.canonicalize().ok().zip(destination.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    }) {
        return save_package(destination, project).map(|_| ());
    }
    save_snapshot_staged(source, destination, project, |src, dst, on_bytes| {
        use std::io::{Read, Write};
        let mut source = std::fs::File::open(src)?;
        let mut target = std::fs::File::create(dst)?;
        let mut chunk = [0u8; 128 * 1024];
        loop {
            let count = source.read(&mut chunk)?;
            if count == 0 { break; }
            target.write_all(&chunk[..count])?;
            on_bytes(count as u64)?;
        }
        target.sync_all()
    }, report)
}

fn save_snapshot_staged(
    source: Option<&Path>, destination: &Path, project: &Project,
    mut copy: impl FnMut(&Path, &Path, &mut dyn FnMut(u64) -> std::io::Result<()>) -> std::io::Result<()>,
    mut report: impl FnMut(SaveProgress) -> std::io::Result<()>,
) -> Result<(), ProjectError> {
    project.validate()?;
    let parent = destination.parent().filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(io_error)?;
    let mut files = BTreeMap::new();
    for media in &project.media {
        let path = source.and_then(|root| crate::media::resolve(root, media))
            .ok_or_else(|| ProjectError::Invalid(format!("media chưa có trong package: {}", media.name)))?;
        files.insert(PathBuf::from(&media.relative_path), path);
        if let (Some(source), Some(sha)) = (source, media.sha256.as_deref()) {
            if sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                let relative = PathBuf::from(format!("cache/peaks/{sha}.json"));
                let cache = source.join(&relative);
                if let (Ok(root), Ok(cache)) = (source.canonicalize(), cache.canonicalize()) {
                    if cache.starts_with(root.join("cache/peaks")) && cache.is_file() {
                        files.insert(relative, cache);
                    }
                }
            }
        }
    }
    let mut progress = SaveProgress {
        files_done: 0, files_total: files.len(), bytes_done: 0, bytes_total: 0,
    };
    for file in files.values() {
        progress.bytes_total = progress.bytes_total.saturating_add(std::fs::metadata(file).map_err(io_error)?.len());
    }
    let required = (to_json(project)?.len() as u64).saturating_add(progress.bytes_total);
    let available = available_space(parent).map_err(io_error)?;
    if available < required {
        return Err(ProjectError::Invalid(format!(
            "Không đủ dung lượng trống (cần {required} byte, còn {available} byte)"
        )));
    }
    let staging = tempfile::Builder::new().prefix(".showproj-staging-").tempdir_in(parent)
        .map_err(io_error)?;
    report(progress).map_err(io_error)?;
    for (relative, input) in files {
        let target = staging.path().join(relative);
        let directory = target.parent().ok_or_else(|| ProjectError::Invalid("invalid media destination".into()))?;
        std::fs::create_dir_all(directory).map_err(io_error)?;
        copy(&input, &target, &mut |bytes| {
            progress.bytes_done = progress.bytes_done.saturating_add(bytes);
            report(progress)
        }).map_err(io_error)?;
        progress.files_done += 1;
        report(progress).map_err(io_error)?;
    }
    save_package(staging.path(), project)?;
    let verified = load_package(staging.path())?;
    for media in &verified.project.media {
        if crate::media::resolve(staging.path(), media).is_none() {
            return Err(ProjectError::Invalid(format!("media chưa được sao chép: {}", media.name)));
        }
    }
    report(progress).map_err(io_error)?;
    publish_package(staging.path(), destination).map_err(io_error)?;
    let _ = staging.keep();
    Ok(())
}

#[cfg(unix)]
fn available_space(path: &Path) -> std::io::Result<u64> {
    let stats = rustix::fs::statvfs(path)?;
    Ok(stats.f_bavail.saturating_mul(stats.f_frsize))
}

#[cfg(windows)]
fn available_space(path: &Path) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // The terminated path and output cell stay valid throughout the call.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(), &mut bytes, std::ptr::null_mut(), std::ptr::null_mut(),
        )
    };
    if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(bytes) }
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
pub(crate) fn publish_package(staging: &Path, destination: &Path) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, staging, CWD, destination, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
pub(crate) fn publish_package(staging: &Path, destination: &Path) -> std::io::Result<()> {
    if destination.symlink_metadata().is_ok() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(staging, destination)
}

pub fn load_package(dir: &Path) -> Result<Loaded, ProjectError> {
    let path = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&path).map_err(|e| ProjectError::Malformed(format!("{path:?}: {e}")))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| ProjectError::Malformed(e.to_string()))?;
    let loaded = migrate(value)?;
    check_media_paths(dir, &loaded.project)?;
    Ok(loaded)
}

fn check_media_paths(dir: &Path, project: &Project) -> Result<(), ProjectError> {
    for media in &project.media {
        crate::media::checked_package_media(dir, &media.relative_path)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    }
    Ok(())
}

const AUTOSAVE_FORMAT: u64 = 1;

pub fn project_content_hash(project: &Project) -> Result<String, ProjectError> {
    Ok(crate::integrity::sha256_hex(to_json(project)?.as_bytes()))
}

pub fn write_autosave(dir: &Path, project: &Project) -> Result<PathBuf, ProjectError> {
    let base = load_package(dir).ok()
        .and_then(|loaded| project_content_hash(&loaded.project).ok());
    write_autosave_based_on(dir, project, base.as_deref())
}

/// The saved hash is captured with the snapshot, before any later Save can
/// change the manifest that this draft belongs to.
pub fn write_autosave_based_on(
    dir: &Path, project: &Project, base: Option<&str>,
) -> Result<PathBuf, ProjectError> {
    let directory = dir.join(AUTOSAVE_DIR);
    std::fs::create_dir_all(&directory).map_err(io_error)?;
    let file = directory.join("session.json");
    let project = serde_json::from_str::<serde_json::Value>(&to_json(project)?)
        .map_err(|error| ProjectError::Malformed(error.to_string()))?;
    let data = serde_json::json!({
        "autosave_format": AUTOSAVE_FORMAT,
        "base_manifest_hash": base,
        "project": project,
    });
    let json = serde_json::to_vec_pretty(&data).map_err(|error| ProjectError::Malformed(error.to_string()))?;
    write_atomic(&file, &json).map_err(io_error)?;
    Ok(file)
}

pub fn discard_autosave(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(dir.join(AUTOSAVE_DIR).join("session.json")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn read_autosave(dir: &Path) -> Result<(Loaded, Option<Option<String>>), ProjectError> {
    let file = dir.join(AUTOSAVE_DIR).join("session.json");
    let text = std::fs::read_to_string(file).map_err(io_error)?;
    let mut value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| ProjectError::Malformed(error.to_string()))?;
    let base = if value.get("autosave_format").is_some() {
        if value["autosave_format"].as_u64() != Some(AUTOSAVE_FORMAT) {
            return Err(ProjectError::Malformed("unsupported autosave format".into()));
        }
        let base = value["base_manifest_hash"].as_str().map(str::to_owned);
        value = value["project"].take();
        Some(base)
    } else {
        None
    };
    let loaded = migrate(value)?;
    check_media_paths(dir, &loaded.project)?;
    Ok((loaded, base))
}

/// Recover a candidate from this saved revision, with a semantic comparison
/// for mirrors written by older versions that did not record their base.
pub fn autosave_is_newer(dir: &Path) -> bool {
    let Ok((mirror, base)) = read_autosave(dir) else { return false };
    let Ok(saved) = load_package(dir) else { return true };
    let (Ok(saved_hash), Ok(mirror_hash)) = (
        project_content_hash(&saved.project), project_content_hash(&mirror.project),
    ) else { return false };
    if saved_hash == mirror_hash { return false; }
    match base {
        Some(base) => base.as_deref() == Some(&saved_hash),
        None => mirror.project.revision >= saved.project.revision,
    }
}

pub fn recover_autosave(dir: &Path) -> Result<Loaded, ProjectError> {
    read_autosave(dir).map(|(loaded, _)| loaded)
}

/// Resolve a media reference to an absolute path, preferring the package copy.
pub fn resolve_media(dir: &Path, media: &crate::model::project::MediaRef) -> Option<PathBuf> {
    crate::media::resolve(dir, media)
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
    fn b13_v7_migration_unifies_conflicting_addresses_by_song_order() {
        use crate::model::{MidiControlKey, MidiControlKind};
        let mut old = Project::new("Legacy MIDI");
        old.add_folder("second", "Second").unwrap();
        let key = MidiControlKey::new("Keys", 1, MidiControlKind::Note, 60);
        for (song, id, address) in [
            ("main", "z-first", "/first"), ("second", "a-second", "/second"),
        ] {
            let mut cue = Cue::new(id, id);
            cue.midi_key = Some(key.clone());
            cue.osc_address = address.into();
            old.add_cue_to_folder(cue, song).unwrap();
        }
        let mut fixture = serde_json::to_value(old).unwrap();
        fixture["schema_version"] = serde_json::json!(7);
        let migrated = migrate(fixture).unwrap().project;
        assert_eq!(migrated.cues["z-first"].osc_address, "/first");
        assert_eq!(migrated.cues["a-second"].osc_address, "/first");
        assert_eq!(migrated.cues["a-second"].folder_id.as_deref(), Some("second"));
        assert_eq!(migrated.midi_osc_address(&key), Some("/first"));
        let mut current = serde_json::to_value(&migrated).unwrap();
        current["cues"]["a-second"]["osc_address"] = "/stale-copy".into();
        let reopened = migrate(current).unwrap();
        assert_eq!(reopened.migrated_from, None);
        assert_eq!(reopened.project, migrated);
    }

    #[test]
    fn b17_manifest_cannot_reference_media_outside_the_package() {
        let fixture = tmpdir("media-boundary");
        let package = fixture.join("project.showproj");
        std::fs::create_dir_all(package.join("media")).unwrap();
        let outside = fixture.join("fixture.wav");
        std::fs::write(&outside, b"synthetic fixture").unwrap();
        let mut paths = vec!["media/../../fixture.wav".to_string(), outside.display().to_string()];
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, package.join("media/alias.wav")).unwrap();
            paths.push("media/alias.wav".into());
        }
        let mut results = Vec::new();
        for relative_path in paths {
            let mut project = Project::new("Fixture");
            project.media.push(crate::model::MediaRef {
                id: "sample".into(), name: "Sample".into(), relative_path: relative_path.clone(),
                original_path: None, sha256: None, duration_secs: 1.0, sample_rate: 48_000,
            });
            std::fs::write(package.join(MANIFEST), to_json(&project).unwrap()).unwrap();
            results.push((relative_path, load_package(&package).is_err()));
        }
        std::fs::remove_dir_all(fixture).unwrap();
        assert!(results.iter().all(|(_, rejected)| *rejected), "{results:?}");
    }

    #[test]
    fn b08_save_as_survives_removing_the_original_and_source_package() {
        let root = tmpdir("save-as-media");
        let source = root.join("old.showproj");
        let destination = root.join("new.showproj");
        let wav = root.join("fixture.wav");
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(40u32.to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(48_000u32.to_le_bytes());
        bytes.extend(96_000u32.to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(1500i16.to_le_bytes());
        bytes.extend((-1500i16).to_le_bytes());
        std::fs::write(&wav, &bytes).unwrap();

        let imported = crate::media::import_file(&source, &wav, |_| {
            let pyramid = crate::audio::peak::PeakPyramid::build(&[0.4, -0.4], 48_000, 16);
            Ok((pyramid, 48_000, 1, 2.0 / 48_000.0))
        }).unwrap();
        let mut project = Project::new("Save As");
        project.media.push(imported.media);
        save_package(&source, &project).unwrap();
        save_snapshot(Some(&source), &destination, &project).unwrap();
        std::fs::remove_file(wav).unwrap();
        std::fs::remove_dir_all(source).unwrap();
        let copy = load_package(&destination).unwrap().project;
        let media = &copy.media[0];
        let resolved = resolve_media(&destination, media);
        let rendered = crate::media::load_pyramid(&destination, &media.id);
        let copied_bytes = resolved.map(|path| std::fs::read(path).unwrap());
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(copied_bytes, Some(bytes));
        assert!(rendered.is_some_and(|p| !p.query(0, p.total_frames(), 16).is_empty()));
    }

    #[test]
    fn b08_bad_media_does_not_publish_or_modify_the_existing_package() {
        let root = tmpdir("save-as-failure");
        let source = root.join("old.showproj");
        let destination = root.join("new.showproj");
        let mut project = Project::new("Source project");
        project.media.push(crate::model::MediaRef {
            id: "missing".into(), name: "Missing".into(), relative_path: "media/missing.wav".into(),
            original_path: None, sha256: None, duration_secs: 1.0, sample_rate: 48_000,
        });
        save_package(&source, &project).unwrap();
        let result = save_snapshot(Some(&source), &destination, &project);
        let names = std::fs::read_dir(&root).unwrap().count();
        assert_eq!(load_package(&source).unwrap().project, project);
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err());
        assert_eq!(names, 1);
    }

    #[test]
    fn save_as_cancels_inside_a_media_file_without_publishing_staging() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("old.showproj");
        let destination = root.path().join("new.showproj");
        std::fs::create_dir_all(source.join("media")).unwrap();
        let media = vec![8; 384 * 1024];
        std::fs::write(source.join("media/test.wav"), &media).unwrap();
        let mut project = Project::new("test");
        project.media.push(crate::model::MediaRef {
            id: "sample".into(), name: "Sample".into(), relative_path: "media/test.wav".into(),
            original_path: None, sha256: None, duration_secs: 1.0, sample_rate: 48_000,
        });
        save_package(&source, &project).unwrap();
        let mut reports = Vec::new();
        let result = save_snapshot_with_progress(Some(&source), &destination, &project, |progress| {
            reports.push(progress);
            if progress.bytes_done > 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "Cancelled"));
            }
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("Cancelled"));
        assert_eq!(reports[0].files_total, 1);
        assert_eq!(reports[0].bytes_total, media.len() as u64);
        assert!(reports[1].bytes_done < reports[1].bytes_total);
        assert_eq!(reports[1].files_done, 0);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read(source.join("media/test.wav")).unwrap(), media);
    }

    #[test]
    fn b08_copy_failure_after_writing_to_staging_cleans_it_up() {
        let root = tmpdir("save-as-stage");
        let source = root.join("old.showproj");
        let destination = root.join("new.showproj");
        std::fs::create_dir_all(source.join("media")).unwrap();
        std::fs::write(source.join("media/fixture.wav"), b"fixture").unwrap();
        let mut project = Project::new("Source project");
        project.media.push(crate::model::MediaRef {
            id: "sample".into(), name: "Sample".into(), relative_path: "media/fixture.wav".into(),
            original_path: None, sha256: None, duration_secs: 1.0, sample_rate: 48_000,
        });
        save_package(&source, &project).unwrap();
        let result = save_snapshot_staged(Some(&source), &destination, &project, |_, dst, _| {
            std::fs::write(dst, b"partial")?;
            Err(std::io::Error::other("injected copy failure"))
        }, |_| Ok(()));
        assert!(result.unwrap_err().to_string().contains("injected copy failure"));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(std::fs::read(source.join("media/fixture.wav")).unwrap(), b"fixture");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn b16_recovery_checks_content_instead_of_file_clock() {
        use std::time::{Duration, SystemTime};
        let dir = tmpdir("autosave-content");
        let saved = Project::new("Saved");
        save_package(&dir, &saved).unwrap();
        let mirror = write_autosave(&dir, &saved).unwrap();
        let manifest = dir.join(MANIFEST);
        let now = SystemTime::now();
        std::fs::File::open(&manifest).unwrap().set_modified(now).unwrap();
        std::fs::File::open(&mirror).unwrap()
            .set_modified(now + Duration::from_secs(60)).unwrap();
        let same_content = autosave_is_newer(&dir);
        let draft = Project::new("Genuine draft");
        write_autosave(&dir, &draft).unwrap();
        std::fs::File::open(&mirror).unwrap()
            .set_modified(now - Duration::from_secs(60)).unwrap();
        let changed_content = autosave_is_newer(&dir);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!((same_content, changed_content), (false, true));
    }

    #[test]
    fn b16_a_draft_based_on_a_superseded_save_is_not_newer() {
        let dir = tmpdir("autosave-base");
        let saved = Project::new("Saved");
        save_package(&dir, &saved).unwrap();
        write_autosave(&dir, &Project::new("Draft")).unwrap();
        assert!(autosave_is_newer(&dir));
        save_package(&dir, &Project::new("Replacement manifest")).unwrap();
        assert!(!autosave_is_newer(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn wave6_first_in_place_save_preserves_the_v7_package() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Show.showproj");
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let mut v7 = serde_json::to_value(Project::new("original")).unwrap();
        v7["schema_version"] = 7.into();
        let original = serde_json::to_vec(&v7).unwrap();
        std::fs::write(dir.join(MANIFEST), &original).unwrap();
        std::fs::write(dir.join("media/intro.wav"), b"fixture media").unwrap();
        std::fs::write(dir.join("extra.txt"), b"fixture extra").unwrap();

        let preexisting = root.path().join("Show.showproj.v7.bak");
        std::fs::create_dir(&preexisting).unwrap();
        std::fs::write(preexisting.join("sentinel"), b"keep").unwrap();
        let loaded = load_package(&dir).unwrap();
        assert_eq!(loaded.migrated_from, Some(7));
        save_package(&dir, &loaded.project).unwrap();
        assert_eq!(load_package(&dir).unwrap().migrated_from, None);
        assert_eq!(std::fs::read(preexisting.join("sentinel")).unwrap(), b"keep");
        let backup = root.path().join("Show.showproj.v7.bak.2");
        assert_eq!(std::fs::read(backup.join(MANIFEST)).unwrap(), original);
        assert_eq!(std::fs::read(backup.join("media/intro.wav")).unwrap(), b"fixture media");
        assert_eq!(std::fs::read(backup.join("extra.txt")).unwrap(), b"fixture extra");
        save_package(&dir, &loaded.project).unwrap();
        assert!(!root.path().join("Show.showproj.v7.bak.3").exists());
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
        write_autosave(&d, &p).unwrap();
        assert!(!autosave_is_newer(&d));
        write_autosave(&d, &Project::new("Draft")).unwrap();
        assert!(autosave_is_newer(&d));
        let r = recover_autosave(&d).unwrap();
        assert_eq!(r.project.name, "Draft");
        assert_eq!(load_package(&d).unwrap().project, p);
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
        // THE BUG THIS FIXES: a v1 file has no instances, so without migration
        // every cue would vanish from the timeline even though it was placed.
        let loaded = migrate(v1_doc(true)).unwrap();
        let inst = loaded.project.instances.values()
            .find(|i| i.cue_id == "cue-1").expect("a placed v1 cue must gain an appearance");
        assert_eq!(inst.start_frame, 0);
        assert_eq!(inst.track, "v1");
    }

    #[test]
    fn a_v1_cue_with_a_nonzero_trigger_is_placed() {
        let loaded = migrate(v1_doc(false)).unwrap();
        let inst = loaded.project.instances.values()
            .find(|i| i.cue_id == "cue-1").expect("a cue at frame 300 was placed by definition");
        assert_eq!(inst.start_frame, 300);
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

#[cfg(test)]
mod song_and_lane_persistence_tests {
    //! An id and a lane are document state: they must survive save → load
    //! unchanged, or a reload would re-attach data to the wrong song or lane.
    use super::*;
    use crate::model::cue::Cue;
    use crate::model::timeline::TrackKind;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("showcore-songs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn duplicate_songs_save_and_load_independently() {
        let d = tmpdir("dup");
        let mut p = Project::new("Show");
        let a = p.create_folder("Bài 1").unwrap();
        let b = p.create_folder("Bài 1").unwrap();
        let c = p.create_folder("Bài 1").unwrap();
        for (i, id) in [&a, &b, &c].iter().enumerate() {
            let mut cue = Cue::new(format!("cue-{i}"), format!("Cue {i}"));
            cue.osc_address = format!("/song/{i}");
            cue.folder_id = Some((*id).clone());
            p.add_cue_to_folder(cue, id).unwrap();
        }
        save_package(&d, &p).unwrap();
        let loaded = load_package(&d).unwrap();

        assert_eq!(loaded.project.folders.len(), 4);
        let names: Vec<&str> = loaded.project.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["Chính", "Bài 1", "Bài 1 (2)", "Bài 1 (3)"]);
        let ids: Vec<&str> = loaded.project.folders.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, vec!["main", a.as_str(), b.as_str(), c.as_str()]);

        // Each song still owns exactly its own cue; nothing leaked between them.
        for (i, id) in [&a, &b, &c].iter().enumerate() {
            let f = loaded.project.folders.iter().find(|f| &f.id == *id).unwrap();
            assert_eq!(f.children, vec![format!("cue-{i}")]);
        }
        assert_eq!(loaded.project.cues["cue-1"].osc_address, "/song/1");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn lanes_persist_after_save_reload() {
        let d = tmpdir("lanes");
        let mut p = Project::new("Show");
        let song = p.active_folder_id.clone();
        let f = p.folders.iter_mut().find(|f| f.id == song).unwrap();
        f.add_lane(TrackKind::Video).unwrap();   // v4
        f.add_lane(TrackKind::Audio).unwrap();   // a2
        f.add_lane(TrackKind::Record).unwrap();  // r2
        let before: Vec<(String, String, TrackKind, bool)> = p.folders[0].tracks.iter()
            .map(|t| (t.id.clone(), t.name.clone(), t.kind, t.locked)).collect();
        p.set_lane_locked("a2", true);
        save_package(&d, &p).unwrap();
        let loaded = load_package(&d).unwrap();

        let after: Vec<(String, String, TrackKind, bool)> = loaded.project.folders[0].tracks.iter()
            .map(|t| (t.id.clone(), t.name.clone(), t.kind, t.locked)).collect();
        assert_eq!(after.len(), 8, "five defaults plus three added lanes");
        for ((id0, _, _, _), (id1, name, kind, locked)) in before.iter().zip(after.iter()) {
            assert_eq!(id0, id1, "lane order and ids must not change on reload");
            let _ = name;
            let _ = kind;
            let _ = locked;
        }
        let a2 = after.iter().find(|(id, _, _, _)| id == "a2").unwrap();
        assert_eq!(a2.2, TrackKind::Audio);
        assert!(a2.3, "a locked lane must stay locked after reload");
        assert!(after.iter().any(|(id, _, k, _)| id == "v4" && *k == TrackKind::Video));
        assert!(after.iter().any(|(id, _, k, _)| id == "r2" && *k == TrackKind::Record));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn lane_lock_state_is_per_song_after_reload() {
        let d = tmpdir("lane-lock-isolation");
        let mut p = Project::new("Show");
        let main = p.active_folder_id.clone();
        let other = p.create_folder("Bài 2").unwrap();
        p.set_lane_locked_in(&main, "v1", true);
        p.set_lane_locked_in(&other, "v2", true);
        save_package(&d, &p).unwrap();
        let loaded = load_package(&d).unwrap();
        assert!(loaded.project.lane_locked_in(&main, "v1"));
        assert!(!loaded.project.lane_locked_in(&main, "v2"));
        assert!(loaded.project.lane_locked_in(&other, "v2"));
        assert!(!loaded.project.lane_locked_in(&other, "v1"),
                "a lock in one song must not leak into the same lane id elsewhere");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_document_without_lanes_gains_the_defaults_when_opened() {
        let d = tmpdir("nolanes");
        let mut p = Project::new("Show");
        p.folders[0].tracks.clear();
        save_package(&d, &p).unwrap();
        let loaded = load_package(&d).unwrap();
        assert_eq!(loaded.project.folders[0].tracks.len(), 5,
                   "the timeline would otherwise draw lanes the model does not have");
        std::fs::remove_dir_all(&d).ok();
    }
}

#[cfg(test)]
mod instance_persistence_tests {
    //! Round-trip of the v3 document, and the two isolation rules that the whole
    //! redesign exists for: a cue's appearances share only name/address/colour,
    //! and appearances never leak between songs.
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::instance::CueInstance;

    fn project() -> Project {
        let mut p = Project::new("Round trip");
        let mut c = Cue::new("q1", "OPENING");
        c.osc_address = "/composition/layers/1/clips/1/connect".into();
        c.color = "#4aa3e0".into();
        c.default_args = vec![OscArg::Int(7)];
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();

        let cue = p.cues.get("q1").unwrap().clone();
        // three appearances, deliberately with different starts, lengths and lanes
        for (id, start, dur, track) in [("i1", 0u64, 90u64, "v3"), ("i2", 600, 150, "v2"), ("i3", 1200, 60, "r1")] {
            let mut inst = CueInstance::from_cue(id, &cue, start, track);
            inst.duration_frames = dur;
            p.add_instance(inst).unwrap();
        }
        // a second song with its own copy of the cue
        p.add_folder("b2", "Bài 2").unwrap();
        let copy = p.copy_cue_to_folder("q1", "b2", "q1-copy").unwrap();
        let c2 = p.cues.get(&copy).unwrap().clone();
        p.add_instance(CueInstance::from_cue("j1", &c2, 300, "v1")).unwrap();
        p
    }

    #[test]
    fn instances_survive_a_save_and_reload() {
        let dir = std::env::temp_dir().join(format!("hs-inst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = project();
        save_package(&dir, &src).unwrap();
        let back = load_package(&dir).unwrap().project;
        assert_eq!(back.instances.len(), src.instances.len());
        for (id, want) in &src.instances {
            let got = back.instances.get(id).expect("instance must survive");
            assert_eq!(got.start_frame, want.start_frame, "start of {id}");
            assert_eq!(got.duration_frames, want.duration_frames, "length of {id}");
            assert_eq!(got.track, want.track, "lane of {id}");
            assert_eq!(got.cue_id, want.cue_id);
            assert_eq!(got.folder_id, want.folder_id);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn independent_lengths_survive_the_round_trip() {
        let dir = std::env::temp_dir().join(format!("hs-len-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_package(&dir, &project()).unwrap();
        let back = load_package(&dir).unwrap().project;
        assert_eq!(back.instances["i1"].duration_frames, 90);
        assert_eq!(back.instances["i2"].duration_frames, 150);
        assert_eq!(back.instances["i3"].duration_frames, 60);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appearances_stay_inside_their_song_after_reload() {
        let dir = std::env::temp_dir().join(format!("hs-songs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_package(&dir, &project()).unwrap();
        let back = load_package(&dir).unwrap().project;
        assert_eq!(back.instances_of_folder("main").len(), 3);
        assert_eq!(back.instances_of_folder("b2").len(), 1);
        // and the two cue definitions are separate objects
        assert_ne!(back.cues["q1"].id, back.cues["q1-copy"].id);
        assert_eq!(back.cues["q1-copy"].folder_id.as_deref(), Some("b2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_a_copy_after_reload_leaves_the_original_alone() {
        let dir = std::env::temp_dir().join(format!("hs-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_package(&dir, &project()).unwrap();
        let mut back = load_package(&dir).unwrap().project;
        back.cues.get_mut("q1-copy").unwrap().name = "RENAMED".into();
        assert_eq!(back.cues["q1"].name, "OPENING");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_song_colour_round_trips_and_does_not_touch_cues() {
        let dir = std::env::temp_dir().join(format!("hs-col-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut src = project();
        src.set_folder_color("b2", "#f24d45").unwrap();
        save_package(&dir, &src).unwrap();
        let back = load_package(&dir).unwrap().project;
        let b2 = back.folders.iter().find(|f| f.id == "b2").unwrap();
        assert_eq!(b2.color, "#f24d45");
        assert_eq!(back.cues["q1"].color, "#4aa3e0", "a song colour must not repaint cues");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_default_duration_is_the_cue_default_not_a_shared_length() {
        let p = project();
        assert_eq!(p.cues["q1"].default_duration_frames, 90);
        // each appearance kept what it was born with
        assert_eq!(p.instances["i2"].duration_frames, 150);
    }

    #[test]
    fn a_saved_document_never_writes_legacy_timeline_fields_on_a_cue() {
        let dir = std::env::temp_dir().join(format!("hs-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_package(&dir, &project()).unwrap();
        let raw = std::fs::read_to_string(dir.join("project.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let cue = v["cues"].get("q1").unwrap();
        for gone in ["trigger_frame", "placed"] {
            assert!(cue.get(gone).is_none(),
                    "a cue must not carry the legacy {gone:?} field any more");
        }
        assert!(v["instances"].is_object(), "instances are their own table");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_document_claims_the_current_schema() {
        let dir = std::env::temp_dir().join(format!("hs-ver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_package(&dir, &project()).unwrap();
        let raw = std::fs::read_to_string(dir.join("project.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        // Read the constant rather than a literal: the point of the test is that the
        // file and the binary agree, which a hard-coded number cannot prove.
        assert_eq!(v["schema_version"], crate::model::project::SCHEMA_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_v3_document_that_routed_nowhere_is_given_every_output() {
        // v3 created every cue with `osc_out_ids: []`, which meant "send nowhere".
        // That was the old default, not a choice, so v4 resets it.
        let mut v3 = serde_json::to_value(crate::model::Project::new("t")).unwrap();
        v3["schema_version"] = serde_json::json!(3);
        v3["cues"] = serde_json::json!({
            "c1": {
                "id": "c1", "name": "Cue", "osc_address": "/a",
                "color": "#46f0b0", "osc_out_ids": [],
            },
        });
        let loaded = migrate(v3).unwrap();
        let c = loaded.project.cues.get("c1").unwrap();
        assert_eq!(c.osc_out_ids, None, "None follows every connected output");
    }

    #[test]
    fn an_explicit_narrowing_survives_the_v4_step() {
        // The operator unticked all but one machine: that list is a decision and
        // must not be widened by the migration.
        let mut v3 = serde_json::to_value(crate::model::Project::new("t")).unwrap();
        v3["schema_version"] = serde_json::json!(3);
        v3["cues"] = serde_json::json!({
            "c1": { "id": "c1", "name": "Cue", "osc_address": "/a", "osc_out_ids": ["out2"] },
        });
        let loaded = migrate(v3).unwrap();
        assert_eq!(loaded.project.cues.get("c1").unwrap().osc_out_ids, Some(vec!["out2".into()]));
    }

    #[test]
    fn a_deliberate_send_nowhere_survives_a_reload() {
        // At v4 an empty list is a real choice, so loading the document again must
        // not widen it. This is the guard against the migration re-running.
        let mut p = crate::model::Project::new("t");
        let mut c = crate::model::cue::Cue::new("c1", "Cue");
        c.osc_address = "/a".into();
        c.folder_id = Some("main".into());
        c.osc_out_ids = Some(Vec::new());
        p.cues.insert("c1".into(), c);

        let saved = serde_json::to_value(&p).unwrap();
        assert_eq!(saved["schema_version"], crate::model::project::SCHEMA_VERSION);
        let loaded = migrate(saved).unwrap();
        assert_eq!(loaded.project.cues.get("c1").unwrap().osc_out_ids, Some(Vec::new()),
            "an operator's explicit \"nowhere\" must not decay back to \"everywhere\"");
    }

    #[test]
    fn a_v2_document_gains_instances_without_losing_its_cues() {
        // The exact shape v2 wrote: a placed cue on the timeline, plus an audio clip.
        let v2 = serde_json::json!({
            "schema_version": 2,
            "name": "old",
            "active_folder_id": "main",
            "rate": { "num": 30, "den": 1 },
            "folders": [{ "id": "main", "name": "Chính", "color": "", "offset_frames": 0,
                          "children": ["c1"],
                          "tracks": [
                            {"id":"v3","name":"V3","kind":"video"},
                            {"id":"v2","name":"V2","kind":"video"},
                            {"id":"v1","name":"V1","kind":"video"},
                            {"id":"a1","name":"A1","kind":"audio"}
                          ]}],
            "cues": {
                "c1": { "id":"c1","name":"Old","protocol":"osc","mode":"hold",
                        "osc_address":"/old","args":[{"type":"int","value":1}],
                        "enabled":true,"duration_frames":45,"trigger_frame":300,
                        "color":"","placed":true,"folder_id":"main" }
            },
            "clips": {
                "a1": { "id":"a1","track":"a1","start_frame":0,"duration_frames":900,
                        "media_id":"m1","audio_offset_secs":12.0 }
            },
            "media": [{ "id":"m1","name":"x.wav","relative_path":"media/x.wav",
                        "duration_secs":60.0,"sample_rate":44100 }]
        });
        let loaded = migrate(v2).unwrap();
        let p = loaded.project;
        assert_eq!(loaded.migrated_from, Some(2));
        let inst = p.instances.values().find(|i| i.cue_id == "c1").expect("placed cue kept");
        assert_eq!(inst.start_frame, 300, "the trigger frame becomes the appearance start");
        assert_eq!(inst.duration_frames, 45);
        assert_eq!(inst.mode, CueMode::Hold, "the instance keeps the cue's old mode");
        let clip = p.clips.get("a1").expect("audio clip kept");
        assert_eq!(clip.source_in_secs, 12.0);
        assert_eq!(clip.folder_id.as_deref(), Some("main"));
        assert!(clip.source_out_secs.is_some());
    }
}

#[cfg(test)]
mod acceptance_migration_tests {
    //! §14: the v1 → v2 → v3 chain must not lose a cue, duplicate an appearance,
    //! shift a position, misplace a folder or corrupt an audio range.
    use super::*;

    fn v1_doc(placed: bool, trigger: u64) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "name": "legacy",
            "rate": {"num": 30, "den": 1},
            "drop_frame": false,
            "offset_frames": 0,
            "active_folder_id": "main",
            "folders": [{ "id": "main", "name": "Chính", "color": "",
                          "offset_frames": 0, "children": [], "tracks": [] }],
            "cues": {
                "cue-1": {
                    "id": "cue-1", "name": "Legacy", "protocol": "osc",
                    "mode": "trigger", "osc_address": "/legacy",
                    "args": [{"type": "int", "value": 5}],
                    "enabled": true, "duration_frames": 60,
                    "trigger_frame": trigger, "color": "#112233", "placed": placed
                }
            },
            "clips": {},
            "media": []
        })
    }

    #[test]
    fn a_placed_v1_cue_becomes_one_appearance_at_its_original_frame() {
        let p = migrate(v1_doc(true, 450)).unwrap().project;
        assert_eq!(p.cues.len(), 1, "no cue may be lost in migration");
        let insts = p.instances_of_cue("cue-1");
        assert_eq!(insts.len(), 1, "exactly one appearance, never duplicated");
        assert_eq!(insts[0].start_frame, 450, "the position must not shift");
        assert_eq!(insts[0].duration_frames, 60, "the length carries over");
        assert_eq!(insts[0].args, vec![crate::model::cue::OscArg::Int(5)],
                   "the payload carries over to the appearance");
    }

    #[test]
    fn an_unplaced_v1_cue_stays_off_the_timeline() {
        let p = migrate(v1_doc(false, 0)).unwrap().project;
        assert_eq!(p.cues.len(), 1);
        assert!(p.instances.is_empty(), "a cue that was never placed must not appear");
    }

    #[test]
    fn a_v1_cue_without_a_folder_is_adopted_by_the_first_song() {
        let p = migrate(v1_doc(true, 10)).unwrap().project;
        let cue = &p.cues["cue-1"];
        assert!(cue.folder_id.is_some(), "an orphaned cue must be adopted, not dropped");
        let owner = cue.folder_id.clone().unwrap();
        assert!(p.folders.iter().any(|f| f.id == owner));
        assert_eq!(p.instances.values().next().unwrap().folder_id, owner,
                   "the appearance must live in the same song as its cue");
        p.validate().unwrap();
    }

    #[test]
    fn an_audio_clip_keeps_its_range_and_gains_a_song() {
        let doc = serde_json::json!({
            "schema_version": 2,
            "name": "audio",
            "active_folder_id": "main",
            "rate": {"num": 30, "den": 1},
            "folders": [{"id":"main","name":"Chính","children":[],"tracks":[
                {"id":"v1","name":"V1","kind":"video"},
                {"id":"a1","name":"A1","kind":"audio"}]}],
            "cues": {},
            "clips": {
                "a1c": {"id":"a1c","track":"a1","start_frame":240,"duration_frames":900,
                        "media_id":"m1","audio_offset_secs":12.5}
            },
            "media": [{"id":"m1","name":"Em.mp3","relative_path":"media/em.mp3",
                       "duration_secs":180.0,"sample_rate":44100}]
        });
        let p = migrate(doc).unwrap().project;
        let c = p.clips.get("a1c").expect("the audio appearance must survive");
        assert_eq!(c.start_frame, 240, "timeline position must not shift");
        assert_eq!(c.source_in_secs, 12.5, "source in must be preserved");
        assert!((c.source_out_secs.unwrap() - (12.5 + 30.0)).abs() < 1e-6,
                "source out is derived from the old duration");
        assert_eq!(c.folder_id.as_deref(), Some("main"), "audio joins a song");
        p.validate().unwrap();
    }

    #[test]
    fn a_duplicated_cue_clip_does_not_mint_a_second_appearance() {
        let doc = serde_json::json!({
            "schema_version": 2,
            "name": "dupe",
            "active_folder_id": "main",
            "rate": {"num": 30, "den": 1},
            "folders": [{"id":"main","name":"Chính","children":["c1"],"tracks":[
                {"id":"v1","name":"V1","kind":"video"}]}],
            "cues": {
                "c1": {"id":"c1","name":"X","protocol":"osc","mode":"trigger",
                       "osc_address":"/x","args":[],"enabled":true,
                       "duration_frames":30,"trigger_frame":100,"color":"",
                       "placed":true,"folder_id":"main"}
            },
            "clips": {
                "dup": {"id":"dup","track":"v1","start_frame":100,"duration_frames":30,
                        "cue_id":"c1"}
            },
            "media": []
        });
        let p = migrate(doc).unwrap().project;
        assert_eq!(p.instances_of_cue("c1").len(), 1,
                   "the same (cue, start) stated twice must merge into one appearance");
        p.validate().unwrap();
    }

    #[test]
    fn a_clip_at_another_start_stays_a_separate_appearance() {
        let doc = serde_json::json!({
            "schema_version": 2,
            "name": "two",
            "active_folder_id": "main",
            "rate": {"num": 30, "den": 1},
            "folders": [{"id":"main","name":"Chính","children":["c1"],"tracks":[
                {"id":"v1","name":"V1","kind":"video"}]}],
            "cues": {
                "c1": {"id":"c1","name":"X","protocol":"osc","mode":"trigger",
                       "osc_address":"/x","args":[],"enabled":true,
                       "duration_frames":30,"trigger_frame":100,"color":"",
                       "placed":true,"folder_id":"main"}
            },
            "clips": {
                "c2": {"id":"c2","track":"v2","start_frame":700,"duration_frames":60,
                       "cue_id":"c1"}
            },
            "media": []
        });
        let p = migrate(doc).unwrap().project;
        let insts = p.instances_of_cue("c1");
        assert_eq!(insts.len(), 2, "a different start is a genuinely different appearance");
        assert_eq!(insts[0].start_frame, 100);
        assert_eq!(insts[1].start_frame, 700);
        assert_eq!(insts[1].duration_frames, 60);
    }

    #[test]
    fn the_whole_v1_to_v3_chain_reports_where_it_came_from() {
        let loaded = migrate(v1_doc(true, 0)).unwrap();
        assert_eq!(loaded.migrated_from, Some(1));
        assert_eq!(loaded.project.schema_version, SCHEMA_VERSION);
    }
}
