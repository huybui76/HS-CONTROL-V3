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
}

/// The windows the document currently describes.
///
/// Ordered by start frame so a reconcile adds voices in timeline order, which
/// keeps the mixer's iteration deterministic.
pub fn windows_for(project: &Project) -> Vec<VoiceWindow> {
    let mut out: Vec<VoiceWindow> = project
        .clips
        .values()
        .filter_map(|c| {
            let media_id = c.media_id.as_ref()?;
            Some(VoiceWindow {
                clip_id: c.id.clone(),
                media_id: media_id.clone(),
                folder: c.folder_id.clone(),
                start_frame: c.start_frame,
                duration_frames: c.duration_frames,
                source_in_secs: c.source_in_secs.max(0.0),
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

/// Make the mixer's timeline voices match `windows`.
///
/// `open` is only called for a window that has no voice yet, so a plain move
/// never re-opens a decoder (and never re-primes a compressed stream).
pub fn reconcile<F>(mixer: &mut Mixer, windows: &[VoiceWindow], mut open: F) -> SyncStats
where
    F: FnMut(&VoiceWindow) -> Option<Box<dyn AudioSource>>,
{
    let mut stats = SyncStats::default();
    let ids: Vec<&str> = windows.iter().map(|w| w.clip_id.as_str()).collect();

    // Drop voices whose clip is gone, and collapse accidental duplicates of the
    // same clip so one file cannot be rendered twice.
    let mut seen: Vec<String> = Vec::with_capacity(ids.len());
    let before = mixer.voice_count();
    mixer.voices_mut().retain(|v| {
        if v.is_preview() { return true; }
        if !ids.contains(&v.id.as_str()) { return false; }
        if seen.iter().any(|s| s == &v.id) { return false; }
        seen.push(v.id.clone());
        true
    });
    stats.removed = before - mixer.voice_count();

    for w in windows {
        let wanted_offset = |rate: u32| (w.source_in_secs * rate as f64).round() as u64;
        if let Some(v) = mixer.voices_mut().iter_mut().find(|v| v.id == w.clip_id) {
            let rate = v.source.format().sample_rate.max(1);
            let offset = wanted_offset(rate);
            let changed = v.start_frame != w.start_frame
                || v.duration_frames != w.duration_frames
                || v.source_offset != offset
                || v.folder != w.folder;
            if changed {
                v.start_frame = w.start_frame;
                v.duration_frames = w.duration_frames;
                v.source_offset = offset;
                v.folder = w.folder.clone();
                // The next render must re-seek: the clip now occupies a different
                // window, so whatever was already consumed belongs to the old one.
                v.rendered_frames = 0.0;
                v.src_cursor = f64::NAN;
                v.hist_frames = 0;
                v.stream_pos = 0;
                stats.updated += 1;
            }
            continue;
        }
        let Some(source) = open(w) else { continue };
        let rate = source.format().sample_rate.max(1);
        let mut v = Voice::new(w.clip_id.clone(), source, w.start_frame);
        v.duration_frames = w.duration_frames;
        v.source_offset = wanted_offset(rate);
        v.folder = w.folder.clone();
        mixer.add_voice(v);
        stats.added += 1;
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::source::SourceFormat;
    use crate::time::Rate;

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

    fn window(id: &str, start: u64, dur: u64, in_secs: f64) -> VoiceWindow {
        VoiceWindow {
            clip_id: id.into(),
            media_id: "m".into(),
            folder: Some("f1".into()),
            start_frame: start,
            duration_frames: dur,
            source_in_secs: in_secs,
        }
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
}
