//! Keep the mixer's timeline voices in step with the document.
//!
//! A voice used to be a snapshot taken when the clip was created: its start, its
//! length and its source offset were copied once and never revised. Moving an
//! audio clip therefore changed the drawing but not the sound — the decoder kept
//! playing at the old timeline position until Stop/Play rebuilt everything.
//!
//! The document is the single source of truth. Every mutation reconciles the
//! voice list against the clips: windows are updated in place, voices whose clip
//! disappeared are dropped, and duplicate voices for one clip are collapsed.
//! Updating a window invalidates the voice's rendered position so the mixer
//! re-anchors on the next block (silence before the new start, the correct source
//! offset when the playhead is already inside the clip).

use crate::audio::mixer::{Mixer, Voice};
use crate::audio::source::AudioSource;
use crate::model::Project;

/// One audio appearance as the mixer needs to see it.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceWindow {
    pub clip_id: String,
    pub media_id: String,
    /// Song that owns the clip; the mixer only sounds the playing song.
    pub folder: Option<String>,
    pub start_frame: u64,
    pub duration_frames: u64,
    /// Seconds into the file where the clip begins (left trim).
    pub source_in_secs: f64,
    pub gain: f32,
    pub fade_start: bool,
    pub fade_end: bool,
}

/// The windows the document currently describes.
///
/// Ordered by start frame so a reconcile adds voices in timeline order, which
/// keeps the mixer's iteration deterministic.
pub fn windows_for(project: &Project) -> Vec<VoiceWindow> {
    let mut starts = std::collections::HashMap::new();
    let mut ends = std::collections::HashMap::new();
    let rates: std::collections::HashMap<_, _> = project.media.iter()
        .filter(|media| media.sample_rate != 0)
        .map(|media| (media.id.as_str(), media.sample_rate)).collect();
    let fps = project.rate.as_f64();
    for clip in project.clips.values() {
        let Some(media) = clip.media_id.as_deref() else { continue };
        if clip.duration_frames == 0 { continue; }
        let folder = clip.folder_id.as_deref();
        let track = clip.track.as_str();
        starts.insert((media, folder, track, clip.start_frame), clip.source_in_secs);
        let end = clip.start_frame.saturating_add(clip.duration_frames);
        ends.insert((media, folder, track, end), clip.source_in_secs + clip.duration_frames as f64 / fps);
    }
    let mut out: Vec<VoiceWindow> = project
        .clips
        .values()
        .filter_map(|c| {
            let media_id = c.media_id.as_ref()?;
            let key = (media_id.as_str(), c.folder_id.as_deref(), c.track.as_str());
            let tolerance = 1.0 / f64::from(rates.get(key.0).copied().unwrap_or(48_000));
            let end_frame = c.start_frame.saturating_add(c.duration_frames);
            let source_end = c.source_in_secs + c.duration_frames as f64 / fps;
            let continuous = |other: Option<&f64>, source: f64| {
                other.is_some_and(|other| (other - source).abs() <= tolerance)
            };
            Some(VoiceWindow {
                clip_id: c.id.clone(),
                media_id: media_id.clone(),
                folder: c.folder_id.clone(),
                start_frame: c.start_frame,
                duration_frames: c.duration_frames,
                source_in_secs: c.source_in_secs.max(0.0),
                gain: super::mixer::master_gain_of(c.gain_db.clamp(-60.0, 12.0)),
                fade_start: !continuous(ends.get(&(key.0, key.1, key.2, c.start_frame)), c.source_in_secs),
                fade_end: !continuous(starts.get(&(key.0, key.1, key.2, end_frame)), source_end),
            })
        })
        .collect();
    out.sort_by(|a, b| a.start_frame.cmp(&b.start_frame).then(a.clip_id.cmp(&b.clip_id)));
    out
}

/// Windows belonging to one song.
///
/// The mixer must only hold voices for the playback context. Keeping every
/// song's decoders alive meant a new song inherited the previous song's audio
/// state; `sync_timeline_audio` therefore only passes the song the transport
/// currently owns, and passes no windows at all while stopped.
pub fn windows_for_song(project: &Project, song: &str) -> Vec<VoiceWindow> {
    windows_for(project)
        .into_iter()
        .filter(|w| w.folder.as_deref() == Some(song))
        .collect()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncStats {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

/// One existing voice whose window the document has changed.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceUpdate {
    pub id: String,
    pub start_frame: u64,
    pub duration_frames: u64,
    pub source_offset: u64,
    pub gain: f32,
    pub fade_start: bool,
    pub fade_end: bool,
    pub folder: Option<String>,
    /// Shift applied to the voice's rendered position. A trim that keeps the
    /// source mapping under the playhead must not look like a seek, so the
    /// position is moved with the start instead of being zeroed.
    pub rendered_shift: f64,
    /// True when the mapping from show time to source time changed, so the
    /// decoder must re-anchor on the next block.
    pub reseek: bool,
}

/// Work split out of `reconcile` so callers can open sources outside a lock.
#[derive(Debug, Default)]
pub struct SyncPlan {
    /// Voice positions to remove, by mixer index. Indices, not ids: two voices can
    /// share an id, and dropping by id would also drop the survivor.
    pub drop: Vec<usize>,
    pub updates: Vec<VoiceUpdate>,
    pub additions: Vec<VoiceWindow>,
}

/// How many source frames one show frame covers for a voice.
fn src_per_show(mixer: &Mixer, rate: u32) -> f64 {
    rate as f64 / mixer.rate().as_f64().max(1.0)
}

/// Inspect the mixer and decide what has to change. Read-only: safe to call
/// under a short lock, with decoder opening done after the lock is released.
pub fn plan(mixer: &Mixer, windows: &[VoiceWindow]) -> SyncPlan {
    let mut plan = SyncPlan::default();
    let ids: Vec<&str> = windows.iter().map(|w| w.clip_id.as_str()).collect();

    // Drop voices whose clip is gone, and collapse accidental duplicates of the
    // same clip so one file cannot be rendered twice.
    let mut seen: Vec<String> = Vec::with_capacity(ids.len());
    for (i, v) in mixer.voices().iter().enumerate() {
        if v.is_preview() { continue; }
        if !ids.contains(&v.id.as_str()) {
            plan.drop.push(i);
            continue;
        }
        if seen.iter().any(|s| s == &v.id) {
            plan.drop.push(i);
            continue;
        }
        seen.push(v.id.clone());
    }

    for w in windows {
        let Some(v) = mixer.voices().iter().find(|v| v.id == w.clip_id) else {
            plan.additions.push(w.clone());
            continue;
        };
        let rate = v.source.format().sample_rate.max(1);
        let offset = (w.source_in_secs * rate as f64).round() as u64;
        let changed = v.start_frame != w.start_frame
            || v.duration_frames != w.duration_frames
            || v.source_offset != offset
            || v.folder != w.folder
            || v.gain != w.gain
            || v.fade_start != w.fade_start
            || v.fade_end != w.fade_end;
        if !changed { continue; }
        // Source position (in source frames) at show frame 0 for this clip. When
        // it is unchanged, the same show instant reads the same source sample, so
        // trimming an edge must not re-seek the decoder. A left trim moves both
        // start and source in by the same amount; a right trim moves neither.
        let k = src_per_show(mixer, rate);
        let old_ref = v.source_offset as f64 - v.start_frame as f64 * k;
        let new_ref = offset as f64 - w.start_frame as f64 * k;
        let reseek = (new_ref - old_ref).abs() > 1.5;
        // rendered_frames counts from the clip start, so moving the start moves it
        // by the opposite amount and the drift the mixer sees stays zero.
        let rendered_shift = if reseek { 0.0 } else { v.start_frame as f64 - w.start_frame as f64 };
        plan.updates.push(VoiceUpdate {
            id: w.clip_id.clone(),
            start_frame: w.start_frame,
            duration_frames: w.duration_frames,
            source_offset: offset,
            folder: w.folder.clone(),
            gain: w.gain,
            fade_start: w.fade_start,
            fade_end: w.fade_end,
            rendered_shift,
            reseek,
        });
    }
    plan
}

/// Apply a plan. Sources must be in `plan.additions` order; `None` skips one.
pub fn apply(
    mixer: &mut Mixer, plan: &SyncPlan, sources: Vec<Option<Box<dyn AudioSource>>>,
) -> SyncStats {
    let mut stats = SyncStats::default();
    let before = mixer.voice_count();
    if !plan.drop.is_empty() {
        let mut i = 0usize;
        mixer.voices_mut().retain(|_| {
            let keep = !plan.drop.contains(&i);
            i += 1;
            keep
        });
    }
    stats.removed = before - mixer.voice_count();

    for u in &plan.updates {
        let Some(v) = mixer.voices_mut().iter_mut().find(|v| v.id == u.id) else { continue };
        v.start_frame = u.start_frame;
        v.duration_frames = u.duration_frames;
        v.source_offset = u.source_offset;
        v.folder = u.folder.clone();
        v.gain = u.gain;
        v.fade_start = u.fade_start;
        v.fade_end = u.fade_end;
        if u.reseek {
            // The clip no longer maps show time to the same source time (a move,
            // or a new in point): re-anchor on the next block.
            v.rendered_frames = 0.0;
            v.src_cursor = f64::NAN;
            v.hist_frames = 0;
            v.stream_pos = 0;
        } else if !v.src_cursor.is_nan() {
            // Playing voice with the same mapping: keep the decoder and the
            // resampler history, only move the rendered position with the start.
            v.rendered_frames += u.rendered_shift;
        }
        stats.updated += 1;
    }

    for (w, source) in plan.additions.iter().zip(sources) {
        let Some(source) = source else { continue };
        let rate = source.format().sample_rate.max(1);
        let mut v = Voice::new(w.clip_id.clone(), source, w.start_frame);
        v.duration_frames = w.duration_frames;
        v.source_offset = (w.source_in_secs * rate as f64).round() as u64;
        v.folder = w.folder.clone();
        v.gain = w.gain;
        v.fade_start = w.fade_start;
        v.fade_end = w.fade_end;
        mixer.add_voice(v);
        stats.added += 1;
    }
    stats
}

/// Make the mixer's timeline voices match `windows`.
///
/// `open` is only called for a window that has no voice yet, so a plain move
/// never re-opens a decoder (and never re-primes a compressed stream).
pub fn reconcile<F>(mixer: &mut Mixer, windows: &[VoiceWindow], mut open: F) -> SyncStats
where
    F: FnMut(&VoiceWindow) -> Option<Box<dyn AudioSource>>,
{
    let p = plan(mixer, windows);
    let sources: Vec<Option<Box<dyn AudioSource>>> =
        p.additions.iter().map(&mut open).collect();
    apply(mixer, &p, sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::source::SourceFormat;
    use crate::time::Rate;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A source whose samples encode their own position: sample = pos / n.
    /// Rendering it lets a test read the exact source offset that sounded.
    struct RampSource {
        n: u64,
        pos: u64,
        fmt: SourceFormat,
    }

    impl RampSource {
        fn new(n: u64) -> Self {
            RampSource { n, pos: 0, fmt: SourceFormat { sample_rate: 30, channels: 1 } }
        }
    }

    impl AudioSource for RampSource {
        fn format(&self) -> SourceFormat { self.fmt }
        fn frame_count(&self) -> u64 { self.n }
        fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
            let mut got = 0;
            for s in out.iter_mut().take(frames) {
                if self.pos >= self.n { break; }
                *s = (self.pos as f32 + 0.5) / self.n as f32;
                self.pos += 1;
                got += 1;
            }
            got
        }
        fn seek(&mut self, frame: u64) -> u64 {
            self.pos = frame.min(self.n);
            self.pos
        }
        fn finished(&self) -> bool { self.pos >= self.n }
    }

    fn b23_render(split: bool, seek: bool) -> Vec<f32> {
        let mut p = Project::new("edge");
        p.media.push(crate::model::MediaRef {
            id: "m".into(), name: "ramp".into(), relative_path: "media/ramp.wav".into(),
            original_path: None, sha256: None, duration_secs: 3.0, sample_rate: 48_000,
        });
        for (id, start, duration, source_in) in if split {
            vec![("a", 3, 30, 0.5), ("b", 33, 30, 1.5)]
        } else {
            vec![("a", 3, 60, 0.5)]
        } {
            let mut clip = crate::model::timeline::Clip::new(id, "a1", start, duration);
            clip.media_id = Some("m".into());
            p.clips.insert(id.into(), clip);
            if let Some(clip) = p.clips.get_mut(id) { clip.source_in_secs = source_in; }
        }
        let mut mixer = Mixer::new(Rate::FPS_30);
        reconcile(&mut mixer, &windows_for(&p), |_| Some(Box::new(RampSource {
            n: 150_000, pos: 0, fmt: SourceFormat { sample_rate: 48_000, channels: 1 },
        })));
        if seek {
            let mut after_seek = vec![0.0; 256];
            mixer.render_at(24.0, &mut after_seek, 1, 48_000);
            return after_seek;
        }
        let mut output = vec![0.0; 102_400];
        let mut position = 0.0;
        for chunk in output.chunks_mut(128) {
            position = mixer.render_at(position, chunk, 1, 48_000);
        }
        output
    }

    #[test]
    fn b23_discontinuous_edges_and_seek_have_small_sample_steps() {
        let mixed = b23_render(false, false);
        for edge in [4800, 100800] {
            let step = (mixed[edge] - mixed[edge - 1]).abs();
            assert!(step < 0.01, "step at {edge}: {step}");
        }
        let sought = b23_render(false, true);
        assert!(sought[0].abs() < 0.01);
        assert!(sought[200] > 0.25);
    }

    #[test]
    fn b23_a_contiguous_split_keeps_the_signal_at_the_join() {
        let one = b23_render(false, false);
        let split = b23_render(true, false);
        let boundary = 52_800;
        for i in (boundary - 200)..(boundary + 200) {
            assert!((one[i] - split[i]).abs() < 0.00002, "join changed sample {i}");
        }
    }

    fn window(id: &str, start: u64, dur: u64, in_secs: f64) -> VoiceWindow {
        VoiceWindow {
            clip_id: id.into(),
            media_id: "m".into(),
            folder: Some("f1".into()),
            start_frame: start,
            duration_frames: dur,
            source_in_secs: in_secs,
            gain: 1.0,
            fade_start: true,
            fade_end: true,
        }
    }

    #[test]
    fn clip_gain_updates_only_its_voice_without_reopening_or_seeking() {
        let mut p = Project::new("gain");
        for (id,start) in [("one",0), ("two",90)] {
            let mut clip = crate::model::timeline::Clip::new(id, "a1", start, 90);
            clip.media_id = Some("m".into());
            clip.folder_id = Some(p.active_folder_id.clone());
            p.clips.insert(id.into(),clip);
        }
        p.clips.get_mut("one").unwrap().gain_db = -6.0;
        let mut m = mixer_with(&windows_for(&p));
        assert!((m.voices()[0].gain - 0.501187).abs() < 1e-5);
        p.clips.get_mut("one").unwrap().gain_db = 6.0;
        let windows = windows_for(&p);
        let changes = plan(&m, &windows);
        assert_eq!(changes.updates.len(), 1);
        assert!(!changes.updates[0].reseek);
        reconcile(&mut m, &windows, |_| panic!("gain must reuse decoder"));
        assert!((m.voices()[0].gain - 1.995262).abs() < 1e-5);
        assert_eq!(m.voices()[1].gain, 1.0);
    }

    fn mixer_with(windows: &[VoiceWindow]) -> Mixer {
        let mut m = Mixer::new(Rate::FPS_30);
        reconcile(&mut m, windows, |_| Some(Box::new(RampSource::new(100_000))));
        m
    }

    /// Render one show frame at a 30 fps device rate and return the samples.
    fn render_frame(m: &mut Mixer, frame: f64) -> Vec<f32> {
        // One sample = exactly one show frame at a 30 fps device rate, so a test
        // can name the frame it renders without straddling a boundary.
        let mut out = vec![0.0f32; 1];
        m.set_audible_song(Some("f1".into()));
        m.render_at(frame, &mut out, 1, 30);
        out
    }

    #[test]
    fn moving_a_clip_updates_the_voice_window() {
        let mut m = mixer_with(&[window("c1", 0, 300, 0.0)]);
        assert_eq!(m.voices()[0].start_frame, 0);

        // Move the clip to 40 s (1200 frames) while it is playing.
        let stats = reconcile(&mut m, &[window("c1", 1200, 300, 0.0)], |_| {
            panic!("a move must not reopen the decoder")
        });
        assert_eq!(stats.updated, 1);
        assert_eq!(stats.added, 0);
        assert_eq!(m.voices().len(), 1);
        assert_eq!(m.voices()[0].start_frame, 1200);
    }

    #[test]
    fn a_clip_moved_ahead_of_the_playhead_is_silent() {
        let mut m = mixer_with(&[window("c1", 0, 3000, 0.0)]);
        // The playhead is at 20 s (600 frames): the clip was audible here.
        assert!(render_frame(&mut m, 600.0).iter().any(|s| *s != 0.0));

        reconcile(&mut m, &[window("c1", 1200, 3000, 0.0)], |_| None);
        assert!(
            render_frame(&mut m, 600.0).iter().all(|s| *s == 0.0),
            "a clip that now starts at 40 s must not sound at 20 s"
        );
        assert_eq!(m.stats().active_voices, 0,
                   "no active voice may remain for a clip that starts later");
    }

    #[test]
    fn the_moved_clip_starts_at_its_new_position_from_the_head_of_the_file() {
        let mut m = mixer_with(&[window("c1", 0, 300, 0.0)]);
        reconcile(&mut m, &[window("c1", 1200, 300, 0.0)], |_| None);
        // Still before the new start: silent.
        assert!(render_frame(&mut m, 1199.0).iter().all(|s| *s == 0.0));
        // First frame of the clip: source frame 0.
        let out = render_frame(&mut m, 1200.0);
        assert!(out[0] > 0.0 && out[0] < 3.0 / 100_000.0,
                "the clip must start at the head of the file, got {}", out[0]);
    }

    #[test]
    fn a_playhead_inside_the_moved_clip_uses_the_matching_source_offset() {
        // Clip is 300 frames long; move it to 40 s and put the playhead at 42 s
        // (60 frames into the clip). The source must be 60 frames in as well.
        let mut m = mixer_with(&[window("c1", 1200, 300, 0.0)]);
        reconcile(&mut m, &[window("c1", 1200, 300, 0.0)], |_| None);
        // First render after the move: the mixer re-anchors at show 1260.
        let out = render_frame(&mut m, 1260.0);
        let expected = (60.0 + 0.5) / 100_000.0;
        assert!((out[0] - expected).abs() < 1e-5,
                "source offset must match the playhead: got {} want {}", out[0], expected);
    }

    #[test]
    fn a_left_trim_is_applied_as_a_source_offset() {
        let mut m = mixer_with(&[window("c1", 0, 300, 10.0)]);
        // 10 s at 30 fps = 300 source frames.
        assert_eq!(m.voices()[0].source_offset, 300);
        let out = render_frame(&mut m, 0.0);
        let expected = (300.0 + 0.5) / 100_000.0;
        assert!((out[0] - expected).abs() < 1e-5, "got {}", out[0]);
    }

    #[test]
    fn a_removed_clip_drops_its_voice() {
        let mut m = mixer_with(&[window("c1", 0, 300, 0.0), window("c2", 400, 300, 0.0)]);
        assert_eq!(m.voices().len(), 2);
        let stats = reconcile(&mut m, &[window("c2", 400, 300, 0.0)], |_| None);
        assert_eq!(stats.removed, 1);
        assert_eq!(m.voices().len(), 1);
        assert_eq!(m.voices()[0].id, "c2");
    }

    #[test]
    fn duplicate_voices_for_one_clip_are_collapsed() {
        let mut m = Mixer::new(Rate::FPS_30);
        // Two engines used to register the same clip; only one may sound.
        for _ in 0..2 {
            let mut v = Voice::new("c1", Box::new(RampSource::new(100_000)), 0);
            v.duration_frames = 300;
            v.folder = Some("f1".into());
            m.add_voice(v);
        }
        assert_eq!(m.voices().len(), 2);
        reconcile(&mut m, &[window("c1", 0, 300, 0.0)], |_| None);
        assert_eq!(m.voices().len(), 1, "one clip must never render twice");
    }

    #[test]
    fn an_unchanged_window_never_touches_the_voice() {
        let mut m = mixer_with(&[window("c1", 0, 300, 0.0)]);
        render_frame(&mut m, 100.0);
        let cursor = m.voices()[0].src_cursor;
        let stats = reconcile(&mut m, &[window("c1", 0, 300, 0.0)], |_| {
            panic!("must not reopen")
        });
        assert_eq!(stats, SyncStats::default());
        assert_eq!(m.voices()[0].src_cursor, cursor, "a no-op sync must not disturb playback");
    }

    #[test]
    fn voices_only_sound_for_the_audible_song() {
        let mut m = mixer_with(&[window("c1", 0, 300, 0.0)]);
        let mut out = vec![0.0f32; 2];
        m.set_audible_song(Some("other".into()));
        m.render_at(10.0, &mut out, 1, 30);
        assert!(out.iter().all(|s| *s == 0.0), "another song's voice must be silent");

        m.set_audible_song(None);
        m.render_at(10.0, &mut out, 1, 30);
        assert!(out.iter().all(|s| *s == 0.0), "paused/stopped must silence timeline audio");
    }

    #[test]
    fn adding_audio_does_not_autoplay_until_the_transport_runs() {
        // Adding a clip builds its voice but must not sound: only a running
        // transport un-gates the mixer. This is the "thêm file là phát luôn" bug.
        let mut m = mixer_with(&[window("c1", 0, 3000, 0.0)]);
        let mut out = vec![0.0f32; 1];
        m.set_audible_song(None);
        m.render_at(0.0, &mut out, 1, 30);
        assert!(out.iter().all(|s| *s == 0.0), "a freshly added clip must be silent");

        // Pressing Play makes the clip at the playhead sound.
        m.set_audible_song(Some("f1".into()));
        m.render_at(0.0, &mut out, 1, 30);
        assert!(out[0] != 0.0, "the same voice must sound once the transport runs");
    }

    #[test]
    fn voice_windows_are_scoped_to_the_playing_song() {
        use crate::model::project::MediaRef;
        let mut p = Project::new("t");
        p.rate = Rate::FPS_30;
        p.media.push(MediaRef {
            id: "m1".into(), name: "a.wav".into(), relative_path: "media/a.wav".into(),
            original_path: None, sha256: None, duration_secs: 60.0, sample_rate: 48000,
        });
        let main = p.active_folder_id.clone();
        let a = p.place_audio("m1", "a1", 0, 30.0).unwrap();
        let b_song = p.create_folder("Bài 2").unwrap();
        let b = p.place_audio("m1", "a1", 0, 30.0).unwrap();

        let all = windows_for(&p);
        assert_eq!(all.len(), 2);
        let only_b = windows_for_song(&p, &b_song);
        assert_eq!(only_b.len(), 1);
        assert_eq!(only_b[0].clip_id, b);
        let only_a = windows_for_song(&p, &main);
        assert_eq!(only_a.len(), 1);
        assert_eq!(only_a[0].clip_id, a);
    }

    // ---- trim behaviour ---------------------------------------------------
    //
    // A trim must not disturb a clip that is already sounding. Only a change in
    // the show-time → source-time mapping (a move, or a new in point) requires a
    // re-seek; trimming the far edge never does.

    /// A source that records how often it was seeked.
    struct CountingSource {
        n: u64,
        pos: u64,
        seeks: Arc<AtomicUsize>,
        fmt: SourceFormat,
    }

    impl AudioSource for CountingSource {
        fn format(&self) -> SourceFormat { self.fmt }
        fn frame_count(&self) -> u64 { self.n }
        fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
            let mut got = 0;
            for s in out.iter_mut().take(frames) {
                if self.pos >= self.n { break; }
                *s = (self.pos as f32 + 0.5) / self.n as f32;
                self.pos += 1;
                got += 1;
            }
            got
        }
        fn seek(&mut self, frame: u64) -> u64 {
            self.seeks.fetch_add(1, Ordering::SeqCst);
            self.pos = frame.min(self.n);
            self.pos
        }
        fn finished(&self) -> bool { self.pos >= self.n }
    }

    fn counting_mixer(windows: &[VoiceWindow]) -> (Mixer, Arc<AtomicUsize>) {
        let seeks = Arc::new(AtomicUsize::new(0));
        let mut m = Mixer::new(Rate::FPS_30);
        let s2 = seeks.clone();
        reconcile(&mut m, windows, move |_| {
            Some(Box::new(CountingSource {
                n: 100_000, pos: 0, seeks: s2.clone(),
                fmt: SourceFormat { sample_rate: 30, channels: 1 },
            }) as Box<dyn AudioSource>)
        });
        (m, seeks)
    }

    #[test]
    fn trimming_the_right_edge_leaves_the_source_mapping_alone() {
        let p0 = plan(&mixer_with(&[window("c1", 0, 300, 0.0)]), &[window("c1", 0, 200, 0.0)]);
        assert_eq!(p0.updates.len(), 1);
        assert!(!p0.updates[0].reseek, "a shorter clip still reads the same samples");
        assert_eq!(p0.updates[0].rendered_shift, 0.0);
    }

    #[test]
    fn a_left_trim_shifts_start_and_source_together_without_a_reseek() {
        // 10 s in and 300 frames later: the same show instants map to the same
        // source frames, so the mapping is unchanged (only its window moved).
        let p1 = plan(&mixer_with(&[window("c1", 0, 300, 0.0)]), &[window("c1", 300, 300, 10.0)]);
        assert!(!p1.updates[0].reseek, "a left trim must not force a decoder seek");
        // rendered position moves with the start so the drift stays zero.
        assert_eq!(p1.updates[0].rendered_shift, -300.0);
    }

    #[test]
    fn a_left_trim_while_playing_does_not_seek() {
        let (mut m, seeks) = counting_mixer(&[window("c1", 0, 3000, 0.0)]);
        render_frame(&mut m, 100.0);
        let calls = seeks.load(Ordering::SeqCst);
        // Trim 20 frames off the left edge: start and in point move together.
        reconcile(&mut m, &[window("c1", 20, 2980, 20.0 / 30.0)], |_| {
            panic!("a trim must not reopen the decoder")
        });
        render_frame(&mut m, 101.0);
        assert_eq!(seeks.load(Ordering::SeqCst), calls, "no seek on a left trim");
    }

    #[test]
    fn a_right_trim_while_playing_does_not_seek() {
        let (mut m, seeks) = counting_mixer(&[window("c1", 0, 3000, 0.0)]);
        render_frame(&mut m, 100.0);
        let calls = seeks.load(Ordering::SeqCst);
        reconcile(&mut m, &[window("c1", 0, 2000, 0.0)], |_| None);
        render_frame(&mut m, 101.0);
        assert_eq!(seeks.load(Ordering::SeqCst), calls, "no seek on a right trim");
    }

    #[test]
    fn a_left_trim_keeps_the_waveform_aligned_under_the_playhead() {
        let (mut m, _) = counting_mixer(&[window("c1", 0, 3000, 0.0)]);
        // Anchor at show 100 so src_cursor is real, not NaN.
        render_frame(&mut m, 100.0);
        reconcile(&mut m, &[window("c1", 20, 2980, 20.0 / 30.0)], |_| None);
        // The next show frame maps to the same source sample as before the trim:
        // 101 frames into the file.
        let out = render_frame(&mut m, 101.0);
        let want = (101.0 + 0.5) / 100_000.0;
        assert!((out[0] - want).abs() < 1e-5,
                "the left trim must not slide the audio: got {} want {}", out[0], want);
    }

    #[test]
    fn moving_a_clip_while_playing_still_reseeks() {
        let p2 = plan(&mixer_with(&[window("c1", 0, 300, 0.0)]), &[window("c1", 1200, 300, 0.0)]);
        assert!(p2.updates[0].reseek, "a move changes the mapping and must re-anchor");
    }

    #[test]
    fn a_trim_while_stopped_is_applied_without_any_voice_reset_alarm() {
        let mut m = mixer_with(&[window("c1", 0, 300, 0.0)]);
        // Never rendered: src_cursor is NaN, so the shift has nothing to move.
        let stats = reconcile(&mut m, &[window("c1", 30, 270, 1.0)], |_| None);
        assert_eq!(stats.updated, 1);
        assert!(m.voices()[0].src_cursor.is_nan());
        let out = render_frame(&mut m, 30.0);
        let want = (30.0 + 0.5) / 100_000.0;
        assert!((out[0] - want).abs() < 1e-5, "got {}", out[0]);
    }

    #[test]
    fn a_move_and_a_trim_in_one_edit_reanchor_once() {
        let p3 = plan(&mixer_with(&[window("c1", 0, 300, 0.0)]), &[window("c1", 500, 250, 2.0)]);
        assert!(p3.updates[0].reseek, "a move with a new in point is a new mapping");
    }
}
