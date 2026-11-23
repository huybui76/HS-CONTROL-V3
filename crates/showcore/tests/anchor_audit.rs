use showcore::model::instance::CueInstance;
use showcore::time::Rate;
use showcore::{Cue, Project};
use std::process::Command;

#[test]
fn lists_v7_and_v8_anchors_without_rewriting_packages() {
    let mut project = Project::new("Fixture");
    project.rate = Rate::FPS_29_97;
    project.drop_frame = true;
    project.osc_outputs[0].enabled = true;
    let mut cue = Cue::new("clip", "Intro");
    cue.smpte_frame = Some(1800);
    cue.osc_address = "/clip".into();
    project.add_cue_to_folder(cue, "main").unwrap();
    let block = CueInstance::from_cue("block", &project.cues["clip"], 100, "v1");
    project.add_instance(block).unwrap();
    let mut disabled = Cue::new("disabled", "Disabled");
    disabled.smpte_frame = Some(120);
    disabled.osc_out_ids = Some(vec![]);
    project.add_cue_to_folder(disabled, "main").unwrap();

    for schema in [7, 8] {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("project.json");
        let mut raw = serde_json::to_value(&project).unwrap();
        raw["schema_version"] = schema.into();
        let original = serde_json::to_vec(&raw).unwrap();
        std::fs::write(&manifest, &original).unwrap();

        let result = Command::new(env!("CARGO_BIN_EXE_list_smpte_anchors"))
            .arg(dir.path()).output().unwrap();
        assert!(result.status.success(), "{:?}", result);
        let rows: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        let active = &rows[0];
        assert_eq!(active["cue_id"], "clip");
        assert_eq!(active["smpte"], "00:01:00;02");
        assert_eq!(active["lanes"], serde_json::json!(["V1"]));
        assert_eq!(active["address"], "/clip");
        assert_eq!(active["active"], true);
        assert_eq!(rows[1]["active"], false);
        assert_eq!(std::fs::read(manifest).unwrap(), original);
    }
}
