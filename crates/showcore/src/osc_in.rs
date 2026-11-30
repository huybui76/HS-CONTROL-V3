//! OSC input: a listener that can be started and stopped, and that never blocks
//! the show.
//!
//! Two deliberate differences from the reference (Phase 0 found both defects):
//!   * the listener is **never** started automatically when a project opens;
//!   * a bind failure is reported as a value, never as a blocking modal.
//!
//! The socket is owned by a dedicated thread. The show thread only reads a queue.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One received OSC message, decoded.
#[derive(Debug, Clone, PartialEq)]
pub struct OscEvent {
    pub address: String,
    pub args: Vec<OscArgValue>,
    /// Monotonic time of receipt, seconds since the listener started.
    pub at_secs: f64,
    /// Source of the datagram.
    pub from: Option<SocketAddr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OscArgValue {
    Int(i32),
    Float(f32),
    Str(String),
    Bool(bool),
    Nil,
    /// An argument was present, but the recorder cannot replay its OSC type.
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenerState {
    Stopped,
    Starting,
    Listening,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListenerStatus {
    pub state: ListenerState,
    pub bind_addr: Option<SocketAddr>,
    pub received: u64,
    pub dropped: u64,
    pub decode_errors: u64,
    /// Datagrams dropped on arrival because they only carry Resolume's
    /// continuous telemetry; see [`is_telemetry`].
    pub filtered: u64,
    pub last_error: Option<String>,
}

struct Shared {
    running: Arc<AtomicBool>,
    received: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    decode_errors: Arc<AtomicU64>,
    filtered: Arc<AtomicU64>,
    state: Arc<Mutex<ListenerState>>,
    last_error: Arc<Mutex<Option<String>>>,
    bind_addr: Arc<Mutex<Option<SocketAddr>>>,
    capacity: usize,
}

/// A running OSC listener.
pub struct OscListener {
    shared: Shared,
    inbox: Mutex<Receiver<OscEvent>>,
    /// Events queued but not yet drained. Enforces the capacity the listener was
    /// bound with; it must fall as the consumer drains, or the queue would look
    /// permanently full and every datagram after the first window would be
    /// dropped.
    backlog: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
    started: Instant,
}

impl OscListener {
    /// Bind and start listening. Returns the listener, or a descriptive error.
    ///
    /// `queue_capacity` bounds memory: if the consumer falls behind, the newest
    /// datagrams are dropped and counted rather than growing without limit.
    pub fn bind(host: &str, port: u16, queue_capacity: usize) -> Result<Self, String> {
        let addr = format!("{host}:{port}");
        let socket = UdpSocket::bind(&addr).map_err(|e| format!("bind {addr}: {e}"))?;
        socket
            .set_read_timeout(Some(Duration::from_millis(50)))
            .map_err(|e| format!("set timeout: {e}"))?;
        let local = socket.local_addr().ok();

        let (tx, rx): (Sender<OscEvent>, Receiver<OscEvent>) = mpsc::channel();
        let running = Arc::new(AtomicBool::new(true));
        let received = Arc::new(AtomicU64::new(0));
        let dropped = Arc::new(AtomicU64::new(0));
        let decode_errors = Arc::new(AtomicU64::new(0));
        let filtered = Arc::new(AtomicU64::new(0));
        let state = Arc::new(Mutex::new(ListenerState::Listening));
        let last_error = Arc::new(Mutex::new(None));
        let bind_addr = Arc::new(Mutex::new(local));
        let started = Instant::now();

        let shared = Shared {
            running: running.clone(),
            received: received.clone(),
            dropped: dropped.clone(),
            decode_errors: decode_errors.clone(),
            filtered: filtered.clone(),
            state: state.clone(),
            last_error: last_error.clone(),
            bind_addr: bind_addr.clone(),
            capacity: queue_capacity.max(16),
        };

        // The capacity is enforced on the receiving side with a counter, because
        // std's mpsc has no bounded channel.
        let backlog = Arc::new(AtomicU64::new(0));
        let backlog_rx = backlog.clone();
        let t0 = started;
        let handle = std::thread::Builder::new()
            .name("osc-listener".into())
            .spawn(move || {
                let mut buf = [0u8; 65_535];
                while running.load(Ordering::Relaxed) {
                    match socket.recv_from(&mut buf) {
                        Ok((n, from)) => {
                            let at = t0.elapsed().as_secs_f64();
                            match decode(&buf[..n]) {
                                Some((address, args)) => {
                                    // Dropped here, before a queue slot, a log line
                                    // and a per-cue scan on the tick thread: an
                                    // idle Resolume republishes these faders every
                                    // frame for as long as it runs.
                                    if is_telemetry(&address) {
                                        filtered.fetch_add(1, Ordering::Relaxed);
                                        continue;
                                    }
                                    let pending = backlog_rx.load(Ordering::Relaxed);
                                    if pending >= shared.capacity as u64 {
                                        dropped.fetch_add(1, Ordering::Relaxed);
                                        continue;
                                    }
                                    backlog_rx.fetch_add(1, Ordering::Relaxed);
                                    if tx.send(OscEvent { address, args, at_secs: at, from: Some(from) }).is_err() {
                                        break;
                                    }
                                    received.fetch_add(1, Ordering::Relaxed);
                                }
                                None => {
                                    decode_errors.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        Err(ref e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                || e.kind() == std::io::ErrorKind::TimedOut => {}
                        Err(e) => {
                            *last_error.lock().unwrap() = Some(e.to_string());
                            *state.lock().unwrap() = ListenerState::Failed;
                            break;
                        }
                    }
                }
                *state.lock().unwrap() = ListenerState::Stopped;
            })
            .map_err(|e| format!("spawn listener: {e}"))?;

        Ok(OscListener {
            shared: Shared { capacity: queue_capacity.max(16), ..shared },
            inbox: Mutex::new(rx),
            backlog,
            thread: Some(handle),
            started,
        })
    }

    /// Non-blocking drain of everything received so far. Safe to call from the
    /// tick loop: it never waits.
    pub fn drain(&mut self, max: usize) -> Vec<OscEvent> {
        let rx = self.inbox.get_mut().unwrap();
        let mut out = Vec::new();
        for _ in 0..max {
            match rx.try_recv() {
                Ok(ev) => out.push(ev),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        if !out.is_empty() {
            // Saturating: a counter that wrapped would look permanently full and
            // re-create the freeze this decrement exists to prevent.
            let _ = self.backlog.fetch_update(Ordering::Relaxed, Ordering::Relaxed,
                |n| Some(n.saturating_sub(out.len() as u64)));
        }
        out
    }

    /// Blocking receive for tests and tools. Never used by the show loop.
    pub fn recv_timeout(&mut self, dur: Duration) -> Option<OscEvent> {
        let rx = self.inbox.get_mut().unwrap();
        match rx.recv_timeout(dur) {
            Ok(ev) => {
                let _ = self.backlog.fetch_update(Ordering::Relaxed, Ordering::Relaxed,
                    |n| Some(n.saturating_sub(1)));
                Some(ev)
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    pub fn status(&self) -> ListenerStatus {
        ListenerStatus {
            state: *self.shared.state.lock().unwrap(),
            bind_addr: *self.shared.bind_addr.lock().unwrap(),
            received: self.shared.received.load(Ordering::Relaxed),
            dropped: self.shared.dropped.load(Ordering::Relaxed),
            decode_errors: self.shared.decode_errors.load(Ordering::Relaxed),
            filtered: self.shared.filtered.load(Ordering::Relaxed),
            last_error: self.shared.last_error.lock().unwrap().clone(),
        }
    }

    pub fn uptime_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub(crate) fn received_at(&self, event: &OscEvent) -> Instant {
        self.started + Duration::from_secs_f64(event.at_secs)
    }

    /// Stop the thread and release the socket.
    pub fn stop(&mut self) {
        self.shared.running.store(false, Ordering::Relaxed);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for OscListener {
    fn drop(&mut self) {
        self.stop();
    }
}

/// True for the addresses Resolume republishes as telemetry rather than commands.
///
/// A running Resolume composition emits `/composition/selectedlayer/position`,
/// `/composition/layers/N/position` and
/// `/composition/layers/N/clips/M/transport/position` continuously — once per
/// frame of playback, with nobody touching the machine. The show can never act on
/// them: cues fire from `connect` addresses, transport bindings are explicit, and
/// a 0..1 fader value is not a command. They are dropped in the socket thread so
/// the flood never reaches the queue, the 1000-entry inbound log, or the tick
/// thread's per-cue scan.
pub fn is_telemetry(address: &str) -> bool {
    address.starts_with("/composition/") && address.ends_with("/position")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolumeOpacity {
    Composition,
    Group(u32),
    Layer(u32),
    Clip { layer: u32, clip: u32 },
}

impl ResolumeOpacity {
    /// Resolume can broadcast absolute and selected-target addresses together.
    /// Keep the absolute address, which also points at the same fader on replay.
    pub fn from_address(address: &str) -> Option<Self> {
        let target = address.trim().strip_prefix("/composition/")?;
        if target == "video/opacity" { return Some(Self::Composition); }
        let scope = target.strip_suffix("/video/opacity")?;
        if let Some(group) = scope.strip_prefix("groups/") {
            return Some(Self::Group(opacity_index(group)?));
        }
        let target = scope.strip_prefix("layers/")?;
        if let Some((layer, clip)) = target.split_once("/clips/") {
            return Some(Self::Clip { layer: opacity_index(layer)?, clip: opacity_index(clip)? });
        }
        Some(Self::Layer(opacity_index(target)?))
    }

    pub fn label(self) -> String {
        match self {
            Self::Composition => "Composition · Opacity".into(),
            Self::Group(group) => format!("Group {group} · Opacity"),
            Self::Layer(layer) => format!("Layer {layer} · Opacity"),
            Self::Clip { layer, clip } => format!("Layer {layer} · Clip {clip} · Opacity"),
        }
    }
}

fn opacity_index(segment: &str) -> Option<u32> {
    if !segment.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    segment.parse().ok().filter(|index| *index != 0)
}

pub fn opacity_milli(value: f32) -> Option<u16> {
    (0.0..=1.0).contains(&value).then(|| (value * 1000.0).round() as u16)
}

/// Minimal OSC 1.0 decoder: address, type tags, and the four argument types the
/// app models (plus nil). Returns None when the packet is not parseable OSC.
pub fn decode(buf: &[u8]) -> Option<(String, Vec<OscArgValue>)> {
    if buf.is_empty() {
        return None;
    }
    let (address, mut i) = read_padded_string(buf, 0)?;
    if !address.starts_with('/') {
        return None;
    }
    // A message with no type tags is legal but carries no arguments.
    if i >= buf.len() {
        return Some((address, Vec::new()));
    }
    let (tags, mut i2) = read_padded_string(buf, i)?;
    if !tags.starts_with(',') {
        return Some((address, vec![OscArgValue::Unsupported]));
    }
    i = i2;
    let mut args = Vec::new();
    for t in tags[1..].chars() {
        match t {
            'i' => {
                if i + 4 > buf.len() { return None; }
                args.push(OscArgValue::Int(i32::from_be_bytes([
                    buf[i], buf[i + 1], buf[i + 2], buf[i + 3],
                ])));
                i += 4;
            }
            'f' => {
                if i + 4 > buf.len() { return None; }
                args.push(OscArgValue::Float(f32::from_be_bytes([
                    buf[i], buf[i + 1], buf[i + 2], buf[i + 3],
                ])));
                i += 4;
            }
            's' => {
                let (s, next) = read_padded_string(buf, i)?;
                args.push(OscArgValue::Str(s));
                i = next;
            }
            'T' => args.push(OscArgValue::Bool(true)),
            'F' => args.push(OscArgValue::Bool(false)),
            'N' => args.push(OscArgValue::Nil),
            // Preserve the presence of an argument so a color or other
            // unsupported control cannot look like a no-argument event button.
            'd' | 't' | 'h' => {
                if i + 8 > buf.len() { return None; }
                i += 8;
                args.push(OscArgValue::Unsupported);
            }
            'r' | 'm' | 'c' => {
                if i + 4 > buf.len() { return None; }
                i += 4;
                args.push(OscArgValue::Unsupported);
            }
            'b' => {
                if i + 4 > buf.len() { return None; }
                let n = u32::from_be_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]) as usize;
                i += 4 + n + ((4 - n % 4) % 4);
                if i > buf.len() { return None; }
                args.push(OscArgValue::Unsupported);
            }
            _ => {
                args.push(OscArgValue::Unsupported);
                break;
            }
        }
    }
    let _ = i2;
    Some((address, args))
}

fn read_padded_string(buf: &[u8], at: usize) -> Option<(String, usize)> {
    if at >= buf.len() {
        return None;
    }
    let end = buf[at..].iter().position(|&b| b == 0).map(|p| at + p)?;
    let s = String::from_utf8_lossy(&buf[at..end]).to_string();
    let next = (end + 4) & !3; // advance to the next 4-byte boundary
    Some((s, next))
}

/// Encode one message (used by tests and by the TX path's twin).
pub fn encode(address: &str, args: &[OscArgValue]) -> Vec<u8> {
    let mut out = Vec::new();
    push_padded_string(&mut out, address);
    let mut tags = String::from(",");
    for a in args {
        tags.push(match a {
            OscArgValue::Int(_) => 'i',
            OscArgValue::Float(_) => 'f',
            OscArgValue::Str(_) => 's',
            OscArgValue::Bool(true) => 'T',
            OscArgValue::Bool(false) => 'F',
            OscArgValue::Nil | OscArgValue::Unsupported => 'N',
        });
    }
    push_padded_string(&mut out, &tags);
    for a in args {
        match a {
            OscArgValue::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
            OscArgValue::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
            OscArgValue::Str(s) => push_padded_string(&mut out, s),
            OscArgValue::Bool(_) | OscArgValue::Nil | OscArgValue::Unsupported => {}
        }
    }
    out
}

fn push_padded_string(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_int_float_string() {
        let pkt = encode("/a/b", &[OscArgValue::Int(5), OscArgValue::Float(0.5), OscArgValue::Str("hi".into())]);
        let (addr, args) = decode(&pkt).unwrap();
        assert_eq!(addr, "/a/b");
        assert_eq!(args, vec![
            OscArgValue::Int(5),
            OscArgValue::Float(0.5),
            OscArgValue::Str("hi".into())
        ]);
    }

    #[test]
    fn decodes_bool_tags_without_payload() {
        // T/F carry no bytes; a naive decoder would read past them.
        let pkt = encode("/x", &[OscArgValue::Bool(true), OscArgValue::Bool(false)]);
        let (_, args) = decode(&pkt).unwrap();
        assert_eq!(args, vec![OscArgValue::Bool(true), OscArgValue::Bool(false)]);
    }

    #[test]
    fn decodes_message_without_args() {
        let pkt = encode("/trigger", &[]);
        let (addr, args) = decode(&pkt).unwrap();
        assert_eq!(addr, "/trigger");
        assert!(args.is_empty());
    }

    #[test]
    fn rejects_garbage_and_non_osc() {
        assert!(decode(b"").is_none());
        assert!(decode(b"hello").is_none());
        assert!(decode(b"\x00\x00\x00\x00").is_none());
        // truncated int argument
        let mut pkt = encode("/a", &[OscArgValue::Int(1)]);
        pkt.truncate(pkt.len() - 2);
        assert!(decode(&pkt).is_none());
    }

    #[test]
    fn listener_receives_a_real_datagram() {
        let mut l = OscListener::bind("127.0.0.1", 0, 256).expect("bind");
        let port = l.status().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&encode("/test", &[OscArgValue::Int(42)]), ("127.0.0.1", port)).unwrap();
        let ev = l.recv_timeout(Duration::from_secs(2)).expect("must receive");
        assert_eq!(ev.address, "/test");
        assert_eq!(ev.args, vec![OscArgValue::Int(42)]);
        assert!(ev.from.is_some());
        l.stop();
    }

    #[test]
    fn drain_is_non_blocking_and_returns_in_order() {
        let mut l = OscListener::bind("127.0.0.1", 0, 256).unwrap();
        let port = l.status().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        for i in 0..5 {
            tx.send_to(&encode("/n", &[OscArgValue::Int(i)]), ("127.0.0.1", port)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(120));
        let evs = l.drain(10);
        assert_eq!(evs.len(), 5, "got {}", evs.len());
        let ints: Vec<i32> = evs.iter().map(|e| match e.args[0] {
            OscArgValue::Int(v) => v,
            _ => -1,
        }).collect();
        assert_eq!(ints, vec![0, 1, 2, 3, 4]);
        // second drain is empty and must not block
        assert!(l.drain(10).is_empty());
        l.stop();
    }

    #[test]
    fn draining_frees_capacity_so_the_queue_never_stays_full() {
        // The first window of datagrams fills the queue; if draining does not
        // lower the backlog counter, every later datagram is dropped forever and
        // the monitor freezes at exactly `capacity` received — the bug an operator
        // sees as "it worked for a while and then nothing".
        let mut l = OscListener::bind("127.0.0.1", 0, 32).unwrap();
        let port = l.status().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        for wave in 0..3 {
            for i in 0..20 {
                tx.send_to(&encode("/n", &[OscArgValue::Int(i)]), ("127.0.0.1", port)).unwrap();
            }
            std::thread::sleep(Duration::from_millis(150));
            let evs = l.drain(100);
            assert_eq!(evs.len(), 20, "wave {wave} must be delivered in full");
        }
        let st = l.status();
        assert_eq!(st.received, 60);
        assert_eq!(st.dropped, 0, "nothing may be dropped while being drained");
        l.stop();
    }

    #[test]
    fn resolume_position_telemetry_never_reaches_the_queue() {
        let mut l = OscListener::bind("127.0.0.1", 0, 64).unwrap();
        let port = l.status().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        // The flood the operator sees on an idle machine.
        for addr in [
            "/composition/selectedlayer/position",
            "/composition/layers/1/position",
            "/composition/layers/1/clips/1/transport/position",
        ] {
            tx.send_to(&encode(addr, &[OscArgValue::Float(0.384)]), ("127.0.0.1", port)).unwrap();
        }
        // The same stream also carries the one message that matters.
        tx.send_to(
            &encode("/composition/layers/1/clips/1/connect", &[OscArgValue::Int(1)]),
            ("127.0.0.1", port),
        ).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let evs = l.drain(10);
        assert_eq!(evs.len(), 1, "only connect survives, got {:?}", evs);
        assert_eq!(evs[0].address, "/composition/layers/1/clips/1/connect");
        let st = l.status();
        assert_eq!(st.filtered, 3);
        assert_eq!(st.received, 1);
        l.stop();
    }

    #[test]
    fn bind_failure_is_a_value_not_a_panic() {
        let first = OscListener::bind("127.0.0.1", 0, 64).unwrap();
        let port = first.status().bind_addr.unwrap().port();
        let second = OscListener::bind("127.0.0.1", port, 64);
        assert!(second.is_err(), "second bind on the same port must return Err");
        drop(first);
    }

    #[test]
    fn stop_releases_the_port() {
        let l = OscListener::bind("127.0.0.1", 0, 64).unwrap();
        let port = l.status().bind_addr.unwrap().port();
        drop(l);
        std::thread::sleep(Duration::from_millis(100));
        let again = OscListener::bind("127.0.0.1", port, 64);
        assert!(again.is_ok(), "port must be reusable after drop");
    }

    #[test]
    fn malformed_datagrams_are_counted_not_fatal() {
        let mut l = OscListener::bind("127.0.0.1", 0, 64).unwrap();
        let port = l.status().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(b"not osc at all", ("127.0.0.1", port)).unwrap();
        tx.send_to(&encode("/ok", &[]), ("127.0.0.1", port)).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let evs = l.drain(10);
        assert_eq!(evs.len(), 1, "only the valid one is delivered");
        assert!(l.status().decode_errors >= 1);
        l.stop();
    }
}
