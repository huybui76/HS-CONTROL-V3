//! Independent AUX and microphone meters with optional playhead correction.

use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, Mutex,
};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use showcore::audio_follow::capture::{Clock, Input, Reading, Reference, Session, Status};
use showcore::audio_follow::{DEFAULT_SEARCH_SECONDS, MAX_SEARCH_SECONDS};
use showcore::model::Clip;
use showcore::time::Rate;
use tauri::State;

use crate::{AppState, Inner};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    Aux,
    Mic,
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<Active>);

struct Active {
    sources: [Option<Armed>; 2],
    auto: bool,
    range: Arc<AtomicU8>,
}

impl Default for Active {
    fn default() -> Self {
        Self {
            sources: [None, None],
            auto: false,
            range: Arc::new(AtomicU8::new(DEFAULT_SEARCH_SECONDS)),
        }
    }
}

fn validate_range(seconds: u8) -> Result<(), String> {
    if seconds > MAX_SEARCH_SECONDS {
        return Err("Phạm vi dò phải từ 0 đến 20 giây.".into());
    }
    Ok(())
}

struct Armed {
    session: Session,
    reference: Arc<Selection>,
}

struct Selection {
    song: String,
    package: Option<PathBuf>,
    media_revision: u64,
    rate: Rate,
    clip: Option<Clip>,
}

impl Selection {
    fn is_current(&self, g: &Inner) -> bool {
        g.project.active_folder_id == self.song
            && g.package == self.package
            && g.media_revision == self.media_revision
            && g.project.rate == self.rate
            && self
                .clip
                .as_ref()
                .is_none_or(|clip| g.project.clips.get(&clip.id) == Some(clip))
    }

    fn is_playing(&self, g: &Inner) -> bool {
        g.engine.playing_song() == Some(self.song.as_str()) && g.engine.clock().state().is_running()
    }
}

impl Armed {
    fn correction(&self, g: &Inner, automatic: bool, now: Instant, range: u8) -> Option<Reading> {
        if !self.reference.is_playing(g) || !self.reference.is_current(g) {
            return None;
        }
        self.session
            .status()
            .correction_at(g.engine.clock(), automatic, now)
            .filter(|reading| reading.range_seconds == range)
            .cloned()
    }
}

impl Sessions {
    pub(crate) fn correct_automatically(&self, g: &mut Inner, now: Instant) {
        let Ok(active) = self.0.try_lock() else {
            return;
        };
        let range = active.range.load(Ordering::Relaxed);
        if !active.auto || range == 0 || g.chase_enabled {
            return;
        }
        // Both inputs measure the same playhead. Prefer AUX even if its offset
        // is already small, so acoustic delay cannot override a good line signal.
        let reading = active
            .sources
            .iter()
            .filter_map(Option::as_ref)
            .find_map(|armed| armed.correction(g, true, now, range));
        if let Some(reading) = reading.filter(|reading| !reading.synchronized) {
            g.nudge_active_playhead(f64::from(reading.offset_ms) / 1000.0);
        }
    }
}

impl Source {
    fn index(self) -> usize {
        match self {
            Self::Aux => 0,
            Self::Mic => 1,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Inputs {
    microphone: Option<String>,
    aux: Vec<AuxInput>,
}

#[derive(Serialize)]
struct AuxInput {
    name: String,
    channels: u16,
}

#[tauri::command]
pub(crate) async fn audio_follow_inputs() -> Result<Inputs, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let devices = showcore::ltc_capture::devices();
        #[cfg(target_os = "macos")]
        let microphone = crate::audio_mac::built_in_input_name();
        #[cfg(not(target_os = "macos"))]
        let microphone = devices
            .iter()
            .find(|(name, _, _)| {
                let name = name.to_lowercase();
                name.contains("built-in") || name.contains("microphone array")
            })
            .map(|(name, _, _)| name.clone());
        let mut aux = Vec::new();
        for (name, channels, _) in devices {
            if microphone.as_ref() != Some(&name)
                && !aux.iter().any(|input: &AuxInput| input.name == name)
            {
                aux.push(AuxInput { name, channels });
            }
        }
        Inputs { microphone, aux }
    })
    .await
    .map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartRequest {
    source: Source,
    song: String,
    device: String,
    channel: u16,
    range_seconds: u8,
    clip_id: Option<String>,
    file: Option<PathBuf>,
}

#[tauri::command]
pub(crate) async fn audio_follow_start(
    app: State<'_, AppState>,
    session: State<'_, Sessions>,
    request: StartRequest,
) -> Result<Status, String> {
    validate_range(request.range_seconds)?;
    let (clip_media, package, media_revision, rate) = {
        let g = app.lock();
        if g.project.active_folder_id != request.song {
            return Err("Bài đang xem đã đổi".into());
        }
        let clip_media = if request.file.is_some() {
            None
        } else {
            let clip = request
                .clip_id
                .as_ref()
                .and_then(|id| g.project.clips.get(id))
                .filter(|clip| {
                    clip.folder_id
                        .as_deref()
                        .unwrap_or(&g.project.active_folder_id)
                        == request.song
                })
                .ok_or("Chọn đoạn audio trên timeline hoặc file tham chiếu")?;
            let media = clip
                .media_id
                .as_ref()
                .and_then(|id| g.project.media.iter().find(|media| &media.id == id))
                .ok_or("Đoạn audio này chưa có file")?;
            Some((clip.clone(), media.clone()))
        };
        (
            clip_media,
            g.package.clone(),
            g.media_revision,
            g.project.rate,
        )
    };
    let (reference, clip) = if let Some((clip, media)) = clip_media {
        let media_root = package
            .clone()
            .ok_or("Không tìm thấy thư mục nhạc của project")?;
        let path = tauri::async_runtime::spawn_blocking(move || {
            showcore::media::resolve(&media_root, &media)
        })
        .await
        .map_err(|error| error.to_string())?
        .ok_or("Không tìm thấy file nhạc tham chiếu")?;
        let source_end = clip.source_in_secs + clip.duration_frames as f64 / rate.as_f64();
        (
            Reference {
                path,
                timeline_start: clip.start_frame as f64 / rate.as_f64(),
                source_start: clip.source_in_secs,
                source_end: Some(source_end),
            },
            Some(clip),
        )
    } else {
        let path = request.file.ok_or("Chọn file nhạc tham chiếu")?;
        (
            Reference {
                path,
                timeline_start: 0.0,
                source_start: 0.0,
                source_end: None,
            },
            None,
        )
    };
    let input = Input {
        device: request.device,
        channel: request.channel,
        microphone: matches!(request.source, Source::Mic),
    };
    let state = app.inner.clone();
    let mut sessions = session.0.lock().map_err(|error| error.to_string())?;
    let range = sessions.range.clone();
    let slot = &mut sessions.sources[request.source.index()];
    if slot.is_some() {
        return Err("Nguồn này đang bật. Hãy tắt trước khi đổi ngõ vào.".into());
    }
    range.store(request.range_seconds, Ordering::Relaxed);
    let selection = Arc::new(Selection {
        song: request.song,
        package,
        media_revision,
        rate,
        clip,
    });
    let clock_selection = selection.clone();
    let started = Session::start(reference, input, move |at| {
        let g = state.lock().unwrap();
        if !clock_selection.is_current(&g) {
            return Clock::ReferenceChanged;
        }
        let clock = g.engine.clock();
        if !clock_selection.is_playing(&g) || !clock.sample_is_current(clock.epoch(), at) {
            return Clock::Waiting;
        }
        Clock::Playing {
            epoch: clock.epoch(),
            seconds: clock.seconds_at(at),
            range_seconds: range.load(Ordering::Relaxed),
            rate: clock.rate(),
        }
    })?;
    let first_status = started.status();
    *slot = Some(Armed {
        session: started,
        reference: selection,
    });
    Ok(first_status)
}

#[tauri::command]
pub(crate) fn audio_follow_stop(session: State<Sessions>, source: Source) {
    session.0.lock().unwrap().sources[source.index()] = None;
}

#[tauri::command]
pub(crate) fn audio_follow_status(session: State<Sessions>) -> [Option<Status>; 2] {
    let sessions = session.0.lock().unwrap();
    std::array::from_fn(|index| {
        sessions.sources[index]
            .as_ref()
            .map(|armed| armed.session.status())
    })
}

#[tauri::command]
pub(crate) fn audio_follow_set_auto(session: State<Sessions>, enabled: bool) {
    session.0.lock().unwrap().auto = enabled;
}

#[tauri::command]
pub(crate) fn audio_follow_set_range(session: State<Sessions>, seconds: u8) -> Result<(), String> {
    validate_range(seconds)?;
    session
        .0
        .lock()
        .unwrap()
        .range
        .store(seconds, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
pub(crate) fn audio_follow_apply(
    app: State<AppState>,
    session: State<Sessions>,
    source: Source,
    epoch: u64,
    offset_ms: i32,
) -> Result<bool, String> {
    let mut g = app.lock();
    let active = session.0.lock().unwrap();
    let range = active.range.load(Ordering::Relaxed);
    if range == 0 {
        return Ok(false);
    }
    let reading = active.sources[source.index()]
        .as_ref()
        .and_then(|armed| armed.correction(&g, false, Instant::now(), range))
        .ok_or("Chờ số đo của bài đang phát.")?;
    // The panel may be one refresh behind. Keep the number the operator chose
    // when it still describes the current playback and agrees with the meter.
    if reading.epoch != epoch
        || offset_ms.unsigned_abs() > u32::from(range) * 1000
        || reading.offset_ms.abs_diff(offset_ms) > 75
    {
        return Err("Số đo đã thay đổi. Hãy bấm độ lệch mới.".into());
    }
    if reading.synchronized {
        return Ok(false);
    }
    Ok(g.nudge_active_playhead(f64::from(offset_ms) / 1000.0))
}
