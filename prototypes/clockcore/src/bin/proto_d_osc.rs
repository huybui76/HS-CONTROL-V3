//! Prototype D — OSC scheduling accuracy.
//! Fires N scheduled events from the master clock to a local UDP receiver
//! and measures lateness vs the intended frame time.
use clockcore::{RationalRate, ShowClock};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

struct Recv { times_ns: Vec<u64>, addrs: Vec<String> }

fn spawn_receiver(count: usize, t0: Instant, ready: std::sync::mpsc::Sender<u16>) -> std::thread::JoinHandle<(u16, Recv)> {
    std::thread::spawn(move || {
        let sock = UdpSocket::bind(("127.0.0.1", 0)).expect("bind rx");
        let actual = sock.local_addr().unwrap().port();
        ready.send(actual).expect("send port");
        sock.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut buf = [0u8; 4096];
        let mut r = Recv { times_ns: Vec::new(), addrs: Vec::new() };
        while r.times_ns.len() < count {
            match sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    let now = t0.elapsed().as_nanos() as u64;
                    let pkt = &buf[..n];
                    let end = pkt.iter().position(|&b| b == 0).unwrap_or(pkt.len());
                    r.addrs.push(String::from_utf8_lossy(&pkt[..end]).to_string());
                    r.times_ns.push(now);
                }
                Err(_) => break,
            }
        }
        (actual, r)
    })
}

fn scenario(name: &str, count: usize, spacing_frames: f64, burst: bool, lookahead_ms: u64, rate: RationalRate) {
    let t0 = Instant::now();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<u16>();
    let rx = spawn_receiver(count, t0, ready_tx);
    let port = ready_rx.recv().expect("recv port");

    let tx = UdpSocket::bind("127.0.0.1:0").expect("bind tx");
    tx.connect(("127.0.0.1", port)).expect("connect tx");
    let mut clk = ShowClock::new(rate);
    clk.play();

    // Pre-encode one OSC datagram (address + int arg) to isolate scheduler cost.
    let msgs: Vec<Vec<u8>> = (0..count)
        .map(|i| {
            let addr = format!("/proto/cue/{}", i);
            let mut v = addr.clone().into_bytes();
            v.push(0);
            while v.len() % 4 != 0 { v.push(0); }
            v.extend_from_slice(b",i\0\0");
            v.extend_from_slice(&(i as i32).to_be_bytes());
            v
        })
        .collect();

    let mut fired = 0usize;
    let mut sched_late_ns: Vec<i64> = Vec::with_capacity(count);
    let spf_ns = rate.secs_per_frame() * 1e9;
    let epoch = Instant::now();
    let total_span_ns = if burst { 0.0 } else { (count.saturating_sub(1)) as f64 * spacing_frames * spf_ns };

    // Wait until an absolute instant with a hybrid sleep+spin: sleep most of the
    // way, then spin the last 200us for sub-100us wake precision.
    fn wait_until(epoch: Instant, target_ns: f64) {
        loop {
            let now = epoch.elapsed().as_nanos() as f64;
            let remain = target_ns - now;
            if remain <= 0.0 { return; }
            if remain > 1_200_000.0 {
                // Bound each sleep to 1ms: macOS sleep overshoots by several ms on
                // multi-ms sleeps, and that error otherwise accumulates into lateness.
                std::thread::sleep(Duration::from_nanos(1_000_000));
            } else if remain > 200_000.0 {
                std::thread::sleep(Duration::from_nanos((remain - 200_000.0) as u64));
            } else {
                std::hint::spin_loop();
            }
        }
    }

    for i in 0..count {
        let due = if burst { 0.0 } else { i as f64 * spacing_frames };
        let intended_ns = due * spf_ns;
        wait_until(epoch, intended_ns);
        let late = epoch.elapsed().as_nanos() as i64 - intended_ns as i64;
        sched_late_ns.push(late);
        let _ = tx.send(&msgs[i]);
        fired += 1;
    }
    let _ = fired;
    let _ = total_span_ns;

    let (_actual_port, r) = rx.join().unwrap();
    let dropped = count - r.times_ns.len();

    // delivery lateness: observed receive time vs intended frame time
    let mut deliver_late: Vec<f64> = Vec::new();
    for (i, tn) in r.times_ns.iter().enumerate() {
        let due = if burst { 0.0 } else { i as f64 * spacing_frames };
        deliver_late.push(*tn as f64 - (epoch - t0).as_nanos() as f64 - due * spf_ns);
    }
    deliver_late.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = deliver_late.len();
    let pct = |p: f64| -> f64 { if n == 0 { 0.0 } else { deliver_late[((n as f64 * p / 100.0) as usize).min(n - 1)] } };
    let mean = if n > 0 { deliver_late.iter().sum::<f64>() / n as f64 } else { 0.0 };

    let sched_mean = if sched_late_ns.is_empty() { 0.0 } else { sched_late_ns.iter().map(|&x| x as f64).sum::<f64>() / sched_late_ns.len() as f64 };

    println!(
        "{name:<26} n={count:<6} spacing={:<7.2}fr burst={:<5} dropped={:<3} \
         sched_late_mean={:>8.1}us  deliver_late mean={:>7.2}ms p50={:>6.2} p99={:>6.2} p99.9={:>6.2} max={:>7.2} ms",
        spacing_frames, burst, dropped, sched_mean / 1000.0,
        mean / 1e6, pct(50.0) / 1e6, pct(99.0) / 1e6, pct(99.9) / 1e6, deliver_late.last().copied().unwrap_or(0.0) / 1e6
    );
}

fn main() {
    let rate = RationalRate::new(30, 1);
    println!("=== Prototype D: OSC scheduling accuracy (loopback UDP) ===");
    println!("(deliver_late = receive time minus intended frame time; first event includes thread warm-up)");
    for n in [100usize, 1000, 5000] {
        scenario(&format!("{n} ev, 1 frame apart"), n, 1.0, false, 120, rate);
    }
    for n in [1000usize, 5000] {
        scenario(&format!("{n} ev, burst (same frame)"), n, 0.0, true, 120, rate);
    }
    scenario("1000 ev, 1ms apart (0.03fr)", 1000, 0.001 * 30.0, false, 120, rate);
    scenario("5000 ev, 2ms apart (0.06fr)", 5000, 0.002 * 30.0, false, 120, rate);
    scenario("5000 ev, 5ms apart (0.15fr)", 5000, 0.005 * 30.0, false, 120, rate);
}
