//! Realtime safety of the audio render path.
//!
//! A device callback must not allocate: malloc can take a lock and block, which
//! shows up as a dropout. The metre is an allocation-counting global allocator, so
//! the claim is measured rather than asserted.
use showcore::audio::mixer::{Mixer, Voice};
use showcore::audio::source::{SourceFormat, ToneSource};
use showcore::time::Rate;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

struct Counting;
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { System.dealloc(p, l) }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.realloc(p, l, n)
    }
}
#[global_allocator]
static A: Counting = Counting;

fn main() {
    let mut failures = 0usize;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  [{}] {:<44} {}", if ok { "PASS" } else { "FAIL" }, name, detail);
        if !ok { failures += 1; }
    };

    let sr = 48_000u32;
    let rate = Rate::FPS_30;
    let fmt = SourceFormat { sample_rate: sr, channels: 2 };
    let mut mix = Mixer::new(rate);
    // three voices so the split path is exercised every call
    for (i, f) in [440.0, 1000.0, 2500.0].iter().enumerate() {
        let mut v = Voice::new(format!("v{i}"), Box::new(ToneSource::new(fmt, sr as u64 * 10, *f)), i as u64 * 5);
        v.gain = 0.2;
        mix.add_voice(v);
    }

    // 512 frames stereo = the app's device buffer
    let mut out = vec![0.0f32; 512 * 2];

    // warm-up: the first calls may grow internal buffers
    for k in 0..8 {
        mix.render_at(k as f64 * 0.017, &mut out, 2, sr);
    }
    let warm = ALLOCS.load(Ordering::Relaxed);

    // steady state: 200 renders, crossing voice boundaries throughout
    let mut pos = 8.0 * 0.017;
    for _ in 0..200 {
        pos += 512.0 / sr as f64 * 30.0; // advance by one buffer, in show frames
        mix.render_at(pos, &mut out, 2, sr);
    }
    let after = ALLOCS.load(Ordering::Relaxed);
    let allocs = after - warm;

    check("render path allocates nothing in steady state", allocs == 0,
          format!("{allocs} allocations over 200 renders"));
    check("slice buffer did not need to grow repeatedly", mix.alloc_avoided <= 2,
          format!("{} growth(s)", mix.alloc_avoided));

    // a voice starting mid-buffer must still be rendered (the bug fixed last round)
    // render a buffer that straddles a voice start
    let mut fresh = Mixer::new(rate);
    let mut v = Voice::new("late", Box::new(ToneSource::new(fmt, sr as u64 * 10, 1000.0)), 1);
    v.gain = 0.5;
    fresh.add_voice(v);
    let mut buf = vec![0.0f32; 4800 * 2]; // 0.1 s = 3 show frames at 30 fps
    fresh.render_at(0.0, &mut buf, 2, sr);
    let tail_peak = buf[2400..].iter().fold(0.0f32, |a, b| a.max(b.abs()));
    check("voice starting mid-buffer is rendered", tail_peak > 0.1,
          format!("tail peak {tail_peak:.3}"));

    println!("\nRESULT: {}", if failures == 0 { "PASS" } else { "FAIL" });
    if failures > 0 { std::process::exit(1); }
}
