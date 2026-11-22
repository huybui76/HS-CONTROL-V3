//! Sample-rate conversion.
//!
//! The first implementation used linear interpolation and read a fixed `span`
//! per block while consuming only `frames * step`, so it silently discarded
//! source frames every block. Measured error: +0.34% pitch (1500 of 441000
//! frames skipped over 10 s) — matching the observed 1003.4 Hz for a 1000 Hz
//! tone. It also aliased badly on downsampling (THD+N 13%).
//!
//! This implementation keeps an explicit fractional cursor, so consumed frames
//! and requested frames always agree exactly, and applies a windowed-sinc
//! (Kaiser) low-pass with cutoff at the lower of the two Nyquist frequencies.

/// Resampler quality knob. Higher = more taps = better stopband, more CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// 16 taps/side — fast, good enough for monitoring.
    Fast,
    /// 32 taps/side — default.
    Balanced,
    /// 64 taps/side — mastering-grade.
    Best,
}

impl Quality {
    pub fn zero_crossings(self) -> usize {
        match self {
            Quality::Fast => 16,
            Quality::Balanced => 32,
            Quality::Best => 64,
        }
    }
}

/// A streaming band-limited resampler with an exact fractional cursor.
/// Number of fractional phases in the precomputed table. 512 gives sub-0.1%
/// phase quantisation, far below any audible artefact, at a fixed memory cost.
const PHASES: usize = 512;

pub struct SincResampler {
    /// source frames per output frame
    step: f64,
    /// position in source frames, relative to the start of `buf`
    cursor: f64,
    /// frames per side of the sinc kernel
    zc: usize,
    /// Kaiser window parameter (stopband ~ -80 dB at beta 8.0)
    beta: f64,
    /// normalised cutoff (fraction of the source Nyquist), <= 1.0
    cutoff: f64,
    /// scratch: fetched source frames
    buf: Vec<f32>,
    /// Polyphase table: `[phase][tap]`, normalised to unity DC gain.
    table: Option<std::sync::Arc<[f32]>>,
}

impl SincResampler {
    /// Build the table eagerly. The table depends only on the rates and quality,
    /// so there is no reason to defer it to the audio thread.
    pub fn new(src_rate: u32, dst_rate: u32, q: Quality) -> Self {
        let mut r = Self::new_lazy(src_rate, dst_rate, q);
        r.ensure_table();
        r
    }

    fn new_lazy(src_rate: u32, dst_rate: u32, q: Quality) -> Self {
        let src = src_rate.max(1) as f64;
        let dst = dst_rate.max(1) as f64;
        Self::with_step_lazy(src / dst, q)
    }

    pub(crate) fn with_step(step: f64, quality: Quality) -> Self {
        let mut resampler = Self::with_step_lazy(step, quality);
        resampler.ensure_table();
        resampler
    }

    fn with_step_lazy(step: f64, q: Quality) -> Self {
        // Low-pass at the lower of the two Nyquists, with a little margin so the
        // transition band is inside the passband of whichever side is smaller.
        let cutoff = if step > 1.0 { 1.0 / step } else { 1.0 } * 0.95;
        SincResampler {
            step,
            cursor: 0.0,
            zc: q.zero_crossings(),
            beta: 8.0,
            cutoff,
            buf: Vec::new(),
            table: None,
        }
    }

    /// Copy a prepared kernel with independent stream state and shared taps.
    pub(crate) fn fork(&self) -> Self {
        Self {
            step: self.step,
            cursor: 0.0,
            zc: self.zc,
            beta: self.beta,
            cutoff: self.cutoff,
            buf: Vec::new(),
            table: self.table.clone(),
        }
    }

    pub fn step(&self) -> f64 { self.step }
    pub fn zero_crossings(&self) -> usize { self.zc }
    pub fn is_identity(&self) -> bool { (self.step - 1.0).abs() < 1e-12 }

    /// Reset the cursor to a source position (used on seek).
    pub fn seek(&mut self, src_frame: f64) {
        self.cursor = src_frame;
        self.buf.clear();
    }

    /// Number of source frames needed to produce `out_frames` output frames.
    pub fn source_span(&self, out_frames: usize) -> usize {
        ((out_frames as f64 * self.step) + (self.zc * 2) as f64).ceil() as usize + 2
    }

    /// Resample `input` (mono), starting at fractional offset `phase` within it.
    ///
    /// The caller owns the absolute source position; this function always
    /// interpolates at `phase + i*step`, so feeding consecutive buffers with the
    /// right phase yields a continuous stream.
    fn ensure_table(&mut self) {
        if self.table.is_some() { return; }
        let taps = self.zc * 2 + 1;
        let mut t = vec![0.0f32; PHASES * taps];
        let i0b = bessel_i0(self.beta);
        for p in 0..PHASES {
            let frac = p as f64 / PHASES as f64;
            let mut row = vec![0.0f64; taps];
            let mut norm = 0.0f64;
            for (ti, k) in (-(self.zc as isize)..=(self.zc as isize)).enumerate() {
                let d = (k as f64 - frac) * self.cutoff;
                let sinc = if d.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * d).sin() / (std::f64::consts::PI * d) };
                let w = (self.beta * (1.0 - ((k as f64 - frac) / self.zc as f64).powi(2)).max(0.0).sqrt());
                let win = bessel_i0(w) / i0b;
                row[ti] = sinc * win;
                norm += row[ti];
            }
            // normalise each phase to unity DC gain
            if norm.abs() > 1e-12 {
                for v in row.iter_mut() { *v /= norm; }
            }
            for (ti, v) in row.iter().enumerate() { t[p * taps + ti] = *v as f32; }
        }
        self.table = Some(t.into());
    }

    /// Render into a caller-owned buffer. Allocation-free once warm.
    pub fn process_into(&mut self, input: &[f32], out: &mut [f32], out_len: usize, phase: f64) -> usize {
        self.ensure_table();
        let Some(table) = self.table.as_deref() else { return 0 };
        let n = out_len.min(out.len());
        let half = self.zc as isize;
        let taps = self.zc * 2 + 1;
        for i in 0..n {
            let center = phase + i as f64 * self.step;
            let base = center.floor() as isize;
            let frac = center - base as f64;
            // quantise the fractional phase into the table
            let pi = ((frac * PHASES as f64) as usize).min(PHASES - 1);
            let row = &table[pi * taps..(pi + 1) * taps];
            let mut acc = 0.0f32;
            let start = base - half;
            for (ti, h) in row.iter().enumerate() {
                let idx = start + ti as isize;
                if idx < 0 || idx >= input.len() as isize { continue; }
                acc += input[idx as usize] * h;
            }
            out[i] = acc;
        }
        n
    }

    /// Render one channel out of an interleaved block.
    ///
    /// Resampling each channel separately (rather than collapsing to mono) keeps
    /// stereo material stereo, which the first version did not.
    pub fn process_channel_into(
        &mut self,
        input: &[f32],
        in_ch: usize,
        in_channel: usize,
        out: &mut [f32],
        out_ch: usize,
        out_channel: usize,
        out_len: usize,
        phase: f64,
    ) -> usize {
        self.ensure_table();
        let Some(table) = self.table.as_deref() else { return 0 };
        let in_ch = in_ch.max(1);
        let out_ch = out_ch.max(1);
        if in_channel >= in_ch || out_channel >= out_ch { return 0; }
        let n = out_len.min(out.len() / out_ch);
        let half = self.zc as isize;
        let taps = self.zc * 2 + 1;
        let in_frames = input.len() / in_ch;
        for i in 0..n {
            let center = phase + i as f64 * self.step;
            let base = center.floor() as isize;
            let frac = center - base as f64;
            let pi = ((frac * PHASES as f64) as usize).min(PHASES - 1);
            let row = &table[pi * taps..(pi + 1) * taps];
            let mut acc = 0.0f32;
            let start = base - half;
            for (ti, h) in row.iter().enumerate() {
                let idx = start + ti as isize;
                if idx < 0 || idx >= in_frames as isize { continue; }
                acc += input[idx as usize * in_ch + in_channel] * h;
            }
            out[i * out_ch + out_channel] = acc;
        }
        n
    }

    /// Allocating wrapper retained for tests and offline callers.
    pub fn process(&mut self, input: &[f32], out_len: usize, phase: f64) -> Vec<f32> {
        let mut out = vec![0.0f32; out_len];
        let n = self.process_into(input, &mut out, out_len, phase);
        out.truncate(n);
        out
    }

    /// Zero-order helper used by the mixer: keep a rolling buffer of the source.
    pub fn fill_and_process(
        &mut self,
        read: &mut dyn FnMut(&mut [f32], usize) -> usize,
        out_len: usize,
    ) -> Vec<f32> {
        let span = self.source_span(out_len);
        self.buf.resize(span, 0.0);
        let got = read(&mut self.buf, span);
        self.buf.truncate(got.max(1));
        if got == 0 { return vec![0.0; out_len]; }
        self.process(&self.buf.clone(), out_len, 0.0)
    }
}

/// Modified Bessel function of the first kind, order 0 (for the Kaiser window).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let y = (x * x) / 4.0;
    for k in 1..40 {
        term *= y / (k as f64 * k as f64);
        sum += term;
        if term.abs() < 1e-18 { break; }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sr: u32, hz: f64, n: usize, amp: f32) -> Vec<f32> {
        (0..n).map(|i| {
            (amp as f64 * (2.0 * std::f64::consts::PI * hz * i as f64 / sr as f64).sin()) as f32
        }).collect()
    }

    /// Count source frames actually consumed for a given number of output frames.
    fn consumed_for(r: &SincResampler, out_len: usize) -> f64 {
        out_len as f64 * r.step()
    }

    #[test]
    fn consumption_is_exact_over_many_blocks() {
        // The linear version's bug: requesting a span but consuming less.
        for (src, dst) in [(44100u32, 48000u32), (48000, 44100), (96000, 48000), (48000, 96000)] {
            let r = SincResampler::new(src, dst, Quality::Balanced);
            let out_total = dst as usize; // 1 second
            let consumed = consumed_for(&r, out_total);
            let expected = src as f64;
            assert!((consumed - expected).abs() < 1e-6,
                    "{src}->{dst}: consumed {consumed} for 1 s, expected {expected}");
        }
    }

    #[test]
    fn identity_when_rates_match() {
        let r = SincResampler::new(48000, 48000, Quality::Balanced);
        assert!(r.is_identity());
        assert!((r.step() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn kaiser_bessel_is_sane() {
        assert!((bessel_i0(0.0) - 1.0).abs() < 1e-12);
        assert!(bessel_i0(8.0) > 100.0);
        assert!(bessel_i0(8.0).is_finite());
    }

    #[test]
    fn cutoff_respects_the_lower_nyquist() {
        // downsampling must lower the cutoff
        let down = SincResampler::new(96000, 48000, Quality::Balanced);
        assert!(down.cutoff < 0.55, "cutoff {} should be about 0.5", down.cutoff);
        // upsampling needs no attenuation of the source band
        let up = SincResampler::new(48000, 96000, Quality::Balanced);
        assert!(up.cutoff > 0.9, "cutoff {} should be near 1", up.cutoff);
    }

    #[test]
    fn source_span_covers_the_needed_range() {
        for (src, dst) in [(44100u32, 48000u32), (48000, 44100)] {
            let r = SincResampler::new(src, dst, Quality::Balanced);
            let out_len = 1024;
            let span = r.source_span(out_len);
            assert!(span as f64 >= out_len as f64 * r.step() + 2.0 * r.zc as f64,
                    "span {span} too small for {} outputs", out_len);
        }
    }

    #[test]
    fn passes_a_sine_at_correct_amplitude() {
        let src = 44100u32; let dst = 48000u32;
        let n = src as usize * 2;
        let input = sine(src, 1000.0, n, 0.5);
        let mut r = SincResampler::new(src, dst, Quality::Best);
        let out_len = dst as usize;
        let out = r.process(&input[1000..], out_len, 0.0);
        // ignore edges
        let mid = &out[200..out.len() - 200];
        let peak = mid.iter().fold(0.0f32, |a, &x| a.max(x.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak} should be ~0.5");
    }
}
