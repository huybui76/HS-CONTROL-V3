//! Cue scheduler.
//!
//! Guarantees (each is a test below):
//!  * **at-most-once** firing per (instance, occurrence) via an idempotent ledger;
//!  * **no missed cues** when the scheduler is late, because it looks *back* one
//!    frame boundary as well as forward;
//!  * **epoch safety**: a seek invalidates pending work from the old epoch;
//!  * **hold release on stop**, so parameters never stay asserted in a media server;
//!  * **song isolation**: only the song that is actually playing is scheduled.
//!
//! The unit of scheduling is the *instance*, not the cue. One cue may appear on
//! the timeline many times, each with its own start, length, lane, arguments and
//! mode; each appearance fires independently and exactly once per epoch.

use std::collections::HashSet;

use crate::model::cue::CueMode;
use crate::model::instance::CueInstance;
use crate::model::project::Project;

/// What the engine should do for one appearance at this instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchedAction {
    /// Send the cue's payload once.
    Trigger { instance_id: String, cue_id: String, epoch: u64 },
    /// Assert the payload and remember to release it later.
    HoldStart { instance_id: String, cue_id: String, epoch: u64 },
    /// Release a previously asserted hold.
    HoldEnd { instance_id: String, cue_id: String, epoch: u64 },
}

impl SchedAction {
    pub fn instance_id(&self) -> &str {
        match self {
            SchedAction::Trigger { instance_id, .. }
            | SchedAction::HoldStart { instance_id, .. }
            | SchedAction::HoldEnd { instance_id, .. } => instance_id,
        }
    }
    pub fn cue_id(&self) -> &str {
        match self {
            SchedAction::Trigger { cue_id, .. }
            | SchedAction::HoldStart { cue_id, .. }
            | SchedAction::HoldEnd { cue_id, .. } => cue_id,
        }
    }
}

/// Ledger scope. An appearance fires at most once per epoch; a seek bumps the
/// epoch, which is what legitimately allows it to fire again.
type OccurrenceKey = String;

pub struct CueScheduler {
    /// Total frames we have already processed, so late passes cannot double-fire.
    last_frame: Option<u64>,
    /// Fired set for the current epoch, keyed by instance id.
    fired: HashSet<OccurrenceKey>,
    /// Holds currently asserted, with the frame at which they must release.
    holds: Vec<(String, String, u64)>,
    epoch: u64,
    /// How far ahead (in frames) to arm cues.
    lookahead_frames: u64,
    /// The song being played. `None` schedules nothing: an operator looking at
    /// song B while song A plays must not make B fire.
    song: Option<String>,
    /// Instance ids sorted by (start_frame, id), plus the start of each.
    ///
    /// Built once per index stamp and then scanned from a moving cursor; sorting
    /// per tick cost 583 us average at 10 000 cues when this was first measured.
    index: Vec<(u64, String)>,
    /// Fingerprint of the document this index was built from.
    index_stamp: Option<(usize, u64)>,
}

impl CueScheduler {
    pub fn new(lookahead_frames: u64) -> Self {
        CueScheduler {
            last_frame: None,
            fired: HashSet::new(),
            holds: Vec::new(),
            epoch: 0,
            lookahead_frames,
            song: None,
            index: Vec::new(),
            index_stamp: None,
        }
    }

    pub fn set_epoch(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            // Anything in flight for the old epoch is void.
            self.fired.clear();
            self.last_frame = None;
        }
    }

    pub fn epoch(&self) -> u64 { self.epoch }

    pub fn lookahead_frames(&self) -> u64 { self.lookahead_frames }

    pub fn set_lookahead_frames(&mut self, n: u64) { self.lookahead_frames = n; }

    pub fn active_holds(&self) -> &[(String, String, u64)] { &self.holds }

    /// Point the scheduler at the song that is actually playing.
    ///
    /// Changing songs clears the fire ledger: the new song's timeline starts from
    /// its own playhead, so "already fired" from the previous song is meaningless.
    pub fn set_song(&mut self, song: Option<String>) {
        if self.song != song {
            self.song = song;
            self.fired.clear();
            self.last_frame = None;
            self.index_stamp = None;
        }
    }

    pub fn song(&self) -> Option<&str> { self.song.as_deref() }

    /// Advance to `frame` and emit the actions that must happen now.
    pub fn advance(&mut self, project: &Project, frame: u64) -> Vec<SchedAction> {
        let mut actions = Vec::new();
        // First pass starts AT the current frame (a seek must not replay history).
        // Subsequent passes start one frame after the last processed frame so a
        // late pass catches up over the whole gap instead of skipping it.
        let from = self.last_frame.map(|f| f.saturating_add(1)).unwrap_or(frame);
        let to = frame + self.lookahead_frames;
        self.last_frame = Some(frame);

        self.ensure_index(project);

        let start = self.index.partition_point(|(f, _)| *f < from);
        let end = self.index.partition_point(|(f, _)| *f <= to);
        for (_, instance_id) in &self.index[start..end] {
            let Some(inst) = project.instances.get(instance_id) else { continue };
            if !self.owns(inst) { continue; }
            let Some(cue) = project.cues.get(&inst.cue_id) else { continue };
            if !inst.is_emitting(cue) { continue; }
            let t = inst.start_frame;
            if t < from || t > to { continue; }
            if self.fired.contains(&inst.id) { continue; }
            self.fired.insert(inst.id.clone());

            match inst.mode {
                CueMode::Trigger | CueMode::Float => actions.push(SchedAction::Trigger {
                    instance_id: inst.id.clone(),
                    cue_id: inst.cue_id.clone(),
                    epoch: self.epoch,
                }),
                CueMode::Hold => {
                    actions.push(SchedAction::HoldStart {
                        instance_id: inst.id.clone(),
                        cue_id: inst.cue_id.clone(),
                        epoch: self.epoch,
                    });
                    self.holds.push((inst.id.clone(), inst.cue_id.clone(), inst.end_frame()));
                }
            }
        }

        // Release holds whose window has ended.
        let mut still: Vec<(String, String, u64)> = Vec::with_capacity(self.holds.len());
        for (id, cue, end) in self.holds.drain(..) {
            if frame >= end {
                actions.push(SchedAction::HoldEnd { instance_id: id, cue_id: cue, epoch: self.epoch });
            } else {
                still.push((id, cue, end));
            }
        }
        self.holds = still;

        actions
    }

    fn owns(&self, inst: &CueInstance) -> bool {
        match &self.song {
            Some(s) => &inst.folder_id == s,
            None => false,
        }
    }

    /// Rebuild the sorted index when the document or the song changes.
    fn ensure_index(&mut self, project: &Project) {
        let stamp = (project.instances.len(), project.revision);
        if self.index_stamp == Some(stamp) && !self.index.is_empty() { return; }
        let song = self.song.clone();
        self.index = project
            .instances
            .values()
            .filter(|i| song.as_deref().map(|s| i.folder_id == s).unwrap_or(false))
            .map(|i| (i.start_frame, i.id.clone()))
            .collect();
        self.index.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        self.index_stamp = Some(stamp);
    }

    /// Release every hold. Must be called on stop/pause so external parameters do
    /// not stay asserted (the reference does the same).
    pub fn release_all_holds(&mut self) -> Vec<SchedAction> {
        let mut out = Vec::new();
        for (id, cue, _) in self.holds.drain(..) {
            out.push(SchedAction::HoldEnd { instance_id: id, cue_id: cue, epoch: self.epoch });
        }
        out
    }

    /// Clear fired state (used on full stop).
    pub fn reset(&mut self) {
        self.fired.clear();
        self.holds.clear();
        self.last_frame = None;
        self.index_stamp = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::instance::CueInstance;
    use crate::model::project::Project;

    /// Build a project with one song ("main") holding `n` cue instances.
    fn project_with(cues: Vec<(&str, u64)>) -> Project {
        let mut p = Project::new("t");
        for (id, frame) in cues {
            let mut c = Cue::new(id, id);
            c.folder_id = Some("main".into());
            c.osc_address = format!("/cue/{id}");
            p.add_cue_to_folder(c, "main").unwrap();
            let cue = p.cues.get(id).unwrap().clone();
            let inst = CueInstance::from_cue(format!("i-{id}"), &cue, frame, "v1");
            p.add_instance(inst).unwrap();
        }
        p
    }

    fn sched() -> CueScheduler {
        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        s
    }

    #[test]
    fn fires_at_start_frame() {
        let p = project_with(vec![("a", 10)]);
        let mut s = sched();
        assert!(s.advance(&p, 9).is_empty());
        let a = s.advance(&p, 10);
        assert_eq!(a.len(), 1);
        assert!(matches!(&a[0], SchedAction::Trigger { cue_id, .. } if cue_id == "a"));
    }

    #[test]
    fn never_fires_twice_for_the_same_occurrence() {
        let p = project_with(vec![("a", 10)]);
        let mut s = sched();
        assert_eq!(s.advance(&p, 10).len(), 1);
        assert!(s.advance(&p, 10).is_empty(), "second pass at same frame must not refire");
        assert!(s.advance(&p, 11).is_empty());
        assert!(s.advance(&p, 12).is_empty());
    }

    #[test]
    fn catches_up_when_late() {
        let p = project_with(vec![("a", 10)]);
        let mut s = sched();
        s.advance(&p, 5);
        let a = s.advance(&p, 20);
        assert!(a.iter().any(|x| matches!(x, SchedAction::Trigger { cue_id, .. } if cue_id == "a")),
                "late catch-up must not skip the cue: {a:?}");
    }

    #[test]
    fn fires_in_start_order() {
        let p = project_with(vec![("late", 30), ("early", 10), ("mid", 20)]);
        let mut s = sched();
        s.advance(&p, 0);
        let a = s.advance(&p, 100);
        let ids: Vec<&str> = a.iter().filter_map(|x| match x {
            SchedAction::Trigger { cue_id, .. } => Some(cue_id.as_str()),
            _ => None,
        }).collect();
        assert_eq!(ids, vec!["early", "mid", "late"]);
    }

    #[test]
    fn disabled_or_untargeted_cues_do_not_fire() {
        let mut p = project_with(vec![("a", 10)]);
        p.instances.get_mut("i-a").unwrap().enabled = false;
        let mut s = sched();
        assert!(s.advance(&p, 10).is_empty(), "a disabled appearance must stay silent");

        let mut p2 = project_with(vec![("b", 10)]);
        p2.cues.get_mut("b").unwrap().osc_address.clear();
        let mut s2 = sched();
        assert!(s2.advance(&p2, 10).is_empty(), "a cue with no address must stay silent");
    }

    #[test]
    fn hold_starts_and_releases_after_its_own_duration() {
        let mut p = project_with(vec![("h", 10)]);
        {
            let i = p.instances.get_mut("i-h").unwrap();
            i.mode = CueMode::Hold;
            i.duration_frames = 5;
            i.args = vec![OscArg::Int(1)];
        }
        let mut s = sched();
        let a = s.advance(&p, 10);
        assert!(a.iter().any(|x| matches!(x, SchedAction::HoldStart { .. })));
        assert_eq!(s.active_holds().len(), 1);
        assert!(s.advance(&p, 14).is_empty());
        assert_eq!(s.active_holds().len(), 1);
        let a = s.advance(&p, 15);
        assert!(a.iter().any(|x| matches!(x, SchedAction::HoldEnd { .. })), "{a:?}");
        assert!(s.active_holds().is_empty());
    }

    #[test]
    fn stop_releases_all_holds() {
        let mut p = project_with(vec![("h", 10)]);
        {
            let i = p.instances.get_mut("i-h").unwrap();
            i.mode = CueMode::Hold;
            i.duration_frames = 10_000;
        }
        let mut s = sched();
        s.advance(&p, 10);
        assert_eq!(s.active_holds().len(), 1);
        let rel = s.release_all_holds();
        assert_eq!(rel.len(), 1);
        assert!(matches!(&rel[0], SchedAction::HoldEnd { cue_id, .. } if cue_id == "h"));
        assert!(s.active_holds().is_empty());
    }

    #[test]
    fn epoch_change_clears_state() {
        let p = project_with(vec![("a", 10)]);
        let mut s = sched();
        assert_eq!(s.advance(&p, 10).len(), 1);
        s.set_epoch(1);
        assert_eq!(s.epoch(), 1);
        assert_eq!(s.advance(&p, 10).len(), 1);
    }

    #[test]
    fn same_epoch_does_not_clear() {
        let p = project_with(vec![("a", 10)]);
        let mut s = sched();
        s.advance(&p, 10);
        s.set_epoch(0);
        assert!(s.advance(&p, 10).is_empty());
    }

    #[test]
    fn lookahead_arms_cues_early() {
        let p = project_with(vec![("a", 100)]);
        let mut s = CueScheduler::new(10);
        s.set_song(Some("main".into()));
        assert!(s.advance(&p, 80).is_empty());
        let a = s.advance(&p, 90);
        assert_eq!(a.len(), 1, "lookahead should arm the cue");
        assert!(s.advance(&p, 99).is_empty(), "already armed");
    }

    #[test]
    fn reset_allows_refiring() {
        let p = project_with(vec![("a", 10)]);
        let mut s = sched();
        assert_eq!(s.advance(&p, 10).len(), 1);
        s.reset();
        assert_eq!(s.advance(&p, 10).len(), 1);
    }

    #[test]
    fn many_cues_all_fire_exactly_once() {
        let cues: Vec<(&str, u64)> = (0..1000).map(|i| ("c", i as u64)).collect();
        let mut p = Project::new("t");
        let mut n = 0;
        for (_, frame) in cues {
            n += 1;
            let id = format!("c{n}");
            let mut c = Cue::new(&id, &id);
            c.folder_id = Some("main".into());
            c.osc_address = format!("/cue/{id}");
            p.add_cue_to_folder(c, "main").unwrap();
            let cue = p.cues.get(&id).unwrap().clone();
            p.add_instance(CueInstance::from_cue(format!("i-{id}"), &cue, frame, "v1")).unwrap();
        }
        let mut s = sched();
        let mut total = 0;
        for f in 0..1200u64 {
            total += s.advance(&p, f).len();
        }
        assert_eq!(total, 1000, "every appearance fires exactly once");
    }

    // ---- instance model -------------------------------------------------

    #[test]
    fn one_cue_placed_three_times_fires_three_times() {
        let mut p = project_with(vec![]);
        let mut c = Cue::new("q", "OPENING");
        c.folder_id = Some("main".into());
        c.osc_address = "/opening".into();
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("q").unwrap().clone();
        for (i, start) in [5u64, 20, 40].iter().enumerate() {
            p.add_instance(CueInstance::from_cue(format!("i{i}"), &cue, *start, "v1")).unwrap();
        }
        let mut s = sched();
        let mut fired = 0;
        for f in 0..60u64 {
            fired += s.advance(&p, f).len();
        }
        assert_eq!(fired, 3, "each appearance is its own event");
    }

    #[test]
    fn instances_of_one_cue_keep_independent_lengths() {
        let mut p = project_with(vec![]);
        let mut c = Cue::new("q", "OPENING");
        c.folder_id = Some("main".into());
        c.osc_address = "/opening".into();
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("q").unwrap().clone();
        for (id, start, dur) in [("i1", 0u64, 3u64), ("i2", 10, 5), ("i3", 20, 2)] {
            let mut inst = CueInstance::from_cue(id, &cue, start, "v1");
            inst.mode = CueMode::Hold;
            inst.duration_frames = dur;
            p.add_instance(inst).unwrap();
        }
        let mut s = sched();
        s.advance(&p, 20);
        // i1 (0..3) and i2 (10..15) have already released; i3 (20..22) is held.
        assert_eq!(s.active_holds().len(), 1);
        assert_eq!(s.active_holds()[0].0, "i3");
        let ends = s.advance(&p, 22);
        assert!(ends.iter().any(|a| matches!(a, SchedAction::HoldEnd { instance_id, .. } if instance_id == "i3")));
    }

    #[test]
    fn only_the_playing_song_is_scheduled() {
        let mut p = project_with(vec![]);
        p.add_folder("b2", "Bài 2").unwrap();
        for (sid, cid, frame) in [("main", "q1", 10u64), ("b2", "q2", 10)] {
            let mut c = Cue::new(cid, cid);
            c.folder_id = Some(sid.into());
            c.osc_address = format!("/{cid}");
            p.add_cue_to_folder(c, sid).unwrap();
            let cue = p.cues.get(cid).unwrap().clone();
            p.add_instance(CueInstance::from_cue(format!("i-{cid}"), &cue, frame, "v1")).unwrap();
        }
        let mut s = sched(); // playing "main"
        s.advance(&p, 0); // establish the start position
        let fired = s.advance(&p, 20);
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].cue_id(), "q1");

        // Now the other song plays. It starts from its own playhead (frame 0),
        // so its cue at frame 10 is ahead of us and fires when we reach it.
        s.set_song(Some("b2".into()));
        s.advance(&p, 0);
        let fired = s.advance(&p, 10);
        assert_eq!(fired.len(), 1, "b2's cue fires on its own timeline: {fired:?}");
        assert_eq!(fired[0].cue_id(), "q2");
        assert!(s.advance(&p, 20).is_empty(), "main's cue must not fire while b2 plays");
    }

    #[test]
    fn nothing_fires_with_no_song_selected() {
        let p = project_with(vec![("a", 0)]);
        let mut s = CueScheduler::new(0);
        assert!(s.advance(&p, 0).is_empty(), "a scheduler with no song must be inert");
        assert!(s.advance(&p, 100).is_empty());
    }

    #[test]
    fn an_instance_on_an_audio_lane_is_never_scheduled() {
        let mut p = project_with(vec![("a", 10)]);
        // bypass validation on purpose: a corrupt document must not emit
        p.instances.get_mut("i-a").unwrap().track = "a1".into();
        let mut s = sched();
        assert!(s.advance(&p, 10).is_empty());
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::instance::CueInstance;
    use crate::model::project::Project;
    use crate::time::Rate;

    #[test]
    fn probe_cue_at_frame_zero_fires_on_first_advance() {
        let mut p = Project::new("p");
        p.rate = Rate::FPS_30;
        let mut c = Cue::new("cue-0", "C0");
        c.folder_id = Some("main".into());
        c.osc_address = "/x".into();
        c.default_args = vec![OscArg::Int(1)];
        c.default_mode = CueMode::Trigger;
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("cue-0").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i0", &cue, 0, "v1")).unwrap();

        let mut s = CueScheduler::new(2);
        s.set_song(Some("main".into()));
        let acts = s.advance(&p, 0);
        assert_eq!(acts.len(), 1, "a cue at frame 0 must fire on the first pass");
    }
}
