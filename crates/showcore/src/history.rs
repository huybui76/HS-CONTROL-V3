//! Undo/redo built on project snapshots with gesture coalescing.
//!
//! The reference coalesces continuous gestures with a 900 ms debounce and only
//! commits a snapshot when the document actually changed. That behaviour is
//! preserved here, but the diff test is explicit rather than relying on
//! reference equality, so a no-op edit cannot consume an undo slot.

use std::time::{Duration, Instant};

use crate::model::project::Project;

/// Default coalescing window, matching the reference's 900 ms.
pub const COALESCE_MS: u64 = 900;

/// The parts of a project that undo/redo covers. Everything else (rate, offsets,
/// panel layout) is either not an edit or is restored by the snapshot anyway.
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    project: Project,
    split: Option<[String; 2]>,
}

impl Snapshot {
    fn capture(p: &Project, split: Option<[String; 2]>) -> Self {
        let mut project = p.performance_view();
        // An explicit split is undoable even on the recording layer. Only
        // capture its two IDs, so later unrelated recordings always survive.
        if let Some(ids) = &split {
            for id in ids {
                if let Some(block) = p.instances.get(id) {
                    project.instances.insert(id.clone(), block.clone());
                }
            }
        }
        Self { project, split }
    }

    fn restore(mut self, current: &Project) -> Project {
        let saved = self.split.map(|ids| ids.map(|id| {
            let block = self.project.instances.remove(&id);
            (id, block)
        }));
        self.project.absorb_performance(current);
        if let Some(blocks) = saved {
            for (id, block) in blocks {
                self.project.instances.remove(&id);
                if let Some(block) = block.filter(|b| self.project.cues.contains_key(&b.cue_id)) {
                    self.project.instances.insert(id, block);
                }
            }
        }
        self.project
    }
}

pub struct History {
    undo: Vec<Snapshot>,
    /// Snapshots that were undone, newest last.
    redo: Vec<Snapshot>,
    /// Snapshot taken at the start of the current gesture, not yet committed.
    pending: Option<Snapshot>,
    last_edit: Option<Instant>,
    coalesce: Duration,
    /// Hard cap so a long show session cannot grow memory without bound.
    max_depth: usize,
    pub commits: u64,
    pub coalesced: u64,
}

impl History {
    pub fn new() -> Self {
        History {
            undo: Vec::new(),
            redo: Vec::new(),
            pending: None,
            last_edit: None,
            coalesce: Duration::from_millis(COALESCE_MS),
            max_depth: 200,
            commits: 0,
            coalesced: 0,
        }
    }

    pub fn with_coalesce_ms(ms: u64) -> Self {
        let mut h = Self::new();
        h.coalesce = Duration::from_millis(ms);
        h
    }

    pub fn set_max_depth(&mut self, n: usize) { self.max_depth = n.max(1); }

    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
    pub fn depth(&self) -> usize { self.undo.len() }

    /// Begin a gesture. The first call captures the pre-edit state; subsequent
    /// calls inside the coalescing window reuse it, so a drag becomes one undo.
    pub fn begin_edit(&mut self, before: &Project) {
        let now = Instant::now();
        let within = self
            .last_edit
            .map(|t| now.duration_since(t) < self.coalesce)
            .unwrap_or(false);
        if self.pending.is_none() {
            self.pending = Some(Snapshot::capture(before, None));
        } else if within {
            self.coalesced += 1;
        }
        self.last_edit = Some(now);
    }

    /// Start a fresh gesture, discarding any snapshot still pending.
    ///
    /// A drag closes its gesture with an explicit commit. If that command never
    /// arrives (a lost pointer, a refused edit), the pending snapshot would
    /// otherwise be adopted by the NEXT unrelated edit and merge two gestures into
    /// one undo step. Ordinary edits therefore start fresh; only the frames of a
    /// drag reuse the snapshot already pending.
    pub fn begin_new_edit(&mut self, before: &Project) {
        self.pending = Some(Snapshot::capture(before, None));
        self.last_edit = Some(Instant::now());
    }

    pub fn begin_split(&mut self, before: &Project, left: &str, right: &str) {
        self.pending = Some(Snapshot::capture(before, Some([left.into(), right.into()])));
    }

    /// Commit the gesture if the project actually changed.
    ///
    /// Returns true when a new undo entry was pushed.
    pub fn commit(&mut self, after: &Project) -> bool {
        self.last_edit = Some(Instant::now());
        let Some(before) = self.pending.take() else { return false };
        if before.project == Snapshot::capture(after, before.split.clone()).project {
            // a no-op edit must not consume an undo slot
            return false;
        }
        self.undo.push(before);
        if self.undo.len() > self.max_depth {
            let excess = self.undo.len() - self.max_depth;
            self.undo.drain(0..excess);
        }
        self.redo.clear();
        self.commits += 1;
        true
    }

    /// True when a gesture is still open (a commit is expected).
    pub fn has_pending(&self) -> bool { self.pending.is_some() }

    /// Swap the current project for the previous state.
    ///
    /// `current` is pushed onto the redo stack so the operation is reversible.
    /// The caller supplies its current project and receives the one to adopt.
    pub fn undo(&mut self, current: &Project) -> Option<Project> {
        // A lock is an operator setting, never an undoable edit. Leave a
        // blocked entry on its stack so unlocking makes it available again.
        let snapshot = self.undo.last()?;
        let mut restored = snapshot.clone().restore(current);
        for folder in &mut restored.folders { folder.edit_locked = current.song_locked(&folder.id); }
        if !restored.preserves_locks(current) { return None; }
        let prev = self.undo.pop()?;
        // The redo entry must describe the *live* document, performance layer
        // included: redo restores structure and then merges recordings back, so a
        // snapshot without them would silently lose a take.
        self.redo.push(Snapshot::capture(current, prev.split.clone()));
        self.pending = None;
        self.last_edit = None;
        Some(restored)
    }

    pub fn redo(&mut self, current: &Project) -> Option<Project> {
        // A lock is an operator setting, never an undoable edit. Leave a
        // blocked entry on its stack so unlocking makes it available again.
        let snapshot = self.redo.last()?;
        let mut restored = snapshot.clone().restore(current);
        for folder in &mut restored.folders { folder.edit_locked = current.song_locked(&folder.id); }
        if !restored.preserves_locks(current) { return None; }
        let next = self.redo.pop()?;
        self.undo.push(Snapshot::capture(current, next.split.clone()));
        self.pending = None;
        self.last_edit = None;
        Some(restored)
    }

    /// Drop all history (new project / open project).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.pending = None;
        self.last_edit = None;
    }
}

impl Default for History {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::Cue;
    use crate::model::CueInstance;

    fn project_with_cue(id: &str) -> Project {
        let mut p = Project::new("t");
        p.add_cue(Cue::new(id, id)).unwrap();
        p
    }

    #[test]
    fn split_recorded_cue_keeps_envelope_and_undo_preserves_new_recordings() {
        use crate::model::instance::EnvPoint;
        let mut p = Project::new("split");
        let mut cue = Cue::new("q", "Opacity");
        cue.folder_id = Some(p.active_folder_id.clone());
        cue.auto_created = true;
        p.add_cue(cue.clone()).unwrap();
        let mut i = CueInstance::from_cue("a", &cue, 40, "v1");
        i.mode = crate::model::cue::CueMode::Float;
        i.duration_frames = 11;
        i.envelope = vec![EnvPoint::clamped(0,0), EnvPoint::clamped(10,1000)];
        i.recorded = true;
        p.add_instance(i.clone()).unwrap();
        let before = p.clone();
        let right = crate::edit::split_block(&mut p, "a", 44).unwrap();
        let mut h = History::new();
        h.begin_split(&before, "a", &right);
        assert!(h.commit(&p));
        assert_eq!(p.instances["a"].duration_frames, 4);
        assert_eq!(p.instances["a"].envelope[1], EnvPoint::clamped(3,300));
        assert_eq!(p.instances[&right].envelope, [EnvPoint::clamped(0,400),EnvPoint::clamped(6,1000)]);
        assert_eq!(p.instances[&right].duration_frames, 7);
        let mut later = i.clone();
        later.id = "later".into();
        later.start_frame = 100;
        p.add_instance(later.clone()).unwrap();
        let back = h.undo(&p).unwrap();
        assert_eq!(back.instances["a"], i);
        assert_eq!(back.instances["later"], later);
        assert!(!back.instances.contains_key(&right));
        assert_eq!(h.redo(&back).unwrap().instances, p.instances);
    }

    #[test]
    fn a_single_edit_is_undoable_and_redoable() {
        let mut h = History::new();
        let p0 = project_with_cue("a");
        h.begin_edit(&p0);
        let mut p1 = p0.clone();
        p1.add_cue(Cue::new("b", "b")).unwrap();
        assert!(h.commit(&p1));

        let restored = h.undo(&p1).expect("undo");
        assert_eq!(restored.cues.len(), 1);
        let redone = h.redo(&restored).expect("redo");
        assert_eq!(redone.cues.len(), 2);
    }

    #[test]
    fn a_noop_edit_does_not_consume_an_undo_slot() {
        let mut h = History::new();
        let p = project_with_cue("a");
        h.begin_edit(&p);
        assert!(!h.commit(&p), "unchanged project must not commit");
        assert!(!h.can_undo());
        assert_eq!(h.depth(), 0);
    }

    #[test]
    fn continuous_gestures_coalesce_into_one_undo() {
        // Two edits inside the window must produce a single undo entry whose
        // 'before' is the state before the FIRST edit.
        let mut h = History::with_coalesce_ms(1000);
        let p0 = project_with_cue("a");
        h.begin_edit(&p0);
        let mut p1 = p0.clone();
        p1.add_cue(Cue::new("b", "b")).unwrap();
        h.begin_edit(&p1);            // same gesture continues
        let mut p2 = p1.clone();
        p2.add_cue(Cue::new("c", "c")).unwrap();
        assert!(h.commit(&p2));
        assert_eq!(h.depth(), 1, "a gesture must be one entry");
        let back = h.undo(&p2).unwrap();
        assert_eq!(back.cues.len(), 1, "undo must return to before the gesture");
        assert!(h.coalesced >= 1);
    }

    #[test]
    fn edits_outside_the_window_are_separate() {
        let mut h = History::with_coalesce_ms(0);
        let p0 = project_with_cue("a");
        h.begin_edit(&p0);
        let mut p1 = p0.clone();
        p1.add_cue(Cue::new("b", "b")).unwrap();
        h.commit(&p1);
        h.begin_edit(&p1);
        let mut p2 = p1.clone();
        p2.add_cue(Cue::new("c", "c")).unwrap();
        h.commit(&p2);
        assert_eq!(h.depth(), 2);
        let back = h.undo(&p2).unwrap();
        assert_eq!(back.cues.len(), 2);
        let back2 = h.undo(&back).unwrap();
        assert_eq!(back2.cues.len(), 1);
    }

    #[test]
    fn a_new_edit_clears_the_redo_stack() {
        let mut h = History::new();
        let p0 = project_with_cue("a");
        h.begin_edit(&p0);
        let mut p1 = p0.clone();
        p1.add_cue(Cue::new("b", "b")).unwrap();
        h.commit(&p1);
        let back = h.undo(&p1).unwrap();
        assert!(h.can_redo());
        // now make a different edit
        h.begin_edit(&back);
        let mut p2 = back.clone();
        p2.add_cue(Cue::new("z", "z")).unwrap();
        h.commit(&p2);
        assert!(!h.can_redo(), "a divergent edit must drop the redo stack");
    }

    #[test]
    fn undo_cannot_unlock_or_change_a_protected_song() {
        let mut p = Project::new("lock");
        let mut h = History::new();
        h.begin_new_edit(&p);
        p.folders[0].name = "Live".into();
        h.commit(&p);
        p.folders[0].edit_locked = true;
        assert!(h.undo(&p).is_none());
        assert!(h.can_undo());
        p.folders[0].edit_locked = false;
        let mut original = h.undo(&p).unwrap();
        original.folders[0].edit_locked = true;
        assert!(h.redo(&original).is_none());
        assert!(h.can_redo());
    }

    #[test]
    fn undo_and_redo_on_empty_history_are_none() {
        let mut h = History::new();
        let p = Project::new("t");
        assert!(h.undo(&p).is_none());
        assert!(h.redo(&p).is_none());
    }

    #[test]
    fn depth_is_capped() {
        let mut h = History::new();
        h.set_max_depth(3);
        let mut p = project_with_cue("a");
        for i in 0..6 {
            h.begin_edit(&p);
            p.add_cue(Cue::new(format!("c{i}"), format!("c{i}"))).unwrap();
            h.commit(&p);
        }
        assert_eq!(h.depth(), 3, "history must be bounded");
    }

    #[test]
    fn clear_drops_everything() {
        let mut h = History::new();
        let p0 = project_with_cue("a");
        h.begin_edit(&p0);
        let mut p1 = p0.clone();
        p1.add_cue(Cue::new("b", "b")).unwrap();
        h.commit(&p1);
        h.undo(&p1);
        h.clear();
        assert!(!h.can_undo() && !h.can_redo());
        assert!(!h.has_pending());
    }

    #[test]
    fn undo_restores_the_exact_document() {
        // The whole point: undo must return a byte-identical document, not a
        // best-effort reconstruction.
        let mut h = History::new();
        let mut p0 = project_with_cue("a");
        p0.rate = crate::time::Rate::FPS_29_97;
        p0.drop_frame = true;
        h.begin_edit(&p0);
        let mut p1 = p0.clone();
        p1.cues.get_mut("a").unwrap().name = "renamed".into();
        h.commit(&p1);
        let back = h.undo(&p1).unwrap();
        assert_eq!(
            serde_json::to_string(&back).unwrap(),
            serde_json::to_string(&p0).unwrap(),
            "undo must restore the document exactly"
        );
    }

    use crate::midi_record;
    use crate::model::midi_capture::{MidiControlKind, MidiControlKey};
    use crate::record::{Gesture, GesturePhase};

    fn key(n: u8) -> MidiControlKey {
        MidiControlKey::new("K", 1, MidiControlKind::Note, n)
    }

    fn gesture(k: &MidiControlKey, phase: GesturePhase, start: u64, dur: u64, v0: u8, v1: u8) -> Gesture {
        Gesture { key: k.clone(), channel: 1, kind: k.kind, phase, start_frame: start,
                  duration_frames: dur, value_start: v0, value_end: v1 }
    }

    #[test]
    fn undo_after_recording_keeps_every_recorded_block() {
        let mut h = History::new();
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        // an ordinary edit first, so U1 exists before anything is recorded
        h.begin_new_edit(&p);
        p.add_cue(Cue::new("plain", "PLAIN")).unwrap();
        h.commit(&p);
        // five recorded blocks, no history
        for i in 0..5u64 {
            midi_record::apply(&mut p, &song,
                &gesture(&k, GesturePhase::Press, i * 40, 30, 100, 100)).unwrap();
        }
        // an unrelated edit afterwards
        h.begin_new_edit(&p);
        p.cues.get_mut("plain").unwrap().name = "RENAMED".into();
        h.commit(&p);

        let back1 = h.undo(&p).unwrap();
        let back2 = h.undo(&back1).unwrap();
        assert_eq!(back2.instances.values().filter(|i| i.recorded).count(), 5,
            "undo must never delete recorded blocks");
        assert!(back2.cues.values().any(|c| c.midi_key.as_ref() == Some(&k)),
            "the recorded cue survives too");
        let lane = back2.cues.values().find(|c| c.midi_key.as_ref() == Some(&k))
            .unwrap().midi_track.clone().unwrap();
        assert!(back2.folders.iter().any(|f| f.tracks.iter().any(|t| t.id == lane)),
            "the recorded lane survives with its blocks");
    }

    #[test]
    fn redo_does_not_duplicate_recorded_blocks() {
        let mut h = History::new();
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let k = key(60);
        h.begin_new_edit(&p);
        p.add_cue(Cue::new("plain", "PLAIN")).unwrap();
        h.commit(&p);
        midi_record::apply(&mut p, &song, &gesture(&k, GesturePhase::Press, 0, 30, 100, 100)).unwrap();
        let back = h.undo(&p).unwrap();
        let again = h.redo(&back).unwrap();
        assert_eq!(again.instances.values().filter(|i| i.recorded).count(), 1);
    }

    #[test]
    fn an_inbound_created_cue_survives_undo_like_a_recording() {
        // A cue conjured by a Resolume connect echo is inbound data, not an edit:
        // Ctrl+Z aimed at an unrelated change must not delete the row.
        let mut h = History::new();
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        h.begin_new_edit(&p);
        p.add_cue(Cue::new("plain", "PLAIN")).unwrap();
        h.commit(&p);
        let id = p.cue_for_inbound_connect(
            &song, "/composition/layers/1/clips/2/connect", Some("Clip 2")).unwrap();
        assert!(p.cues.get(&id).unwrap().auto_created);
        let back = h.undo(&p).unwrap();
        assert!(back.cues.contains_key(&id), "the inbound cue must survive undo");
        assert_eq!(back.cues.values().filter(|c| c.auto_created).count(), 1,
                   "and must not be duplicated");
    }

    #[test]
    fn undo_never_leaves_a_block_pointing_at_a_missing_cue() {
        // Every instance of a performance cue belongs to the performance layer
        // (spec: "a cue with midi_key — and every instance of it"). Stripping the
        // cue from the snapshot but keeping a hand-placed block of it restored an
        // instance whose cue did not exist, which validate() rejects on reload.
        let mut h = History::new();
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let id = p.cue_for_inbound_connect(
            &song, "/composition/layers/1/clips/2/connect", Some("Clip 2")).unwrap();
        let cue = p.cues.get(&id).unwrap().clone();
        p.add_instance(CueInstance::from_cue("i1", &cue, 0, "v1")).unwrap();

        h.begin_new_edit(&p);
        p.remove_cue(&id);
        h.commit(&p);
        let back = h.undo(&p).unwrap();
        assert_eq!(back.instances.values()
            .filter(|i| !back.cues.contains_key(&i.cue_id)).count(), 0,
            "undo must not leave a block whose cue is gone");
        back.validate().unwrap();
    }

    #[test]
    fn a_plain_document_round_trips_through_history_unchanged() {
        let mut h = History::new();
        let mut p = Project::new("t");
        p.add_cue(Cue::new("a", "A")).unwrap();
        let before = p.clone();
        h.begin_new_edit(&p);
        p.cues.get_mut("a").unwrap().name = "B".into();
        h.commit(&p);
        let back = h.undo(&p).unwrap();
        assert_eq!(
            serde_json::to_string(&back).unwrap(),
            serde_json::to_string(&before).unwrap(),
            "with no performance layer, undo must restore the document exactly"
        );
    }
}
