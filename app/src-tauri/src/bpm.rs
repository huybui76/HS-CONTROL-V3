use super::*;
use showcore::model::{CueInstance, EnvPoint, TrackKind};
use std::sync::atomic::{AtomicU64, Ordering};

static JOB: AtomicU64 = AtomicU64::new(0);
#[tauri::command]
pub fn cancel_bpm() {
    JOB.fetch_add(1, Ordering::SeqCst);
}

fn ready(g: &Inner, song: &str) -> Result<(), String> {
    if g.engine.mode() != OutputMode::Safe
        || g.engine.clock().state() == showcore::TransportState::Playing
        || g.chase_enabled
    {
        return Err("Dừng phát, tắt chase và chuyển sang SAFE".into());
    }
    if song != g.project.active_folder_id {
        return Err("Bài đã thay đổi".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn analyze_bpm(
    st: State<'_, AppState>,
    song: String,
    clip: String,
) -> Result<(String, Vec<[f32; 2]>), String> {
    let (root, media, start, duration, revision, job) = {
        let g = st.lock();
        ready(&g, &song)?;
        let c = g
            .project
            .clips
            .get(&clip)
            .filter(|c| c.folder_id.as_ref() == Some(&song))
            .ok_or("Chọn clip nhạc")?;
        let media = g
            .project
            .media
            .iter()
            .find(|m| Some(&m.id) == c.media_id.as_ref())
            .ok_or("Không thấy file")?
            .clone();
        (
            g.package.clone().ok_or("Thiếu thư mục nhạc")?,
            media,
            c.source_in_secs,
            c.duration_frames as f64 / g.project.rate.as_f64(),
            g.revision,
            JOB.fetch_add(1, Ordering::SeqCst) + 1,
        )
    };
    if duration > 3600. || duration < 3. {
        return Err("Chọn đoạn từ 3 giây đến 60 phút".into());
    }
    let inner = st.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let check = || -> Result<(), String> {
            if JOB.load(Ordering::SeqCst) != job {
                return Err("Đã hủy phân tích".into());
            }
            let g = inner.lock().map_err(|e| e.to_string())?;
            ready(&g, &song)?;
            if revision != g.revision {
                return Err("Show đã thay đổi".into());
            }
            Ok(())
        };
        check()?;
        let path = showcore::media::resolve(&root, &media).ok_or("Không tìm thấy file nhạc")?;
        let bins = decode_bins(&path, start, duration, check)?;
        Ok((revision.to_string(), bins))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn decode_bins(
    path: &std::path::Path,
    start: f64,
    duration: f64,
    check: impl Fn() -> Result<(), String>,
) -> Result<Vec<[f32; 2]>, String> {
    let mut src = showcore::audio::decode::FileSource::open(path).map_err(|e| e.to_string())?;
    let hz = src.info().sample_rate as f64;
    let ch = src.info().channels.max(1) as usize;
    let first = (start * hz).round() as u64;
    if src.seek(first) != first {
        return Err("Không định vị được đầu clip".into());
    }
    let mut bins = Vec::new();
    let mut buf = vec![0f32; 8192 * ch];
    let mut low = 0f32;
    let alpha = 1. - (-2. * std::f32::consts::PI * 150. / hz as f32).exp();
    let mut pos = 0usize;
    let (mut sum, mut bass, mut count) = (0., 0., 0usize);
    while pos < (duration * hz) as usize {
        check()?;
        let n = src.read(&mut buf, 8192.min((duration * hz) as usize - pos));
        if n == 0 {
            break;
        }
        for frame in buf[..n * ch].chunks_exact(ch) {
            let v = frame.iter().sum::<f32>() / ch as f32;
            low += alpha * (v - low);
            sum += v * v;
            bass += low * low;
            count += 1;
            pos += 1;
            if pos >= ((bins.len() + 1) as f64 * hz / 100.).round() as usize {
                bins.push([(sum / count as f32).sqrt(), (bass / count as f32).sqrt()]);
                sum = 0.;
                bass = 0.;
                count = 0;
            }
        }
    }
    check()?;
    Ok(bins)
}

#[derive(serde::Deserialize)]
pub struct Event {
    name: String,
    address: String,
    mode: String,
    level: u16,
    frame: u64,
    duration: u64,
}

fn prefix(clip: &str) -> String {
    format!("hsfx-{}-{clip}-", clip.len())
}
fn osc_layer(address: &str) -> Option<u32> {
    address
        .strip_prefix("/composition/layers/")?
        .split_once('/')?
        .0
        .parse()
        .ok()
}

fn allowed(address: &str, layers: &[u32]) -> bool {
    let Some(path) = address.strip_prefix("/composition/layers/") else {
        return false;
    };
    let Some((id, path)) = path.split_once('/') else {
        return false;
    };
    if !id
        .parse::<u32>()
        .is_ok_and(|n| n > 0 && layers.contains(&n))
    {
        return false;
    }
    path.split('/')
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        && !address.to_ascii_lowercase().contains("cam")
        && (path == "video/opacity"
            || path.starts_with("video/effects/")
            || (path.starts_with("clips/") && path.ends_with("/connect")))
}

fn replace(
    p: &mut Project,
    song: &str,
    clip: &str,
    output: &str,
    layers: &[u32],
    events: Vec<Event>,
) -> Result<(), String> {
    if p.active_folder_id != song || p.song_locked(song) {
        return Err("Bài đã khóa hoặc đã đổi".into());
    }
    let c = p
        .clips
        .get(clip)
        .filter(|c| c.folder_id.as_deref() == Some(song) && c.media_id.is_some())
        .ok_or("Không tìm thấy clip")?;
    let (start, len) = (c.start_frame, c.duration_frames);
    if events.len() > 5000
        || (!events.is_empty() && !p.osc_outputs.iter().any(|o| o.id == output && o.enabled))
    {
        return Err("Kiểm tra đầu ra OSC hoặc giảm số cue xuống 5000".into());
    }
    let tag = prefix(clip);
    let old: Vec<_> = p
        .instances
        .values()
        .filter(|i| {
            i.folder_id == song && i.cue_id.starts_with(&tag) && i.id.starts_with("hsbeat-")
        })
        .cloned()
        .collect();
    for i in &old {
        if p.lane_locked(&i.track) {
            return Err("Lane FX đã khóa".into());
        }
        p.remove_instance(&i.id);
    }
    let mut seen = std::collections::HashSet::new();
    for i in old {
        if !seen.insert((i.cue_id.clone(), i.track.clone())) {
            continue;
        }
        if !p.instances.values().any(|x| x.cue_id == i.cue_id)
            && !p
                .clips
                .values()
                .any(|c| c.cue_id.as_ref() == Some(&i.cue_id))
        {
            p.remove_cue(&i.cue_id);
        }
        if !p
            .instances
            .values()
            .any(|x| x.folder_id == song && x.track == i.track)
            && !p
                .clips
                .values()
                .any(|x| x.track == i.track && x.folder_id.as_deref() == Some(song))
        {
            let f = p
                .folders
                .iter_mut()
                .find(|f| f.id == song)
                .ok_or("Thiếu bài")?;
            if f.tracks
                .iter()
                .any(|t| t.id == i.track && t.name.starts_with("FX · "))
            {
                f.remove_lane(&i.track);
            }
        }
    }
    // Validate against the actual timeline too, including cues on other lanes.
    let mut occupied = std::collections::HashMap::<u32, Vec<(u64, u64)>>::new();
    for i in p.instances.values().filter(|i| i.folder_id == song) {
        let Some(c) = p.cues.get(&i.cue_id) else {
            continue;
        };
        if !i.is_emitting(c) || !c.routes_to(output) {
            continue;
        }
        if let Some(layer) = osc_layer(&c.osc_address) {
            occupied.entry(layer).or_default().push((
                i.start_frame,
                i.start_frame.saturating_add(i.duration_frames.max(1)),
            ));
        }
    }
    let mut busy_until = std::collections::HashMap::new();
    let mut defs = std::collections::HashMap::new();
    let mut last = std::collections::HashMap::new();
    for e in events {
        let critical = matches!(e.name.as_str(), "Strobe" | "Blackout");
        let fps = p.rate.as_f64();
        let min_gap = if critical {
            (fps * 8.).ceil() as u64
        } else {
            0
        };
        if critical && (e.mode != "hold" || e.duration > (fps * 0.20).ceil() as u64)
            || last
                .get(&e.address)
                .is_some_and(|end: &u64| e.frame < end.saturating_add(min_gap))
            || e.frame.saturating_add(e.duration) > len
            || e.duration < 3
            || e.level > 1000
            || !allowed(&e.address, layers)
        {
            return Err(format!("Kiểm tra layer cho phép và OSC của {}", e.name));
        }
        let layer = osc_layer(&e.address).ok_or("Thiếu layer OSC")?;
        let at = start.checked_add(e.frame).ok_or("Sai thời điểm")?;
        let end = at.checked_add(e.duration).ok_or("Sai thời lượng")?;
        if busy_until.get(&layer).is_some_and(|prev| at < *prev)
            || occupied
                .get(&layer)
                .is_some_and(|ranges| ranges.iter().any(|&(a, b)| a < end && at < b))
        {
            return Err(format!("Cue trùng trên layer {layer}. Hãy xem thử lại."));
        }
        busy_until.insert(layer, end);
        last.insert(e.address.clone(), e.frame + e.duration);
        let key = (e.name.clone(), e.address.clone(), e.mode.clone());
        if !defs.contains_key(&key) {
            let id = fresh_id(&tag, |k| p.cues.contains_key(k));
            let mut cue = Cue::new(&id, format!("FX · {}", e.name));
            cue.default_mode = match e.mode.as_str() {
                "hold" => CueMode::Hold,
                "trigger" => CueMode::Trigger,
                "float" => CueMode::Float,
                _ => return Err("Mode FX không hợp lệ".into()),
            };
            cue.default_duration_frames = e.duration;
            cue.osc_address = e.address;
            cue.osc_out_ids = Some(vec![output.to_owned()]);
            cue.default_args = vec![OscArg::Int(1)];
            let f = p
                .folders
                .iter_mut()
                .find(|f| f.id == song)
                .ok_or("Thiếu bài")?;
            let lane = f.add_lane(TrackKind::Record)?;
            f.tracks
                .iter_mut()
                .find(|t| t.id == lane)
                .ok_or("Thiếu lane")?
                .name = cue.name.clone();
            p.add_cue_to_folder(cue, song).map_err(|e| e.to_string())?;
            defs.insert(key.clone(), (id, lane));
        }
        let (id, lane) = &defs[&key];
        let mut i = CueInstance::from_cue(
            fresh_id("hsbeat", |k| p.instances.contains_key(k)),
            &p.cues[id],
            start.checked_add(e.frame).ok_or("Sai thời điểm")?,
            lane,
        );
        i.duration_frames = e.duration;
        if i.mode == CueMode::Float {
            i.args = vec![OscArg::Float(0.)];
            i.envelope = vec![
                EnvPoint::clamped(0, 0),
                EnvPoint::clamped(e.duration / 3, e.level),
                EnvPoint::clamped(e.duration - 1, 0),
            ];
        }
        p.add_instance(i).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn apply_bpm(
    st: State<AppState>,
    song: String,
    clip: String,
    output: String,
    layers: Vec<u32>,
    events: Vec<Event>,
    revision: String,
) -> Result<(), String> {
    let mut g = st.lock();
    ready(&g, &song)?;
    require_project_revision(&g, Some(&revision))?;
    edit(&mut g, |p| {
        replace(p, &song, &clip, &output, &layers, events)
    })
}

#[tauri::command]
pub fn bpm_control(
    st: State<AppState>,
    action: String,
    output: String,
    bpm: f32,
    song: String,
    layers: Vec<u32>,
) -> Result<bool, String> {
    let mut g = st.lock();
    match action.as_str() {
        "status" => {}

        _ if g.engine.mode() != OutputMode::Live => return Err("SAFE · Không gửi OSC".into()),
        "arm" => {
            if g.fx_stop.running {
                return Err("Đang ngắt FX".into());
            }
            let ids: std::collections::HashSet<_> = g
                .project
                .cues
                .values()
                .filter(|c| c.id.starts_with("hsfx-") && c.folder_id.as_ref() == Some(&song))
                .map(|c| c.id.clone())
                .collect();
            if g.engine.auto_fx_active()
                || ids.is_empty()
                || song != g.project.active_folder_id
                || !g
                    .project
                    .osc_outputs
                    .iter()
                    .any(|o| o.enabled && o.id == output)
                || ids.iter().any(|id| {
                    let c = &g.project.cues[id];
                    !allowed(&c.osc_address, &layers)
                        || c.osc_out_ids.as_deref() != Some(std::slice::from_ref(&output))
                })
            {
                return Err("Kiểm tra cue FX, layer và đầu ra của bài".into());
            }
            g.engine.set_auto_fx(ids);
        }
        "tempo" | "resync" => {
            if !g
                .project
                .osc_outputs
                .iter()
                .any(|o| o.enabled && o.id == output)
                || !(30.0..=400.0).contains(&bpm)
            {
                return Err("Kiểm tra BPM và OSC out".into());
            }
            g.engine.queue_tempo(output, bpm, action == "resync")
        }
        _ => return Err("Lệnh không hợp lệ".into()),
    }
    Ok(g.engine.auto_fx_active())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wav_trim_and_cancel() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("beat.wav");
        let mut wav = Vec::new();
        let size = 8000u32 * 6 * 2;
        wav.extend(b"RIFF");
        wav.extend((36 + size).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        for v in [16u32, 65537, 8000, 16000, 1048578] {
            wav.extend(v.to_le_bytes());
        }
        wav.extend(b"data");
        wav.extend(size.to_le_bytes());
        for i in 0..size / 2 {
            let v = if i >= 8000 && i % 4000 < 80 {
                16000i16
            } else {
                0
            };
            wav.extend(v.to_le_bytes());
        }
        std::fs::write(&path, wav).unwrap();
        let bins = decode_bins(&path, 1., 4., || Ok(())).unwrap();
        assert_eq!(bins.len(), 400);
        for (i, b) in bins.iter().enumerate() {
            assert_eq!(b[0] > 0.4, i % 50 == 0);
        }
        assert!(decode_bins(&path, 0., 4., || Err("stop".into())).is_err());
    }

    fn sample() -> Project {
        let mut p = Project::new("Test");
        p.osc_outputs[0].enabled = true;
        let mut c = showcore::model::timeline::Clip::new("music", "a1", 90, 300);
        c.folder_id = Some("main".into());
        c.media_id = Some("wav".into());
        p.clips.insert(c.id.clone(), c);
        p.add_cue_to_folder(Cue::new("original", "Original"), "main")
            .unwrap();
        p.add_instance(CueInstance::from_cue(
            "manual",
            &p.cues["original"],
            123,
            "v1",
        ))
        .unwrap();
        p
    }
    fn fx() -> Event {
        Event {
            name: "Opacity".into(),
            address: "/composition/layers/2/video/opacity".into(),
            mode: "float".into(),
            level: 650,
            frame: 20,
            duration: 10,
        }
    }
    #[test]
    fn reject_layer_overlap_even_with_different_clip_addresses() {
        let mut p = sample();
        let mut next = fx();
        next.frame = 29;
        next.address = "/composition/layers/2/clips/4/connect".into();
        assert!(replace(&mut p, "main", "music", "out1", &[2], vec![fx(), next]).is_err());
    }
    #[test]
    fn cleanup_and_replace_keep_original() {
        let mut p = sample();
        let before = p.folders[0].tracks.len();
        for _ in 0..2 {
            replace(&mut p, "main", "music", "out1", &[2], vec![fx()]).unwrap();
            assert_eq!(p.instances.len(), 2);
            assert_eq!(p.folders[0].tracks.len(), before + 1);
            let i = p.instances.values().find(|i| i.id != "manual").unwrap();
            assert_eq!(i.start_frame, 110);
            assert_eq!(i.envelope[1].value_milli, 650);
        }
        replace(&mut p, "main", "music", "", &[], vec![]).unwrap();
        assert_eq!(p.instances.len(), 1);
        assert_eq!(p.instances["manual"].start_frame, 123);
        assert_eq!(p.folders[0].tracks.len(), before);
    }
    #[test]
    fn locked_and_camera_and_stale_rejected() {
        let mut p = sample();
        p.folders[0].edit_locked = true;
        assert!(replace(&mut p, "main", "music", "out1", &[2], vec![fx()]).is_err());
        p.folders[0].edit_locked = false;
        assert!(replace(&mut p, "main", "music", "out1", &[3], vec![fx()]).is_err());
        assert!(!allowed(
            "/composition/layers/2/video/effects/cam/opacity",
            &[2]
        ));
        let mut g = initial_inner(p.clone(), PlaybackEngine::new(p, 0));
        assert!(ready(&g, "main").is_ok());
        assert!(require_project_revision(&g, Some("wrong")).is_err());
        g.engine.set_mode(OutputMode::Live);
        assert!(ready(&g, "main").is_err());
    }
    #[derive(Default)]
    struct Capture(Vec<Emission>);
    impl Sink for Capture {
        fn send(&mut self, e: &Emission) {
            self.0.push(e.clone());
        }
    }
    #[test]
    fn bpm_sync_safe_and_target() {
        let mut e = PlaybackEngine::new(sample(), 0);
        let mut sink = Capture::default();
        e.enable_osc_destination("127.0.0.1", 7001);
        e.queue_tempo("out1".into(), 120., true);
        e.set_mode(OutputMode::Live);
        e.drain_pending_manual(&mut sink);
        assert!(sink.0.is_empty());
        e.queue_tempo("out1".into(), 120., true);
        e.drain_pending_manual(&mut sink);
        assert_eq!(sink.0.len(), 2);
        assert_eq!(sink.0[0].args, vec![OscArg::Float(120.)]);
    }
}

type ClipTarget = (String, u32, u32);
#[derive(Default)]
pub(super) struct StopState {
    pub(super) pending: Option<tokio::sync::oneshot::Sender<Vec<ClipTarget>>>,
    running: bool,
    generation: u64,
}

impl StopState {
    pub(super) fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.running = false;
        self.pending = None;
    }
}

// Reading Arena before clearing is essential. A blind /clear would also
// disconnect a clip the operator has since started on that layer.
async fn connected(client: &reqwest::Client, url: &str) -> Result<bool, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let data = response.bytes().await.map_err(|e| e.to_string())?;
    let clip: serde_json::Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    match clip.pointer("/connected/value").and_then(|v| v.as_str()) {
        Some("Connected" | "Connected & previewing") => Ok(true),
        Some("Empty" | "Disconnected" | "Previewing") => Ok(false),
        _ => Err("Không đọc được trạng thái clip".into()),
    }
}

async fn release_clip(
    client: &reqwest::Client,
    inner: &Mutex<Inner>,
    epoch: u64,
    target: ClipTarget,
) -> Result<(), String> {
    let (host, layer, clip) = target;
    let ip = if host == "localhost" {
        std::net::IpAddr::from([127, 0, 0, 1])
    } else {
        host.parse().map_err(|_| "Cần địa chỉ IP Arena")?
    };
    let base = format!(
        "http://{}/api/v1/composition/layers/{layer}",
        std::net::SocketAddr::new(ip, 8080)
    );
    let url = format!("{base}/clips/{clip}");
    if !connected(client, &url).await? {
        return Ok(());
    }
    {
        let g = inner.lock().map_err(|e| e.to_string())?;
        if g.engine.mode() != OutputMode::Live
            || g.engine.auto_fx_active()
            || epoch != g.fx_stop.generation
            || !g
                .project
                .osc_outputs
                .iter()
                .any(|o| o.enabled && o.host == host)
        {
            return Err("Trạng thái đầu ra đã đổi".into());
        }
    }
    client
        .post(format!("{base}/clear"))
        .body("")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    for _ in 0..5 {
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        if !connected(client, &url).await? {
            return Ok(());
        }
    }
    Err("Clip vẫn chạy".into())
}

#[tauri::command]
pub async fn stop_fx(st: State<'_, AppState>) -> Result<bool, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let epoch = {
        let mut g = st.lock();
        if !g.engine.auto_fx_active() {
            return Ok(false);
        }
        g.engine.set_auto_fx(Default::default());
        g.fx_stop.running = true;
        g.fx_stop.pending = Some(tx);
        g.fx_stop.generation
    };
    let result = async {
        let clips = tokio::time::timeout(std::time::Duration::from_secs(1), rx)
            .await
            .map_err(|_| "Chưa xác nhận dừng FX")?
            .map_err(|_| "Đã hủy ngắt FX")?;
        if clips.is_empty() {
            return Ok(false);
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_millis(750))
            .build()
            .map_err(|e| e.to_string())?;
        let mut jobs = Vec::new();
        for target in clips {
            let inner = st.inner.clone();
            let client = client.clone();
            jobs.push((
                target.1,
                tauri::async_runtime::spawn(async move {
                    release_clip(&client, &inner, epoch, target).await
                }),
            ));
        }
        let mut failed = Vec::new();
        for (layer, job) in jobs {
            if !matches!(job.await, Ok(Ok(()))) {
                failed.push(layer.to_string());
            }
        }
        if failed.is_empty() {
            Ok(false)
        } else {
            Err(format!(
                "Đã dừng cue FX. Kiểm tra Arena Web Server 8080 và layer {} có thể vẫn chạy",
                failed.join(", ")
            ))
        }
    }
    .await;
    let mut g = st.lock();
    if g.fx_stop.generation == epoch {
        g.fx_stop.cancel();
    }
    result
}
