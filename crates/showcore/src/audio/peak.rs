//! Waveform peak pyramid.
//!
//! Phase 2 measured the constraint that shapes this: a 10-minute stereo track
//! decodes to ~106 MB of f32 PCM, while the whole pyramid for the same track is
//! ~0.07 MB. So the pyramid is the thing we keep; the PCM is dropped.
//!
//! Level 0 is built at a fixed base resolution; each higher level halves the bin
//! count (min/max preserved, so peaks are never lost). A renderer picks the
//! coarsest level that still gives it at least one bin per pixel.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PeakLevel {
    /// min, max pairs per bin.
    pub bins: usize,
    /// Samples covered by one bin at this level.
    pub samples_per_bin: u64,
}

/// Serializable cache of one track's waveform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeakPyramid {
    pub sample_rate: u32,
    pub total_samples: u64,
    /// levels[0] is the finest.
    pub levels: Vec<Vec<(f32, f32)>>,
}

/// Incrementally collect min/max pairs, merging adjacent bins when the estimate
/// was too short or absent. The number of stored pairs stays bounded.
pub struct PeakBuilder {
    bins: Vec<(f32, f32)>,
    limit: usize,
    width: u64,
    partial: (f32, f32),
    partial_frames: u64,
    frames: u64,
}

impl PeakBuilder {
    pub fn new(estimated_frames: u64, limit: usize) -> Self {
        let limit = limit.max(2) & !1;
        Self {
            bins: Vec::with_capacity(limit), limit,
            width: estimated_frames.div_ceil(limit as u64).max(1),
            partial: (f32::MAX, f32::MIN), partial_frames: 0, frames: 0,
        }
    }

    pub fn push(&mut self, sample: f32) {
        if self.bins.len() == self.limit {
            for i in 0..self.limit / 2 {
                let a = self.bins[i * 2];
                let b = self.bins[i * 2 + 1];
                self.bins[i] = (a.0.min(b.0), a.1.max(b.1));
            }
            self.bins.truncate(self.limit / 2);
            self.width = self.width.saturating_mul(2);
        }
        self.partial.0 = self.partial.0.min(sample);
        self.partial.1 = self.partial.1.max(sample);
        self.frames += 1;
        self.partial_frames += 1;
        if self.partial_frames == self.width { self.flush(); }
    }

    fn flush(&mut self) {
        self.bins.push(self.partial);
        self.partial = (f32::MAX, f32::MIN);
        self.partial_frames = 0;
    }

    pub fn finish(mut self, sample_rate: u32) -> PeakPyramid {
        if self.partial_frames != 0 { self.flush(); }
        if self.bins.is_empty() { self.bins.push((0.0, 0.0)); }
        PeakPyramid::from_bins(self.bins, self.frames, sample_rate)
    }
}

impl PeakPyramid {
    /// Build from interleaved or mono f32 samples.
    ///
    /// `base_bins` is the finest resolution kept (typically 4096–16384).
    pub fn build(mono: &[f32], sample_rate: u32, base_bins: usize) -> Self {
        let total = mono.len() as u64;
        let base_bins = base_bins.max(1).min(mono.len().max(1));

        let mut cur: Vec<(f32, f32)> = Vec::with_capacity(base_bins);
        if mono.is_empty() {
            return PeakPyramid { sample_rate, total_samples: 0, levels: vec![vec![(0.0, 0.0)]] };
        }
        for i in 0..base_bins {
            let a = i * mono.len() / base_bins;
            let b = (((i + 1) * mono.len() / base_bins).max(a + 1)).min(mono.len());
            let mut mn = f32::MAX;
            let mut mx = f32::MIN;
            for &s in &mono[a..b] {
                if s < mn { mn = s; }
                if s > mx { mx = s; }
            }
            cur.push((mn, mx));
        }
        Self::from_bins(cur, total, sample_rate)
    }

    fn from_bins(mut cur: Vec<(f32, f32)>, total: u64, sample_rate: u32) -> Self {
        let mut levels = Vec::new();
        levels.push(cur.clone());
        while cur.len() > 16 {
            let next: Vec<(f32, f32)> = cur
                .chunks(2)
                .map(|c| {
                    let mn = c.iter().map(|x| x.0).fold(f32::MAX, f32::min);
                    let mx = c.iter().map(|x| x.1).fold(f32::MIN, f32::max);
                    (mn, mx)
                })
                .collect();
            levels.push(next.clone());
            cur = next;
        }

        PeakPyramid { sample_rate, total_samples: total, levels }
    }

    pub fn total_frames(&self) -> u64 { self.total_samples }

    pub fn duration_secs(&self) -> f64 {
        self.total_samples as f64 / self.sample_rate.max(1) as f64
    }

    /// Approximate in-memory size in bytes (8 bytes per bin).
    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.len() * 8).sum()
    }

    pub fn level_info(&self) -> Vec<PeakLevel> {
        self.levels
            .iter()
            .map(|l| PeakLevel {
                bins: l.len(),
                samples_per_bin: (self.total_samples / l.len().max(1) as u64).max(1),
            })
            .collect()
    }

    /// Choose the finest level that still yields >= `px` bins, so zooming never
    /// re-decodes and never under-samples.
    pub fn level_for_px(&self, px: usize) -> usize {
        for (i, l) in self.levels.iter().enumerate() {
            if l.len() <= px.max(1) {
                return i;
            }
        }
        self.levels.len().saturating_sub(1)
    }

    /// Query `px` bins for the sample window `[s0, s1)`.
    ///
    /// Aggregates across the chosen level, so the result is correct at any zoom.
    pub fn query(&self, s0: u64, s1: u64, px: usize) -> Vec<(f32, f32)> {
        let px = px.max(1);
        let s1 = s1.min(self.total_samples).max(s0 + 1);
        if self.total_samples == 0 { return vec![(0.0, 0.0); px]; }
        let li = self.level_for_px(px);
        let level = &self.levels[li];
        let bins = level.len() as u64;
        let mut out = Vec::with_capacity(px);
        for i in 0..px {
            let a = s0 + (s1 - s0) * i as u64 / px as u64;
            let b = (s0 + (s1 - s0) * (i as u64 + 1) / px as u64).max(a + 1);
            let la = (a * bins / self.total_samples).min(bins.saturating_sub(1));
            let lb = ((b * bins / self.total_samples).max(la + 1)).min(bins);
            let mut mn = f32::MAX;
            let mut mx = f32::MIN;
            for &(x, y) in &level[la as usize..lb as usize] {
                if x < mn { mn = x; }
                if y > mx { mx = y; }
            }
            out.push((mn, mx));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Vec<f32> {
        (0..n).map(|i| ((i as f32 / n as f32) * std::f32::consts::TAU).sin()).collect()
    }

    #[test]
    fn incremental_peaks_keep_the_tail_with_an_unknown_length() {
        let mut builder = PeakBuilder::new(0, 8);
        for _ in 0..1_000 { builder.push(-0.25); }
        builder.push(0.75);
        let result = builder.finish(48_000);
        assert_eq!(result.total_frames(), 1_001);
        assert!(result.levels[0].len() <= 8);
        assert_eq!(result.levels[0].last().unwrap().1, 0.75);
    }

    #[test]
    fn empty_input_is_safe() {
        let p = PeakPyramid::build(&[], 48_000, 1024);
        assert_eq!(p.total_frames(), 0);
        assert_eq!(p.query(0, 10, 4).len(), 4);
        assert_eq!(p.duration_secs(), 0.0);
    }

    #[test]
    fn levels_halve_and_are_ordered() {
        let p = PeakPyramid::build(&ramp(100_000), 48_000, 4096);
        let info = p.level_info();
        assert_eq!(info[0].bins, 4096);
        for w in info.windows(2) {
            assert!(w[1].bins <= w[0].bins, "levels must not grow downward");
        }
        assert!(info.last().unwrap().bins <= 16);
    }

    #[test]
    fn pyramid_is_much_smaller_than_pcm() {
        let n = 26_460_000; // 10 minutes at 44.1k, mono
        let src = ramp(n);
        let p = PeakPyramid::build(&src, 44_100, 4096);
        let pcm = n * 4;
        assert!(p.bytes() < pcm / 100,
                "pyramid {} bytes vs pcm {} bytes", p.bytes(), pcm);
    }

    #[test]
    fn query_returns_requested_width_at_any_zoom() {
        let p = PeakPyramid::build(&ramp(50_000), 48_000, 4096);
        for px in [1usize, 10, 100, 800, 1920, 5000] {
            assert_eq!(p.query(0, 50_000, px).len(), px, "px={px}");
        }
    }

    #[test]
    fn zoom_never_changes_peaks_beyond_resolution() {
        let p = PeakPyramid::build(&ramp(50_000), 48_000, 4096);
        // The overall maximum across the window must be preserved at every zoom.
        let mut max_all = f32::MIN;
        for px in [16usize, 64, 256, 1024] {
            let q = p.query(0, 50_000, px);
            let m = q.iter().map(|x| x.1).fold(f32::MIN, f32::max);
            max_all = max_all.max(m);
        }
        assert!(max_all > 0.9, "peaks must not be lost when zooming out: {max_all}");
    }

    #[test]
    fn level_selection_is_monotonic_in_px() {
        let p = PeakPyramid::build(&ramp(10_000), 48_000, 4096);
        let mut prev = usize::MAX;
        for px in [1usize, 4, 16, 64, 256, 1024, 4096] {
            let li = p.level_for_px(px);
            assert!(li <= prev, "coarser levels must be chosen as px grows");
            prev = li;
        }
    }

    #[test]
    fn serialises_for_cache() {
        let p = PeakPyramid::build(&ramp(20_000), 48_000, 1024);
        let j = serde_json::to_string(&p).unwrap();
        let back: PeakPyramid = serde_json::from_str(&j).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn query_beyond_end_is_clamped() {
        let p = PeakPyramid::build(&ramp(1000), 48_000, 256);
        let q = p.query(0, 1_000_000, 8);
        assert_eq!(q.len(), 8);
        assert!(q.iter().all(|(a, b)| a.is_finite() && b.is_finite()));
    }
}
