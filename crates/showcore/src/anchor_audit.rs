use crate::model::project::Project;
use crate::time::frames_to_timecode;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub struct AnchorRow {
    pub cue_id: String,
    pub song: String,
    pub lanes: Vec<String>,
    pub name: String,
    pub frame: u64,
    pub smpte: String,
    pub mode: &'static str,
    pub address: String,
    pub outputs: Vec<String>,
    pub active: bool,
}

/// Audit cue definitions independently of transport and output mode.
pub fn list(project: &Project) -> Vec<AnchorRow> {
    let mut lanes_by_cue = BTreeMap::<_, BTreeSet<_>>::new();
    for instance in project.instances.values() {
        lanes_by_cue.entry(instance.cue_id.as_str()).or_default().insert(instance.track.as_str());
    }
    project.cues.values().filter_map(|cue| {
        let frame = cue.smpte_frame?;
        let folder = project.folders.iter().find(|f| Some(f.id.as_str()) == cue.folder_id.as_deref());
        let lanes = lanes_by_cue.get(cue.id.as_str()).into_iter().flatten().map(|id| {
            folder.and_then(|f| f.tracks.iter().find(|t| t.id == *id))
                .map_or_else(|| (*id).to_owned(), |t| t.name.clone())
        }).collect();
        let outputs: Vec<_> = project.osc_outputs.iter()
            .filter(|output| output.enabled && cue.routes_to(&output.id))
            .map(|output| format!("{} ({}:{})", output.name, output.host, output.port))
            .collect();
        Some(AnchorRow {
            cue_id: cue.id.clone(),
            song: folder.map_or_else(|| cue.folder_id.clone().unwrap_or_default(), |f| f.name.clone()),
            lanes,
            name: cue.name.clone(),
            frame,
            smpte: frames_to_timecode(frame, project.rate, project.drop_frame)
                .map_or_else(|_| frame.to_string(), |value| value.to_string()),
            mode: cue.default_mode.as_str(),
            address: cue.osc_address.clone(),
            active: folder.is_some() && cue.default_enabled && cue.targets_something()
                && frame >= project.song_offset(cue.folder_id.as_deref().unwrap_or_default()) && !outputs.is_empty(),
            outputs,
        })
    }).collect()
}
