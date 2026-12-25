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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmptePhase { Trigger, HoldStart, HoldEnd }

/// What the engine should do for one occurrence at this instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchedAction {
    Smpte { cue_id: String, phase: SmptePhase, epoch: u64 },
    /// Send the cue's payload once.
    Trigger { instance_id: String, cue_id: String, epoch: u64 },
    /// Assert the payload and remember to release it later.
    HoldStart { instance_id: String, cue_id: String, epoch: u64 },
    /// Release a previously asserted hold.
    HoldEnd { instance_id: String, cue_id: String, epoch: u64 },
    /// Re-send the payload while a Float appearance is running.
    FloatTick { instance_id: String, cue_id: String, epoch: u64 },
    /// One value of an editable envelope, in thousandths. Unlike `FloatTick` this
    /// carries the value, so the engine sends the curve the operator drew instead
    /// of the block's static args.
    EnvelopeTick { instance_id: String, cue_id: String, epoch: u64, value_milli: u16 },
}

/// The envelope's value in thousandths. Monotone Hermite interpolation eases
/// into extrema and holds plateaus without overshooting the recorded values.
/// The editor mirrors these tangents in app/src/envelope.ts.
pub fn envelope_value(points: &[crate::model::instance::EnvPoint], at: u64) -> u16 {
    if points.is_empty() { return 0; }
    if !points.windows(2).all(|w| w[0].at < w[1].at) {
        // Legacy files can contain unordered or repeated frames. Keep the last
        // value for a repeated frame, as when recording two CC packets together.
        let mut sorted = points.to_vec();
        sorted.sort_by_key(|p| p.at);
        sorted.reverse();
        sorted.dedup_by_key(|p| p.at);
        sorted.reverse();
        return envelope_value(&sorted, at);
    }
    let next = points.partition_point(|p| p.at <= at);
    let value = |i: usize| f64::from(points[i].value_milli.min(1000));
    if next == 0 { return value(0) as u16; }
    if next == points.len() { return value(next - 1) as u16; }

    let left = next - 1;
    let secant = |a: usize, b: usize| {
        let span = (points[b].at - points[a].at) as f64;
        (span, (value(b) - value(a)) / span)
    };
    let (span, slope) = secant(left, next);
    if slope == 0.0 { return value(left) as u16; }

    let tangent = |lo: (f64, f64), hi: (f64, f64)| {
        let (h0, d0) = lo;
        let (h1, d1) = hi;
        if d0 * d1 <= 0.0 { return 0.0; }
        let w0 = 2.0 * h1 + h0;
        let w1 = h1 + 2.0 * h0;
        (w0 + w1) / (w0 / d0 + w1 / d1)
    };
    let m0 = if left == 0 { slope } else { tangent(secant(left - 1, left), (span, slope)) };
    let m1 = if next + 1 == points.len() { slope } else { tangent((span, slope), secant(next, next + 1)) };

    let t = (at - points[left].at) as f64 / span;
    let a = value(left);
    let b = value(next);
    let c = a + m0 * span / 3.0;
    let d = b - m1 * span / 3.0;
    let lerp = |x, y| x + (y - x) * t;
    let ac = lerp(a, c);
    let cd = lerp(c, d);
    let db = lerp(d, b);
    lerp(lerp(ac, cd), lerp(cd, db)).clamp(a.min(b), a.max(b)).round() as u16
}

impl SchedAction {
    pub fn instance_id(&self) -> &str {
        match self {
            SchedAction::Smpte { cue_id, .. } => cue_id,
            SchedAction::Trigger { instance_id, .. }
            | SchedAction::HoldStart { instance_id, .. }
            | SchedAction::HoldEnd { instance_id, .. }
            | SchedAction::FloatTick { instance_id, .. }
            | SchedAction::EnvelopeTick { instance_id, .. } => instance_id,
        }
    }
    pub fn cue_id(&self) -> &str {
        match self {
            SchedAction::Smpte { cue_id, .. } => cue_id,
            SchedAction::Trigger { cue_id, .. }
            | SchedAction::HoldStart { cue_id, .. }
            | SchedAction::HoldEnd { cue_id, .. }
            | SchedAction::FloatTick { cue_id, .. }
            | SchedAction::EnvelopeTick { cue_id, .. } => cue_id,
        }
    }
}

/// Whether an appearance belongs to the song the scheduler is pointed at.
///
/// A free function because the Float pass holds the float list while it needs
/// this answer, and `&self` is already mutably borrowed there.
fn owns_in(song: &Option<String>, inst: &CueInstance) -> bool {
    match song {
        Some(s) => &inst.folder_id == s,
        None => false,
    }
}

/// Ledger scope. An appearance fires at most once per epoch; a seek bumps the
/// epoch, which is what legitimately allows it to fire again.
type OccurrenceKey = String;

pub struct CueScheduler {
    /// Total frames we have already processed, so late passes cannot double-fire.
    last_frame: Option<u64>,
    include_start: bool,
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
    /// Anchors indexed in transport frames after applying the project offset.
    smpte_index: Vec<(u64, String)>,
    smpte_fired: HashSet<String>,
    smpte_holds: Vec<(String, u64)>,
    smpte_floats: Vec<(String, u64, u64)>,
    /// Float appearances currently inside their window, with the last frame at
    /// which each one was re-sent. Float means "keep asserting this value", so the
    /// payload repeats for as long as the block is under the playhead.
    floats: Vec<(String, u64)>,
    /// Last value sent for each envelope instance, so a flat stretch of the curve
    /// does not repeat the same float every frame.
    envelopes: Vec<(String, u16)>,
}

/// How often a Float appearance re-sends its payload, in show frames. Six frames
/// is 5 Hz at 30 fps: fast enough that a moving parameter looks continuous to a
/// media server, slow enough that a two-second block is ~10 datagrams, not 60.
pub const FLOAT_PERIOD_FRAMES: u64 = 6;

impl CueScheduler {
    pub fn new(lookahead_frames: u64) -> Self {
        CueScheduler {
            last_frame: None,
            include_start: false,
            fired: HashSet::new(),
            holds: Vec::new(),
            epoch: 0,
            lookahead_frames,
            song: None,
            index: Vec::new(),
            index_stamp: None,
            smpte_index: Vec::new(),
            smpte_fired: HashSet::new(),
            smpte_holds: Vec::new(),
            smpte_floats: Vec::new(),
            floats: Vec::new(),
            envelopes: Vec::new(),
        }
    }

    pub fn set_epoch(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            // Anything in flight for the old epoch is void.
            self.fired.clear();
            self.smpte_fired.clear();
            self.last_frame = None;
            self.include_start = false;
        }
    }

    pub fn epoch(&self) -> u64 { self.epoch }

    pub(crate) fn acknowledge_trigger(&mut self, instance_id: String) {
        self.fired.insert(instance_id);
    }

    /// Skip to the new position without cutting sustained cues still under the playhead.
    pub(crate) fn nudge_to(&mut self, project: &Project, frame: u64, epoch: u64) -> Vec<SchedAction> {
        self.set_epoch(epoch);
        let song = &self.song;
        let active = |id: &str| project.instances.get(id).is_some_and(|inst| {
            owns_in(song, inst) && inst.start_frame <= frame && frame < inst.end_frame()
                && project.cues.get(&inst.cue_id).is_some_and(|cue| inst.is_emitting(cue))
        });
        let mut releases = Vec::new();
        self.holds.retain(|(id, cue, _)| {
            if active(id) {
                self.fired.insert(id.clone());
                true
            } else {
                releases.push(SchedAction::HoldEnd { instance_id: id.clone(), cue_id: cue.clone(), epoch });
                false
            }
        });
        self.floats.retain_mut(|(id, last)| {
            if !active(id) { return false; }
            self.fired.insert(id.clone());
            *last = (*last).min(frame.saturating_sub(FLOAT_PERIOD_FRAMES));
            true
        });
        let offset = song.as_deref().map_or(project.offset_frames, |id| project.song_offset(id));
        let active_smpte = |id: &str, end: u64| {
            frame < end && project.cues.get(id).is_some_and(|cue| {
                cue.smpte_frame.and_then(|at| at.checked_sub(offset))
                    .is_some_and(|start| start <= frame)
            })
        };
        self.smpte_holds.retain(|(id, end)| {
            if active_smpte(id, *end) {
                self.smpte_fired.insert(id.clone());
                true
            } else {
                releases.push(SchedAction::Smpte { cue_id: id.clone(), phase: SmptePhase::HoldEnd, epoch });
                false
            }
        });
        self.smpte_floats.retain_mut(|(id, next, end)| {
            if !active_smpte(id, *end) { return false; }
            self.smpte_fired.insert(id.clone());
            *next = (*next).min(frame);
            true
        });
        releases
    }

    pub(crate) fn include_start_on_first_tick(&mut self) {
        self.include_start = true;
    }

    pub fn lookahead_frames(&self) -> u64 { self.lookahead_frames }

    pub fn set_lookahead_frames(&mut self, n: u64) { self.lookahead_frames = n; }

    pub fn active_holds(&self) -> &[(String, String, u64)] { &self.holds }

    pub(crate) fn active_hold_count(&self) -> usize {
        self.holds.len() + self.smpte_holds.len()
    }

    pub(crate) fn invalidate_index(&mut self) {
        self.index_stamp = None;
    }

    /// Point the scheduler at the song that is actually playing.
    ///
    /// Changing songs clears the fire ledger: the new song's timeline starts from
    /// its own playhead, so "already fired" from the previous song is meaningless.
    pub fn set_song(&mut self, song: Option<String>) {
        if self.song != song {
            self.song = song;
            self.fired.clear();
            self.last_frame = None;
            self.include_start = false;
            self.index_stamp = None;
        }
    }

    pub fn song(&self) -> Option<&str> { self.song.as_deref() }

    /// Keep the fire ledger if a playback limit is enabled behind the playhead.
    /// Return whether the end frame still needs a scheduler pass.
    pub(crate) fn prepare_playback_end(&mut self, frame: u64) -> bool {
        if self.last_frame.is_some_and(|last| last >= frame) {
            self.last_frame = Some(frame);
            false
        } else {
            true
        }
    }

    /// Advance to `frame` and emit the actions that must happen now.
    pub fn advance(&mut self, project: &Project, frame: u64) -> Vec<SchedAction> {
        let mut actions = Vec::new();
        // Only a freshly prepared song starts at zero even on a late first tick.
        // Epoch changes (including seeks) discard this override.
        let initial = if std::mem::take(&mut self.include_start) { 0 } else { frame };
        // A normal first pass starts at the current frame to avoid replaying history.
        // Subsequent passes start one frame after the last processed frame so a
        // late pass catches up over the whole gap instead of skipping it.
        let first_pass = self.last_frame.is_none();
        let from = self.last_frame.map(|f| f.saturating_add(1)).unwrap_or(initial);
        let to = frame + self.lookahead_frames;
        self.last_frame = Some(frame);

        self.ensure_index(project);

        let start = self.index.partition_point(|(f, _)| *f < from);
        let end = self.index.partition_point(|(f, _)| *f <= to);
        if first_pass {
            // A seek into an envelope starts at its current value. Leave
            // static Float and Trigger scheduling to their normal start scan.
            self.envelopes.clear();
            self.floats.retain(|(id, _)| project.instances.get(id)
                .is_some_and(|inst| inst.envelope.is_empty()));
            for (_, id) in &self.index[..start] {
                let Some(inst) = project.instances.get(id) else { continue };
                if inst.mode == CueMode::Float && !inst.envelope.is_empty()
                    && self.owns(inst) && frame < inst.end_frame()
                {
                    self.floats.push((id.clone(), inst.start_frame));
                }
            }
        }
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
                CueMode::Trigger => actions.push(SchedAction::Trigger {
                    instance_id: inst.id.clone(),
                    cue_id: inst.cue_id.clone(),
                    epoch: self.epoch,
                }),
                CueMode::Float => {
                    if inst.envelope.is_empty() {
                        actions.push(SchedAction::Trigger {
                            instance_id: inst.id.clone(),
                            cue_id: inst.cue_id.clone(),
                            epoch: self.epoch,
                        });
                    } else {
                        if frame >= inst.end_frame() { continue; }
                        // Even if this pass crosses the start between ticks,
                        // send the curve's boundary value before catch-up.
                        let value = envelope_value(&inst.envelope, 0);
                        actions.push(SchedAction::EnvelopeTick {
                            instance_id: inst.id.clone(),
                            cue_id: inst.cue_id.clone(),
                            epoch: self.epoch,
                            value_milli: value,
                        });
                        self.envelopes.push((inst.id.clone(), value));
                    }
                    self.floats.push((inst.id.clone(), t));
                }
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

        // Float: while the playhead is inside the block, keep asserting the payload.
        // Dropped (not deferred) once the window closes, so a Float block that has
        // scrolled past never leaves a parameter stuck at its last value.
        let mut still_floating: Vec<(String, u64)> = Vec::with_capacity(self.floats.len());
        let floats = std::mem::take(&mut self.floats);
        for (id, last) in floats {
            let Some(inst) = project.instances.get(&id) else { continue };
            if !owns_in(&self.song, inst) { continue; }
            let Some(cue) = project.cues.get(&inst.cue_id) else { continue };
            if !inst.is_emitting(cue) { continue; }
            if frame >= inst.end_frame() { continue; }
            // A block with a drawn envelope is driven by that curve, frame by
            // frame, instead of by the five-hertz static re-assert below.
            if !inst.envelope.is_empty() {
                let at = frame.saturating_sub(inst.start_frame);
                let value = envelope_value(&inst.envelope, at);
                let previous = self.envelopes.iter().find(|(i, _)| i == &id).map(|(_, v)| *v);
                if previous != Some(value) {
                    actions.push(SchedAction::EnvelopeTick {
                        instance_id: id.clone(),
                        cue_id: inst.cue_id.clone(),
                        epoch: self.epoch,
                        value_milli: value,
                    });
                    match self.envelopes.iter_mut().find(|(i, _)| i == &id) {
                        Some(slot) => slot.1 = value,
                        None => self.envelopes.push((id.clone(), value)),
                    }
                }
                still_floating.push((id, last));
                continue;
            }
            if frame >= last + FLOAT_PERIOD_FRAMES {
                actions.push(SchedAction::FloatTick {
                    instance_id: id.clone(),
                    cue_id: inst.cue_id.clone(),
                    epoch: self.epoch,
                });
                still_floating.push((id, frame));
            } else {
                still_floating.push((id, last));
            }
        }
        self.floats = still_floating;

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

        self.advance_smpte(project, from, frame, &mut actions);
        actions
    }

    fn advance_smpte(&mut self, project: &Project, from: u64, frame: u64, actions: &mut Vec<SchedAction>) {
        let epoch = self.epoch;
        let song = self.song.as_deref();
        let eligible = |cue_id: &str| {
            project.cues.get(cue_id).filter(|cue| {
                song.is_some() && cue.folder_id.as_deref() == song && cue.smpte_frame.is_some()
                    && cue.default_enabled && cue.targets_something()
            })
        };
        let action = |cue_id: &str, phase| SchedAction::Smpte {
            cue_id: cue_id.to_owned(), phase, epoch,
        };
        // Release an old assertion even if its cue was edited or removed.
        self.smpte_holds.retain(|(cue, end)| {
            if frame < *end && eligible(cue).is_some() { return true; }
            actions.push(action(cue, SmptePhase::HoldEnd));
            false
        });
        self.smpte_floats.retain_mut(|(cue, next, end)| {
            if frame >= *end || !eligible(cue).is_some_and(|c| c.default_mode == CueMode::Float) {
                return false;
            }
            if frame >= *next {
                actions.push(action(cue, SmptePhase::Trigger));
                *next = frame.saturating_add(FLOAT_PERIOD_FRAMES);
            }
            true
        });

        // Anchors fire on their frame. Ordinary timeline lookahead does not
        // send them early, and a new epoch does not replay earlier anchors.
        if from > frame { return; }
        let start = self.smpte_index.partition_point(|(at, _)| *at < from);
        let end = self.smpte_index.partition_point(|(at, _)| *at <= frame);
        for (at, id) in &self.smpte_index[start..end] {
            let Some(cue) = eligible(id) else { continue };
            if !self.smpte_fired.insert(id.clone()) { continue; }
            let end = at.saturating_add(cue.default_duration_frames.max(1));
            match cue.default_mode {
                CueMode::Trigger => actions.push(action(id, SmptePhase::Trigger)),
                CueMode::Hold if frame < end => {
                    actions.push(action(id, SmptePhase::HoldStart));
                    self.smpte_holds.push((id.clone(), end));
                }
                CueMode::Float if frame < end => {
                    actions.push(action(id, SmptePhase::Trigger));
                    let next = frame.saturating_add(FLOAT_PERIOD_FRAMES);
                    self.smpte_floats.push((id.clone(), next, end));
                }
                _ => {}
            }
        }
    }

    fn owns(&self, inst: &CueInstance) -> bool {
        owns_in(&self.song, inst)
    }

    /// Rebuild the sorted index when the document or the song changes.
    fn ensure_index(&mut self, project: &Project) {
        let stamp = (project.instances.len(), project.revision);
        if self.index_stamp == Some(stamp) { return; }
        let song = self.song.clone();
        self.index = project
            .instances
            .values()
            .filter(|i| song.as_deref().map(|s| i.folder_id == s).unwrap_or(false))
            .map(|i| (i.start_frame, i.id.clone()))
            .collect();
        self.index.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        self.smpte_index.clear();
        if let Some(song) = song.as_deref() {
            let offset = project.song_offset(song);
            self.smpte_index.extend(project.cues.values().filter_map(|cue| {
                if cue.folder_id.as_deref() != Some(song) { return None; }
                let at = cue.smpte_frame?.checked_sub(offset)?;
                Some((at, cue.id.clone()))
            }));
            self.smpte_index.sort_unstable();
        }
        self.index_stamp = Some(stamp);
    }

    /// Release every hold. Must be called on stop/pause so external parameters do
    /// not stay asserted (the reference does the same).
    pub fn release_all_holds(&mut self) -> Vec<SchedAction> {
        let mut out = Vec::new();
        for (id, cue, _) in self.holds.drain(..) {
            out.push(SchedAction::HoldEnd { instance_id: id, cue_id: cue, epoch: self.epoch });
        }
        out.extend(self.smpte_holds.drain(..).map(|(cue_id, _)| SchedAction::Smpte {
            cue_id, phase: SmptePhase::HoldEnd, epoch: self.epoch,
        }));
        self.smpte_floats.clear();
        // A Float block that is left behind by a seek must stop repeating too, and
        // an envelope must forget its last value so the first frame after a seek is
        // sent rather than suppressed as "unchanged".
        self.floats.clear();
        self.envelopes.clear();
        out
    }

    /// Clear fired state (used on full stop).
    pub fn reset(&mut self) {
        self.fired.clear();
        self.smpte_fired.clear();
        self.smpte_holds.clear();
        self.smpte_floats.clear();
        self.holds.clear();
        self.floats.clear();
        self.envelopes.clear();
        self.last_frame = None;
        self.include_start = false;
        self.index_stamp = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::instance::{CueInstance, EnvPoint};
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

#[cfg(test)]
mod acceptance_scheduler_tests {
    //! Phase 13 acceptance matrix, S01–S06.
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::instance::{CueInstance, EnvPoint};
    use crate::model::project::Project;

    fn cue_in(p: &mut Project, folder: &str, id: &str, addr: &str) {
        let mut c = Cue::new(id, id);
        c.osc_address = addr.into();
        c.folder_id = Some(folder.into());
        p.add_cue_to_folder(c, folder).unwrap();
    }

    fn place(p: &mut Project, inst_id: &str, cue_id: &str, start: u64, track: &str, dur: u64) {
        let cue = p.cues.get(cue_id).unwrap().clone();
        let mut i = CueInstance::from_cue(inst_id, &cue, start, track);
        i.duration_frames = dur;
        p.add_instance(i).unwrap();
    }

    #[test]
    fn s01_only_the_playing_song_fires_and_selection_does_not_change_that() {
        let mut p = Project::new("t");
        p.add_folder("b2", "Bài 2").unwrap();
        cue_in(&mut p, "main", "a1", "/a1");
        cue_in(&mut p, "main", "a2", "/a2");
        cue_in(&mut p, "main", "a3", "/a3");
        cue_in(&mut p, "b2", "b1", "/b1");
        cue_in(&mut p, "b2", "b2", "/b2");
        for (id, cue, at) in [("i1", "a1", 150u64), ("i2", "a2", 300), ("i3", "a3", 450)] {
            place(&mut p, id, cue, at, "v1", 45);
        }
        for (id, cue, at) in [("j1", "b1", 150u64), ("j2", "b2", 300)] {
            place(&mut p, id, cue, at, "v1", 45);
        }

        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let mut fired: Vec<String> = Vec::new();
        for f in 0..500u64 {
            for a in s.advance(&p, f) { fired.push(a.cue_id().to_string()); }
        }
        fired.sort();
        assert_eq!(fired, vec!["a1", "a2", "a3"],
                   "only the playing song's cues may fire, regardless of what the operator views");
    }

    #[test]
    fn s02_one_cue_placed_three_times_fires_three_times() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "OPENING", "/open");
        for (id, at) in [("i1", 150u64), ("i2", 600), ("i3", 1200)] {
            place(&mut p, id, "OPENING", at, "v1", 45);
        }
        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let mut count = 0;
        for f in 0..1300u64 { count += s.advance(&p, f).len(); }
        assert!(count >= 3, "all three appearances must fire, got {count}");
    }

    #[test]
    fn s03_each_appearance_holds_for_its_own_length() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "H", "/h");
        p.cues.get_mut("H").unwrap().default_mode = CueMode::Hold;
        for (id, at, dur) in [("i1", 0u64, 90u64), ("i2", 150, 150), ("i3", 400, 60)] {
            let cue = p.cues.get("H").unwrap().clone();
            let mut i = CueInstance::from_cue(id, &cue, at, "v1");
            i.mode = CueMode::Hold;
            i.duration_frames = dur;
            p.add_instance(i).unwrap();
        }
        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));

        // Step to just after i1's end but before i2 starts: exactly one release.
        let mut ends = Vec::new();
        for f in 0..100u64 { ends.extend(s.advance(&p, f).into_iter().filter(|a| matches!(a, SchedAction::HoldEnd { .. }))); }
        assert_eq!(ends.len(), 1, "the 3-second appearance must be the one to end");
        assert!(matches!(&ends[0], SchedAction::HoldEnd { instance_id, .. } if instance_id == "i1"));
    }

    #[test]
    fn s04_a_disabled_appearance_is_skipped_but_its_siblings_fire() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "Q", "/q");
        place(&mut p, "i1", "Q", 0, "v1", 45);
        place(&mut p, "i2", "Q", 100, "v1", 45);
        place(&mut p, "i3", "Q", 200, "v1", 45);
        p.instances.get_mut("i2").unwrap().enabled = false;

        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let mut fired = Vec::new();
        for f in 0..300u64 {
            for a in s.advance(&p, f) { fired.push(a.instance_id().to_string()); }
        }
        fired.sort();
        assert!(fired.contains(&"i1".to_string()));
        assert!(fired.contains(&"i3".to_string()));
        assert!(!fired.contains(&"i2".to_string()), "the disabled appearance must stay silent");
    }

    #[test]
    fn s05_appearances_carry_distinct_arguments() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "Q", "/q");
        for (id, at, arg) in [("i1", 0u64, 1i32), ("i2", 100, 2)] {
            let cue = p.cues.get("Q").unwrap().clone();
            let mut i = CueInstance::from_cue(id, &cue, at, "v1");
            i.args = vec![OscArg::Int(arg)];
            p.add_instance(i).unwrap();
        }
        // The scheduler only names the instance; the payload is proven in engine tests.
        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let a = s.advance(&p, 0);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].instance_id(), "i1");
        let b = { let mut s2 = CueScheduler::new(0); s2.set_song(Some("main".into()));
                  s2.advance(&p, 100) };
        assert_eq!(b[0].instance_id(), "i2");
        assert_ne!(p.instances["i1"].args, p.instances["i2"].args);
    }

    #[test]
    fn s06_each_appearance_keeps_its_own_lane() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "Q", "/q");
        for (id, at, track) in [("i1", 0u64, "v3"), ("i2", 100, "v2"), ("i3", 200, "v1"), ("i4", 300, "r1")] {
            place(&mut p, id, "Q", at, track, 45);
        }
        let tracks: Vec<&str> = ["i1", "i2", "i3", "i4"].iter()
            .map(|id| p.instances[*id].track.as_str()).collect();
        assert_eq!(tracks, vec!["v3", "v2", "v1", "r1"]);

        // And all four still fire, because the lane is presentation, not a gate.
        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let mut fired = 0;
        for f in 0..400u64 { fired += s.advance(&p, f).len(); }
        assert_eq!(fired, 4);
    }
    #[test]
    fn s07_hidden_appearance_never_fires() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "Q", "/q");
        place(&mut p, "i1", "Q", 0, "v1", 10);
        p.instances.get_mut("i1").unwrap().hidden = true;
        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let mut fired = 0;
        for f in 0..30u64 { fired += s.advance(&p, f).len(); }
        assert_eq!(fired, 0, "Ẩn clip silences that appearance only");
    }

    #[test]
    fn s08_cue_switch_silences_every_appearance() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "Q", "/q");
        place(&mut p, "i1", "Q", 0, "v1", 10);
        place(&mut p, "i2", "Q", 100, "v2", 10);
        p.cues.get_mut("Q").unwrap().enabled = false;
        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let mut fired = 0;
        for f in 0..130u64 { fired += s.advance(&p, f).len(); }
        assert_eq!(fired, 0, "Bật cue off must gate the whole cue");
    }

    #[test]
    fn s09_float_repeats_while_the_block_runs() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "F", "/f");
        p.cues.get_mut("F").unwrap().default_mode = CueMode::Float;
        p.cues.get_mut("F").unwrap().default_args = vec![OscArg::Float(0.5)];
        place(&mut p, "i1", "F", 0, "v1", 60);

        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        let mut ticks = 0;
        for f in 0..60u64 {
            for a in s.advance(&p, f) {
                if matches!(a, SchedAction::FloatTick { .. }) { ticks += 1; }
            }
        }
        assert!(ticks >= 5, "Float must re-send ~5 Hz, got {ticks}");
    }

    #[test]
    fn s10_float_stops_at_the_end_of_its_block() {
        let mut p = Project::new("t");
        cue_in(&mut p, "main", "F", "/f");
        p.cues.get_mut("F").unwrap().default_mode = CueMode::Float;
        place(&mut p, "i1", "F", 0, "v1", 20);

        let mut s = CueScheduler::new(0);
        s.set_song(Some("main".into()));
        for f in 0..20u64 { s.advance(&p, f); }
        let after: Vec<SchedAction> = (20..80u64).flat_map(|f| s.advance(&p, f)).collect();
        assert!(!after.iter().any(|a| matches!(a, SchedAction::FloatTick { .. })),
                "a Float block must not keep firing past its end");
    }

    #[test]
    fn an_envelope_block_emits_one_value_per_frame_between_its_points() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let mut cue = Cue::new("e", "ENV");
        cue.folder_id = Some(song.clone());
        cue.osc_address = "/composition/layers/1/video/opacity".into();
        cue.default_mode = CueMode::Float;
        p.add_cue_to_folder(cue.clone(), &song).unwrap();
        let mut inst = CueInstance::from_cue("i1", &cue, 0, "r1");
        inst.envelope = vec![
            crate::model::instance::EnvPoint { at: 0, value_milli: 0 },
            crate::model::instance::EnvPoint { at: 10, value_milli: 1000 },
        ];
        inst.duration_frames = 20;
        p.add_instance(inst).unwrap();
        let mut s = CueScheduler::new(0);
        s.set_song(Some(song));
        let mut values = Vec::new();
        for f in 0..=11u64 {
            for a in s.advance(&p, f) {
                if let SchedAction::EnvelopeTick { value_milli, .. } = a { values.push(value_milli); }
            }
        }
        assert!(values.len() >= 10, "one value per frame, got {values:?}");
        assert_eq!(values[0], 0);
        assert!(values.contains(&500));
        assert!(values.iter().all(|v| *v <= 1000));
    }

    #[test]
    fn an_envelope_eases_into_extrema_without_overshooting_or_moving_the_plateau() {
        let pts = [
            EnvPoint { at: 0, value_milli: 0 },
            EnvPoint { at: 4, value_milli: 800 },
            EnvPoint { at: 8, value_milli: 800 },
            EnvPoint { at: 12, value_milli: 0 },
        ];
        assert_eq!([2, 4, 6, 8, 10, 12].map(|at| envelope_value(&pts, at)),
            [500, 800, 800, 800, 500, 0]);
        assert!((0..=12).all(|at| envelope_value(&pts, at) <= 800));
    }

    #[test]
    fn envelope_values_survive_duplicate_unsorted_and_huge_points() {
        // Duplicate instants must not divide by zero.
        let dup = [EnvPoint { at: 5, value_milli: 100 }, EnvPoint { at: 5, value_milli: 900 }];
        let d = envelope_value(&dup, 5);
        assert!(d == 100 || d == 900, "a duplicate instant resolves to one of its values, got {d}");
        // The same duplicate *between* real points must not divide by zero either.
        let mid_dup = [
            EnvPoint { at: 0, value_milli: 0 },
            EnvPoint { at: 10, value_milli: 400 },
            EnvPoint { at: 10, value_milli: 800 },
            EnvPoint { at: 20, value_milli: 1000 },
        ];
        let m = envelope_value(&mid_dup, 10);
        assert!(m <= 1000, "got {m}");
        // Out-of-order points from an older file or a hand-edited JSON.
        let messy = [EnvPoint { at: 20, value_milli: 1000 }, EnvPoint { at: 0, value_milli: 0 }];
        assert_eq!(envelope_value(&messy, 0), 0);
        assert_eq!(envelope_value(&messy, 20), 1000);
        // Frame numbers past u32 must interpolate, not wrap or panic.
        let far = [
            EnvPoint { at: 0, value_milli: 0 },
            EnvPoint { at: u32::MAX as u64 * 4, value_milli: 1000 },
        ];
        let mid = envelope_value(&far, u32::MAX as u64 * 2);
        assert!((400..=600).contains(&mid), "got {mid}");
        // Values written outside the range are clamped on the way out.
        let wild = [EnvPoint { at: 0, value_milli: 5000 }, EnvPoint { at: 10, value_milli: 65000 }];
        assert!(envelope_value(&wild, 5) <= 1000);
    }

    #[test]
    fn envelope_values_clamp_outside_the_point_range() {
        let pts = [crate::model::instance::EnvPoint { at: 5, value_milli: 200 },
                   crate::model::instance::EnvPoint { at: 6, value_milli: 800 }];
        assert_eq!(envelope_value(&pts, 0), 200);
        assert_eq!(envelope_value(&pts, 99), 800);
        assert_eq!(envelope_value(&[], 3), 0);
        assert_eq!(envelope_value(&[crate::model::instance::EnvPoint { at: 9, value_milli: 999 }], 0), 999);
    }

    #[test]
    fn a_seek_clears_envelope_state() {
        let mut p = Project::new("t");
        let song = p.active_folder_id.clone();
        let mut cue = Cue::new("e", "ENV");
        cue.folder_id = Some(song.clone());
        cue.osc_address = "/x".into();
        cue.default_mode = CueMode::Float;
        p.add_cue_to_folder(cue.clone(), &song).unwrap();
        let mut inst = CueInstance::from_cue("i1", &cue, 0, "r1");
        inst.envelope = vec![crate::model::instance::EnvPoint { at: 0, value_milli: 0 }];
        inst.duration_frames = 20;
        p.add_instance(inst).unwrap();
        let mut s = CueScheduler::new(0);
        s.set_song(Some(song));
        s.advance(&p, 0);
        s.release_all_holds();
        assert!(s.advance(&p, 1).iter().all(|a| !matches!(a, SchedAction::EnvelopeTick { .. })),
                "a release must stop the envelope, not keep emitting");
    }
}
