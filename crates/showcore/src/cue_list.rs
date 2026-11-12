//! Reusable cue lists.
//!
//! A list is a *definition* snapshot: the cue names, addresses, colours and the
//! defaults a new appearance would inherit. It deliberately holds **no**
//! appearances, positions or lanes, because those belong to a song's timeline and
//! would be meaningless — or actively wrong — when carried into another show.
//!
//! Lists live in the application data directory rather than inside a project, so
//! the same set can seed many shows. Loading a list copies into the target song:
//! the list itself is never modified by anything that happens afterwards.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::cue::{Cue, CueMode, OscArg, Protocol};
use crate::model::project::Project;

pub const FORMAT: &str = "hs-cue-list";
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueTemplate {
    pub name: String,
    #[serde(default)]
    pub osc_address: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub default_args: Vec<OscArg>,
    #[serde(default)]
    pub default_mode: CueMode,
    #[serde(default = "yes")]
    pub default_enabled: bool,
    #[serde(default)]
    pub default_protocol: Protocol,
    /// Seconds, not frames: a list may be loaded into a show running at a
    /// different rate, so a stored frame count would drift.
    #[serde(default = "three")]
    pub default_duration_secs: f64,
}

fn yes() -> bool { true }
fn three() -> f64 { 3.0 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueList {
    pub format: String,
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub cues: Vec<CueTemplate>,
}

impl CueList {
    /// Capture a song's cue list.
    ///
    /// `fps` converts each cue's default length to seconds so the list is
    /// rate-independent.
    pub fn from_project(project: &Project, folder_id: &str, name: &str, created_at: &str) -> Self {
        let fps = project.rate.as_f64().max(1.0);
        let folder = project.folders.iter().find(|f| f.id == folder_id);
        let ids: Vec<String> = folder.map(|f| f.children.clone()).unwrap_or_default();
        let mut cues: Vec<CueTemplate> = ids.iter()
            .filter_map(|id| project.cues.get(id))
            .map(|c| CueTemplate {
                name: c.name.clone(),
                osc_address: c.osc_address.clone(),
                color: c.color.clone(),
                default_args: c.default_args.clone(),
                default_mode: c.default_mode,
                default_enabled: c.default_enabled,
                default_protocol: c.default_protocol,
                default_duration_secs: c.default_duration_frames as f64 / fps,
            })
            .collect();
        // A cue that lives in the song but is not in its child order still belongs
        // to it; include those too so nothing is silently dropped.
        if cues.len() < project.cues.values().filter(|c| c.folder_id.as_deref() == Some(folder_id)).count() {
            cues = project.cues.values()
                .filter(|c| c.folder_id.as_deref() == Some(folder_id))
                .map(|c| CueTemplate {
                    name: c.name.clone(),
                    osc_address: c.osc_address.clone(),
                    color: c.color.clone(),
                    default_args: c.default_args.clone(),
                    default_mode: c.default_mode,
                    default_enabled: c.default_enabled,
                    default_protocol: c.default_protocol,
                    default_duration_secs: c.default_duration_frames as f64 / fps,
                })
                .collect();
        }
        CueList {
            format: FORMAT.to_string(),
            version: VERSION,
            name: name.to_string(),
            created_at: created_at.to_string(),
            cues,
        }
    }

    /// Copy the list into a song, minting fresh ids.
    ///
    /// Returns the new cue ids. Nothing is placed on any timeline: the caller (or
    /// the operator) decides that separately, exactly as with "+ Cue".
    pub fn load_into(&self, project: &mut Project, folder_id: &str, id_prefix: &str) -> Result<Vec<String>, String> {
        if self.format != FORMAT {
            return Err(format!("not a cue list (format {:?})", self.format));
        }
        let fps = project.rate.as_f64().max(1.0);
        let mut ids = Vec::new();
        for (i, t) in self.cues.iter().enumerate() {
            let id = format!("{id_prefix}-{i}");
            let mut c = Cue::new(&id, &t.name);
            c.osc_address = t.osc_address.clone();
            c.color = t.color.clone();
            c.default_args = t.default_args.clone();
            c.default_mode = t.default_mode;
            c.default_enabled = t.default_enabled;
            c.default_protocol = t.default_protocol;
            c.default_duration_frames = ((t.default_duration_secs * fps).round() as u64).max(1);
            project.add_cue_to_folder(c, folder_id).map_err(|e| e.to_string())?;
            ids.push(id);
        }
        Ok(ids)
    }
}

fn dir(root: &Path) -> PathBuf { root.join("cue-lists") }

/// Make a filesystem-safe slug from a display name.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_alphanumeric() { out.extend(ch.to_lowercase()); }
        else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with('-') { out.push('-'); }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() { "cue-list".to_string() } else { trimmed }
}

pub fn save(root: &Path, list: &CueList) -> Result<PathBuf, String> {
    let d = dir(root);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let path = d.join(format!("{}.json", slug(&list.name)));
    let body = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    // Write beside the target and rename, so a crash cannot truncate an existing
    // list the operator still relies on.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn list_all(root: &Path) -> Vec<CueList> {
    let d = dir(root);
    let Ok(rd) = std::fs::read_dir(&d) else { return Vec::new() };
    let mut out: Vec<CueList> = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") { continue; }
        if let Ok(body) = std::fs::read_to_string(&p) {
            if let Ok(mut l) = serde_json::from_str::<CueList>(&body) {
                if l.format != FORMAT { continue; }
                if l.version > VERSION { continue; }
                if l.name.is_empty() {
                    l.name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("cue-list").to_string();
                }
                out.push(l);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

pub fn load(root: &Path, name: &str) -> Result<CueList, String> {
    let path = dir(root).join(format!("{}.json", slug(name)));
    let body = std::fs::read_to_string(&path).map_err(|e| format!("{path:?}: {e}"))?;
    let list: CueList = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if list.format != FORMAT { return Err("not a cue list".into()); }
    if list.version > VERSION { return Err(format!("cue list version {} is newer", list.version)); }
    Ok(list)
}

pub fn delete(root: &Path, name: &str) -> Result<(), String> {
    let path = dir(root).join(format!("{}.json", slug(name)));
    std::fs::remove_file(&path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::Cue;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hs-cuelist-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn song_with_cues() -> Project {
        let mut p = Project::new("t");
        for (id, name, addr, dur) in [
            ("q1", "OPENING", "/layer/1", 90u64),
            ("q2", "Blackout", "", 45),
            ("q3", "Đèn sân khấu", "/layer/3", 150),
        ] {
            let mut c = Cue::new(id, name);
            c.osc_address = addr.into();
            c.default_duration_frames = dur;
            c.folder_id = Some("main".into());
            p.add_cue_to_folder(c, "main").unwrap();
        }
        p
    }

    #[test]
    fn a_list_captures_definitions_and_no_appearances() {
        let mut p = song_with_cues();
        let cue = p.cues.get("q1").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i1", &cue, 500, "v2")).unwrap();

        let list = CueList::from_project(&p, "main", "Opening Cues", "2026-11-12");
        assert_eq!(list.cues.len(), 3);
        assert_eq!(list.cues[0].name, "OPENING");
        assert_eq!(list.cues[0].osc_address, "/layer/1");
        assert_eq!(list.cues[0].default_duration_secs, 3.0);
        // Nothing about the appearance may be captured: a position in one song is
        // meaningless in another.
        let json = serde_json::to_string(&list).unwrap();
        assert!(!json.contains("start_frame"), "a list must not carry timeline positions");
        assert!(!json.contains("track"), "a list must not carry lanes");
    }

    #[test]
    fn a_list_round_trips_through_disk() {
        let root = tmp("rt");
        let p = song_with_cues();
        let list = CueList::from_project(&p, "main", "Opening Cues", "2026-11-12");
        save(&root, &list).unwrap();
        let back = load(&root, "Opening Cues").unwrap();
        assert_eq!(back, list);
        assert_eq!(list_all(&root).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn loading_into_another_song_creates_independent_cues() {
        let root = tmp("load");
        let mut p = song_with_cues();
        let list = CueList::from_project(&p, "main", "Opening", "now");
        save(&root, &list).unwrap();

        p.add_folder("b2", "Bài 2").unwrap();
        let before_instances = p.instances.len();
        let loaded = load(&root, "Opening").unwrap();
        let ids = loaded.load_into(&mut p, "b2", "cl").unwrap();

        assert_eq!(ids.len(), 3);
        assert_eq!(p.instances.len(), before_instances,
                   "loading a list must not place anything on a timeline");
        for id in &ids {
            let c = p.cues.get(id).expect("loaded cue exists");
            assert_eq!(c.folder_id.as_deref(), Some("b2"));
        }
        // The originals are untouched and still separate objects.
        assert_eq!(p.cues["q1"].name, "OPENING");
        assert_eq!(p.cues["q1"].folder_id.as_deref(), Some("main"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn editing_after_a_load_does_not_touch_the_saved_list() {
        let root = tmp("indep");
        let mut p = song_with_cues();
        let list = CueList::from_project(&p, "main", "Opening", "now");
        save(&root, &list).unwrap();
        let mut loaded = load(&root, "Opening").unwrap();
        let ids = loaded.load_into(&mut p, "main", "c2").unwrap();
        p.cues.get_mut(&ids[0]).unwrap().name = "RENAMED".into();

        let again = load(&root, "Opening").unwrap();
        assert_eq!(again.cues[0].name, "OPENING",
                   "the list on disk must be immune to edits made after loading");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn loading_twice_produces_two_separate_sets() {
        let root = tmp("twice");
        let mut p = song_with_cues();
        let list = CueList::from_project(&p, "main", "Opening", "now");
        save(&root, &list).unwrap();
        let l = load(&root, "Opening").unwrap();
        let a = l.load_into(&mut p, "main", "a").unwrap();
        let b = l.load_into(&mut p, "main", "b").unwrap();
        assert_eq!(a.len(), 3);
        assert_eq!(b.len(), 3);
        for (x, y) in a.iter().zip(b.iter()) {
            assert_ne!(x, y, "ids must not collide");
            assert_eq!(p.cues[x].name, p.cues[y].name);
        }
    }

    #[test]
    fn the_duration_survives_a_rate_change_between_shows() {
        let root = tmp("rate");
        let mut p = song_with_cues();
        p.rate = crate::time::Rate::new(30, 1);
        let list = CueList::from_project(&p, "main", "Opening", "now");
        save(&root, &list).unwrap();

        // a new show at 25 fps
        let mut q = Project::new("other");
        q.rate = crate::time::Rate::new(25, 1);
        let l = load(&root, "Opening").unwrap();
        let target = q.active_folder_id.clone();
        let ids = l.load_into(&mut q, &target, "x").unwrap();
        assert_eq!(q.cues[&ids[0]].default_duration_frames, 75, "3 s at 25 fps");
        assert_eq!(q.cues[&ids[2]].default_duration_frames, 125, "5 s at 25 fps");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn vietnamese_names_survive_the_slug_and_the_round_trip() {
        let root = tmp("vi");
        let p = song_with_cues();
        let list = CueList::from_project(&p, "main", "Đèn sân khấu", "now");
        assert_eq!(list.cues[2].name, "Đèn sân khấu");
        save(&root, &list).unwrap();
        let back = load(&root, "Đèn sân khấu").unwrap();
        assert_eq!(back.cues[2].name, "Đèn sân khấu");
        assert_eq!(slug("Đèn sân khấu"), "đèn-sân-khấu", "letters survive, spaces become dashes");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_corrupt_file_is_skipped_rather_than_failing_the_whole_list() {
        let root = tmp("corrupt");
        let p = song_with_cues();
        save(&root, &CueList::from_project(&p, "main", "Good", "now")).unwrap();
        std::fs::write(dir(&root).join("bad.json"), "{ not json").unwrap();
        let all = list_all(&root);
        assert_eq!(all.len(), 1, "one unreadable file must not hide the good ones");
        assert_eq!(all[0].name, "Good");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_foreign_file_is_rejected() {
        let root = tmp("foreign");
        std::fs::create_dir_all(dir(&root)).unwrap();
        std::fs::write(dir(&root).join("x.json"), r#"{"format":"other","version":1,"name":"x","cues":[]}"#).unwrap();
        assert!(list_all(&root).is_empty());
        assert!(load(&root, "x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_newer_list_version_is_refused_rather_than_misread() {
        let root = tmp("newer");
        std::fs::create_dir_all(dir(&root)).unwrap();
        let body = serde_json::json!({
            "format": FORMAT, "version": VERSION + 1, "name": "future", "cues": []
        });
        std::fs::write(dir(&root).join("future.json"), body.to_string()).unwrap();
        assert!(load(&root, "future").is_err(), "a future format must not be guessed at");
        assert!(list_all(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deleting_removes_only_the_named_list() {
        let root = tmp("del");
        let p = song_with_cues();
        save(&root, &CueList::from_project(&p, "main", "One", "now")).unwrap();
        save(&root, &CueList::from_project(&p, "main", "Two", "now")).unwrap();
        delete(&root, "One").unwrap();
        let all = list_all(&root);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "Two");
        let _ = std::fs::remove_dir_all(&root);
    }
}
