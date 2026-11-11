//! Cue scheduler.
//!
//! Guarantees (each is a test below):
//!  * **at-most-once** firing per (cue, occurrence) via an idempotent ledger;
//!  * **no missed cues** when the scheduler is late, because it looks *back* one
//!    frame boundary as well as forward;
//!  * **epoch safety**: a seek invalidates pending work from the old epoch;
//!  * **hold release on stop**, so parameters never stay asserted in a media server.

use std::collections::HashSet;

use crate::model::cue::{Cue, CueMode};
use crate::model::project::Project;

/// What the engine should do for one cue at this instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchedAction {
    /// Send the cue's payload once.
    Trigger { cue_id: String, epoch: u64 },
    /// Assert the payload and remember to release it later.
    HoldStart { cue_id: String, epoch: u64 },
    /// Release a previously asserted hold.
    HoldEnd { cue_id: String, epoch: u64 },
}

/// Ledger scope. A cue fires at most once per epoch; a seek bumps the epoch,
/// which is what legitimately allows it to fire again. Keying on an incrementing
/// per-cue counter was wrong: it minted a fresh key after each emission and
/// allowed the same cue to re-fire inside one epoch (caught by `lookahead_arms_cues_early`).
type OccurrenceKey = String;

pub struct CueScheduler {
    /// Total frames we have already processed, so late passes cannot double-fire.
    last_frame: Option<u64>,
    /// Fired set for the current epoch.
    fired: HashSet<OccurrenceKey>,
    /// Holds currently asserted, with the frame at which they must release.
    holds: Vec<(String, u64)>,
    epoch: u64,
    /// How far ahead (in frames) to arm cues.
    lookahead_frames: u64,
    /// Cue ids sorted by (trigger_frame, id), plus the frame of each.
    ///
    /// The first implementation re-sorted every cue on EVERY tick, which is
    /// O(n log n) per frame: at 10 000 cues that measured 583 us average and a
    /// 28 ms worst case (85% of the 33 ms frame budget). The index is built once
    /// per project revision and then only scanned from a moving cursor.
    index: Vec<(u64, String)>,
    /// Fingerprint of the project this index was built from.
    index_stamp: Option<(u64, u64)>,
}

impl CueScheduler {
    pub fn new(lookahead_frames: u64) -> Self {
        CueScheduler {
            last_frame: None,
            fired: HashSet::new(),
            holds: Vec::new(),
            epoch: 0,
            lookahead_frames,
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

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn lookahead_frames(&self) -> u64 {
        self.lookahead_frames
    }

    pub fn set_lookahead_frames(&mut self, n: u64) {
        self.lookahead_frames = n;
    }

    pub fn active_holds(&self) -> &[(String, u64)] {
        &self.holds
    }

    /// Advance to `frame` and emit the actions that must happen now.
    ///
    /// `frame` is the *current* position. The scheduler considers the window
    /// `(last_frame, frame]` so a late pass catches up rather than skipping.
    pub fn advance(&mut self, project: &Project, frame: u64) -> Vec<SchedAction> {
        let mut actions = Vec::new();
        // First pass starts AT the current frame (a seek must not replay history).
        // Subsequent passes start one frame after the last processed frame so a
        // late pass catches up over the whole gap instead of skipping it.
        let from = self.last_frame.map(|f| f.saturating_add(1)).unwrap_or(frame);
        let to = frame + self.lookahead_frames;
        self.last_frame = Some(frame);

        self.ensure_index(project);

        // Scan only the window [from, to]. The previous version scanned from
        // `from` to the END of the index every tick, so a late-project frame
        // still walked all remaining cues: that is why the average stayed high.
        let start = self.index.partition_point(|(f, _)| *f < from);
        let end = self.index.partition_point(|(f, _)| *f <= to);
        for (_, cue_id) in &self.index[start..end] {
            let Some(cue) = project.cues.get(cue_id) else { continue };
            if !cue.is_emitting() {
                continue;
            }
            let t = cue.trigger_frame;
            if t < from || t > to {
                continue;
            }
            if self.fired.contains(&cue.id) {
                continue;
            }
            self.fired.insert(cue.id.clone());

            match cue.mode {
                CueMode::Trigger | CueMode::Float => actions.push(SchedAction::Trigger {
                    cue_id: cue.id.clone(),
                    epoch: self.epoch,
                }),
                CueMode::Hold => {
                    actions.push(SchedAction::HoldStart { cue_id: cue.id.clone(), epoch: self.epoch });
                    self.holds.push((cue.id.clone(), cue.end_frame()));
                }
            }
        }

        // Release holds whose window has ended.
        let mut still: Vec<(String, u64)> = Vec::with_capacity(self.holds.len());
        for (id, end) in self.holds.drain(..) {
            if frame >= end {
                actions.push(SchedAction::HoldEnd { cue_id: id, epoch: self.epoch });
            } else {
                still.push((id, end));
            }
        }
        self.holds = still;

        actions
    }

    /// Rebuild the sorted index when the project revision changes.
    ///
    /// The stamp is (cue count, sum of trigger frames) — cheap to compute and
    /// changes for any add/remove/move, which are the only edits that can
    /// reorder the index. An in-place name/colour edit does not need a rebuild.
    fn ensure_index(&mut self, project: &Project) {
        // O(1): the project bumps `revision` on every mutation. Hashing the cue table
        // here cost 50k additions per tick at 50k cues (measured: 566 us/tick).
        let stamp = (project.cues.len() as u64, project.revision);
        if self.index_stamp == Some(stamp) && !self.index.is_empty() { return; }
        self.index = project
            .cues
            .values()
            .map(|c| (c.trigger_frame, c.id.clone()))
            .collect();
        self.index.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        self.index_stamp = Some(stamp);
    }

    /// Release every hold. Must be called on stop/pause-of-show so external
    /// parameters do not stay asserted (the reference does the same).
    pub fn release_all_holds(&mut self) -> Vec<SchedAction> {
        let mut out = Vec::new();
        for (id, _) in self.holds.drain(..) {
            out.push(SchedAction::HoldEnd { cue_id: id, epoch: self.epoch });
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
    use crate::model::cue::{Cue, OscArg};
    use crate::model::project::Project;

    fn project_with(cues: Vec<Cue>) -> Project {
        let mut p = Project::new("t");
        for mut c in cues {
            if c.osc_address.is_empty() {
                c.osc_address = format!("/cue/{}", c.id);
            }
            p.add_cue(c).unwrap();
        }
        p
    }

    fn cue_at(id: &str, frame: u64) -> Cue {
        let mut c = Cue::new(id, id);
        c.trigger_frame = frame;
        c
    }

    #[test]
    fn fires_at_trigger_frame() {
        let p = project_with(vec![cue_at("a", 10)]);
        let mut s = CueScheduler::new(0);
        assert!(s.advance(&p, 9).is_empty());
        let a = s.advance(&p, 10);
        assert_eq!(a.len(), 1);
        assert!(matches!(&a[0], SchedAction::Trigger { cue_id, .. } if cue_id == "a"));
    }

    #[test]
    fn never_fires_twice_for_the_same_occurrence() {
        let p = project_with(vec![cue_at("a", 10)]);
        let mut s = CueScheduler::new(0);
        assert_eq!(s.advance(&p, 10).len(), 1);
        assert!(s.advance(&p, 10).is_empty(), "second pass at same frame must not refire");
        assert!(s.advance(&p, 11).is_empty());
        assert!(s.advance(&p, 12).is_empty());
    }

    #[test]
    fn catches_up_when_late() {
        // A late pass over frames 5..=20 must still fire the cue at 10.
        let p = project_with(vec![cue_at("a", 10)]);
        let mut s = CueScheduler::new(0);
        s.advance(&p, 5);
        let a = s.advance(&p, 20);
        assert!(a.iter().any(|x| matches!(x, SchedAction::Trigger { cue_id, .. } if cue_id == "a")),
                "late catch-up must not skip the cue: {a:?}");
    }

    #[test]
    fn fires_in_trigger_order() {
        let p = project_with(vec![cue_at("late", 30), cue_at("early", 10), cue_at("mid", 20)]);
        let mut s = CueScheduler::new(0);
        s.advance(&p, 0); // establish the start position
        let a = s.advance(&p, 100);
        let ids: Vec<&str> = a.iter().filter_map(|x| match x {
            SchedAction::Trigger { cue_id, .. } => Some(cue_id.as_str()),
            _ => None,
        }).collect();
        assert_eq!(ids, vec!["early", "mid", "late"]);
    }

    #[test]
    fn disabled_or_empty_cues_do_not_fire() {
        let mut p = project_with(vec![cue_at("a", 10)]);
        p.cues.get_mut("a").unwrap().enabled = false;
        let mut s = CueScheduler::new(0);
        assert!(s.advance(&p, 10).is_empty());

        let mut p2 = Project::new("t");
        let mut c = Cue::new("b", "b");
        c.trigger_frame = 10;
        c.osc_address = String::new();
        p2.add_cue(c).unwrap();
        let mut s2 = CueScheduler::new(0);
        assert!(s2.advance(&p2, 10).is_empty());
    }

    #[test]
    fn hold_starts_and_releases_after_duration() {
        let mut c = cue_at("h", 10);
        c.mode = CueMode::Hold;
        c.duration_frames = 5;
        c.args = vec![OscArg::Int(1)];
        let p = project_with(vec![c]);
        let mut s = CueScheduler::new(0);
        let a = s.advance(&p, 10);
        assert!(a.iter().any(|x| matches!(x, SchedAction::HoldStart { .. })));
        assert_eq!(s.active_holds().len(), 1);
        // at frame 14 still held
        assert!(s.advance(&p, 14).is_empty());
        assert_eq!(s.active_holds().len(), 1);
        // at frame 15 the hold ends
        let a = s.advance(&p, 15);
        assert!(a.iter().any(|x| matches!(x, SchedAction::HoldEnd { .. })), "{a:?}");
        assert!(s.active_holds().is_empty());
    }

    #[test]
    fn stop_releases_all_holds() {
        let mut c = cue_at("h", 10);
        c.mode = CueMode::Hold;
        c.duration_frames = 10_000;
        let p = project_with(vec![c]);
        let mut s = CueScheduler::new(0);
        s.advance(&p, 10);
        assert_eq!(s.active_holds().len(), 1);
        let rel = s.release_all_holds();
        assert_eq!(rel.len(), 1);
        assert!(matches!(&rel[0], SchedAction::HoldEnd { cue_id, .. } if cue_id == "h"));
        assert!(s.active_holds().is_empty());
    }

    #[test]
    fn epoch_change_clears_state() {
        let p = project_with(vec![cue_at("a", 10)]);
        let mut s = CueScheduler::new(0);
        assert_eq!(s.advance(&p, 10).len(), 1);
        s.set_epoch(1);
        assert_eq!(s.epoch(), 1);
        // after a seek to the same frame in a new epoch the cue may fire again
        assert_eq!(s.advance(&p, 10).len(), 1);
    }

    #[test]
    fn same_epoch_does_not_clear() {
        let p = project_with(vec![cue_at("a", 10)]);
        let mut s = CueScheduler::new(0);
        s.advance(&p, 10);
        s.set_epoch(0);
        assert!(s.advance(&p, 10).is_empty());
    }

    #[test]
    fn lookahead_arms_cues_early() {
        let p = project_with(vec![cue_at("a", 100)]);
        let mut s = CueScheduler::new(10); // 10-frame lookahead
        assert!(s.advance(&p, 80).is_empty());
        let a = s.advance(&p, 90); // 100 <= 90 + 10
        assert_eq!(a.len(), 1, "lookahead should arm the cue");
        assert!(s.advance(&p, 99).is_empty(), "already armed");
    }

    #[test]
    fn reset_allows_refiring() {
        let p = project_with(vec![cue_at("a", 10)]);
        let mut s = CueScheduler::new(0);
        assert_eq!(s.advance(&p, 10).len(), 1);
        s.reset();
        assert_eq!(s.advance(&p, 10).len(), 1);
    }

    #[test]
    fn many_cues_all_fire_exactly_once() {
        let cues: Vec<Cue> = (0..1000).map(|i| cue_at(&format!("c{i}"), i as u64)).collect();
        let p = project_with(cues);
        let mut s = CueScheduler::new(0);
        let mut total = 0;
        for f in 0..1200u64 {
            total += s.advance(&p, f).len();
        }
        assert_eq!(total, 1000, "every cue fires exactly once");
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::project::Project;
    use crate::time::Rate;

    #[test]
    fn probe_cue_at_frame_zero_fires_on_first_advance() {
        let mut p = Project::new("p");
        p.rate = Rate::FPS_30;
        let mut c = Cue::new("cue-0", "C0");
        c.mode = CueMode::Trigger;
        c.osc_address = "/x".into();
        c.args = vec![OscArg::Int(1)];
        c.trigger_frame = 0;
        p.add_cue(c).unwrap();

        let mut s = CueScheduler::new(2);
        let acts = s.advance(&p, 0);
        println!("PROBE: advance(0) -> {} actions", acts.len());
        assert_eq!(acts.len(), 1, "a cue at frame 0 must fire on the first pass");
    }
}
