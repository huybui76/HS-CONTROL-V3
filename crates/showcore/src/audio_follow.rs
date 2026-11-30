//! Local audio alignment for the read-only song-follow meter.

#[cfg(all(feature = "cpal-backend", feature = "decode"))]
pub mod capture;

const BANDS: usize = 6;
pub const HOPS_PER_SECOND: usize = 100;
pub const QUERY_HOPS: usize = 150;
pub const DEFAULT_SEARCH_SECONDS: u8 = 10;
pub const MAX_SEARCH_SECONDS: u8 = 20;
const LOCK_RADIUS: f64 = 0.22;

#[derive(Clone, Copy, Debug, Default)]
pub struct Feature {
    bands: [f32; BANDS],
    rms: f32,
}

/// Fixed 10 ms frames, with log energy measured in six broad frequency bands.
/// Correlation centres each band separately, so gain and static EQ have little effect.
pub struct Extractor {
    rate: usize,
    phase: usize,
    count: usize,
    coeffs: [f32; BANDS - 1],
    low_pass: [f32; BANDS - 1],
    energy: [f32; BANDS],
    rms_sum: f32,
}

impl Extractor {
    pub fn new(rate: u32) -> Self {
        let rate = (rate as usize).max(HOPS_PER_SECOND);
        let coeffs = [180., 440., 900., 1800., 3300.]
            .map(|hz| 1.0 - (-std::f32::consts::TAU * hz / rate as f32).exp());
        Self {
            rate,
            coeffs,
            phase: 0,
            count: 0,
            low_pass: [0.; BANDS - 1],
            energy: [0.; BANDS],
            rms_sum: 0.0,
        }
    }

    pub fn push(&mut self, sample: f32) -> Option<Feature> {
        let sample = if sample.is_finite() { sample } else { 0.0 };
        let mut low = 0.0;
        for i in 0..BANDS - 1 {
            let state = &mut self.low_pass[i];
            *state += self.coeffs[i] * (sample - *state);
            self.energy[i] += (*state - low).powi(2);
            low = *state;
        }
        self.energy[BANDS - 1] += (sample - low).powi(2);
        self.rms_sum += sample * sample;
        self.count += 1;
        self.phase += HOPS_PER_SECOND;
        if self.phase < self.rate {
            return None;
        }
        let inverse = 1.0 / self.count as f32;
        let bands = self.energy.map(|e| (e * inverse + 1e-9).ln());
        let rms = (self.rms_sum * inverse).sqrt();
        self.phase -= self.rate;
        self.energy.fill(0.0);
        self.rms_sum = 0.0;
        self.count = 0;
        Some(Feature { bands, rms })
    }
}

pub fn has_signal(samples: &[Feature]) -> bool {
    let active = samples.iter().filter(|point| point.rms >= 0.002).count();
    active * 2 > samples.len()
}

#[derive(Clone, Copy, Debug)]
pub struct Match {
    pub source_seconds: f64,
}

/// Search within the configured radius of the expected reference position. An
/// established offset further narrows the search, and a second distinct peak
/// of similar strength means the result is ambiguous (for instance, a loop).
pub fn find_match(
    reference: &[Feature],
    live: &[Feature],
    expected_source: f64,
    bounds: (usize, usize),
    radius_seconds: f64,
    locked_offset: Option<f64>,
) -> Option<Match> {
    let count = live.len();
    if count < QUERY_HOPS || !expected_source.is_finite() || !has_signal(live) {
        return None;
    }
    let hz = HOPS_PER_SECOND as f64;
    let mut earliest = expected_source - radius_seconds;
    let mut latest = expected_source + radius_seconds;
    if let Some(offset) = locked_offset {
        earliest = earliest.max(expected_source + offset - LOCK_RADIUS);
        latest = latest.min(expected_source + offset + LOCK_RADIUS);
    }
    // Keep one comparison sample beyond each edge so a peak near the edge can
    // be located between hops. The refined position must still be in range.
    let search_start = ((earliest * hz).ceil() - 1.0).max(0.0) as usize;
    let search_end = ((latest * hz).floor() + 1.0).max(0.0) as usize;
    let first = search_start.max(bounds.0.saturating_add(count));
    let last = search_end.min(bounds.1).min(reference.len());
    if first > last {
        return None;
    }

    let inverse = 1.0 / count as f32;
    let mut sums = [0.0; BANDS];
    let mut squares = [0.0; BANDS];
    for point in live {
        for (band, value) in point.bands.iter().copied().enumerate() {
            sums[band] += value;
            squares[band] += value * value;
        }
    }
    let means = sums.map(|sum| sum * inverse);
    let variances: [f32; BANDS] =
        std::array::from_fn(|band| squares[band] - sums[band] * means[band]);
    let active = (0..BANDS)
        .filter(|&band| variances[band] * inverse > 0.04)
        .collect::<Vec<_>>();
    if active.len() < 3 {
        return None;
    }

    let scores: Vec<_> = (first..=last)
        .map(|end| {
            let mut totals = [[0.0f32; 3]; BANDS];
            for (actual, known) in live.iter().zip(&reference[end - count..end]) {
                for &band in &active {
                    let x = known.bands[band];
                    let totals = &mut totals[band];
                    totals[0] += x;
                    totals[1] += x * x;
                    totals[2] += x * (actual.bands[band] - means[band]);
                }
            }
            let total: f32 = active
                .iter()
                .map(|&band| {
                    let [sum, square, covariance] = totals[band];
                    let variance = square - sum * sum * inverse;
                    if variance * inverse < 0.015 {
                        return 0.0;
                    }
                    (covariance / (variance * variances[band]).sqrt()).clamp(-1.0, 1.0)
                })
                .sum();
            total / active.len() as f32
        })
        .collect();
    let (best, &score) = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    // A peak cut off by the search boundary might actually lie outside it.
    if (best == 0 && first == search_start) || (first + best == last && last == search_end) {
        return None;
    }
    if score < 0.66
        || scores
            .iter()
            .enumerate()
            .any(|(i, other)| i.abs_diff(best) >= 23 && score - other < 0.075)
    {
        return None;
    }
    let mut peak = (first + best) as f64;
    if best > 0 && best + 1 < scores.len() {
        let left = scores[best - 1];
        let right = scores[best + 1];
        let curve = left - 2.0 * score + right;
        if curve < -f32::EPSILON {
            peak += f64::from(0.5 * (left - right) / curve);
        }
    }
    let source_seconds = peak / hz;
    (earliest..=latest)
        .contains(&source_seconds)
        .then_some(Match { source_seconds })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn signal(seconds: usize) -> Vec<f32> {
        let rate = 8_000;
        let mut state = 902_581_u32;
        let colors = (0..(seconds * 50 + 1))
            .map(|_| {
                std::array::from_fn::<_, 6, _>(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    0.04 + state as f32 / u32::MAX as f32 * 0.19
                })
            })
            .collect::<Vec<_>>();
        (0..seconds * rate)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let p = i / (rate / 50);
                let mix = (i % (rate / 50)) as f32 / (rate / 50) as f32;
                [97., 318., 644., 1264., 2573., 3568.]
                    .iter()
                    .enumerate()
                    .map(|(b, f)| {
                        let gain = colors[p][b] + mix * (colors[p + 1][b] - colors[p][b]);
                        gain * (t * f * TAU).sin()
                    })
                    .sum()
            })
            .collect()
    }

    fn features(pcm: &[f32]) -> Vec<Feature> {
        let mut extractor = Extractor::new(8_000);
        pcm.iter()
            .filter_map(|&sample| extractor.push(sample))
            .collect()
    }

    #[test]
    fn matches_lead_lag_and_ignores_a_repeat_outside_ten_seconds() {
        let pcm = signal(20);
        let mut reference = features(&pcm);
        let repeat = reference[100..400].to_vec();
        reference[1600..1900].copy_from_slice(&repeat);
        let live_pcm = pcm[8_000 * 2..8_000 * 4]
            .iter()
            .enumerate()
            .map(|(i, s)| 0.42 * s + 0.012 * (i as f32 * 0.51).sin())
            .collect::<Vec<_>>();
        let live = features(&live_pcm);
        for playhead in [1.4, 7.8] {
            let hit = find_match(
                &reference,
                &live,
                playhead,
                (0, reference.len()),
                10.0,
                None,
            )
            .unwrap();
            assert!((hit.source_seconds - 4.0).abs() <= 0.03, "{hit:?}");
        }
        assert!(find_match(&reference[..1000], &live, 14.02, (0, 1000), 10.0, None).is_none());
    }

    #[test]
    fn accepts_a_peak_just_inside_either_ten_second_boundary() {
        let reference = features(&signal(24));
        let live = &reference[1000..1200];
        for playhead in [2.005, 21.995] {
            let hit = find_match(&reference, live, playhead, (0, reference.len()), 10.0, None)
                .expect("the true position is still within ten seconds");
            assert!((hit.source_seconds - 12.0).abs() < 0.01, "{hit:?}");
            assert!((hit.source_seconds - playhead).abs() <= 10.0);
        }
        for playhead in [1.985, 22.015] {
            assert!(
                find_match(&reference, live, playhead, (0, reference.len()), 10.0, None).is_none()
            );
        }
    }

    #[test]
    fn applies_the_configured_search_radius() {
        let reference = features(&signal(30));
        let live = &reference[1800..2000];
        let bounds = (0, reference.len());
        assert!(find_match(&reference, live, 5.0, bounds, 10.0, None).is_none());
        let hit = find_match(&reference, live, 5.0, bounds, 20.0, None).unwrap();
        assert!((hit.source_seconds - 20.0).abs() < 0.01, "{hit:?}");
        // Range zero uses the frame tolerance around the current position.
        let frame_seconds = 1.0 / 30.0;
        assert!(find_match(&reference, live, 20.015, bounds, frame_seconds, None).is_some());
        assert!(find_match(&reference, live, 20.1, bounds, frame_seconds, None).is_none());
    }

    #[test]
    fn waits_when_two_nearby_sections_match_and_keeps_a_lock_local() {
        let mut reference = features(&signal(20));
        let live = reference[100..300].to_vec();
        reference[1080..1280].copy_from_slice(&live);
        assert!(find_match(&reference, &live, 5.0, (0, reference.len()), 10.0, None).is_none());
        let hit = find_match(
            &reference,
            &live,
            5.0,
            (0, reference.len()),
            10.0,
            Some(-2.0),
        )
        .unwrap();
        assert!((hit.source_seconds - 3.0).abs() < 0.01, "{hit:?}");
        let silence = features(&vec![0.0; 16_000]);
        assert!(find_match(&reference, &silence, 5.0, (0, reference.len()), 10.0, None).is_none());
    }
}
