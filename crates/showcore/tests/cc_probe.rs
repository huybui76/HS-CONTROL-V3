use showcore::midi_record::*;
use showcore::model::midi_capture::*;
use showcore::model::Project;
use showcore::record::{Gesture, GesturePhase};

fn g(k: &MidiControlKey, start: u64, v: u8) -> Gesture {
    Gesture { key: k.clone(), channel: 1, kind: k.kind, phase: GesturePhase::Press,
              start_frame: start, duration_frames: 30, value_start: v, value_end: v }
}

#[test]
fn two_songs_cc() {
    let mut p = Project::new("t");
    let song_a = p.active_folder_id.clone();
    let k40 = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 40);
    let k41 = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 41);
    apply(&mut p, &song_a, &g(&k40, 0, 100)).unwrap();
    apply(&mut p, &song_a, &g(&k41, 0, 100)).unwrap();
    println!("--- song A");
    for c in p.cues.values() { println!("cue {} track={:?}", c.name, c.midi_track); }

    let song_b = p.create_folder("Bài 2").unwrap();
    apply(&mut p, &song_b, &g(&k40, 0, 100)).unwrap();
    apply(&mut p, &song_b, &g(&k41, 0, 100)).unwrap();
    println!("--- song B ({song_b})");
    for c in p.cues.values().filter(|c| c.folder_id.as_deref() == Some(song_b.as_str())) {
        println!("cue {} track={:?}", c.name, c.midi_track);
    }
    for i in p.instances.values().filter(|i| i.folder_id == song_b) {
        println!("block {} track={} cue={}", i.id, i.track, i.cue_id);
    }
    let fb = p.folders.iter().find(|f| f.id == song_b).unwrap();
    println!("lanes: {:?}", fb.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>());
}
