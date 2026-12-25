use super::Inner;
use showcore::model::cue::{Cue, CueMode, ModeSource, OscArg};
use showcore::model::{LengthSource, MidiControlKey, MidiControlKind, Project};
use showcore::osc_in::{opacity_milli, OscArgValue, OscEvent, ResolumeOpacity};
use showcore::press_classify::{self, PressClass, PressObservation, UnknownReason};
use showcore::resolume_map::{clip_for_address, ResolumeClip, TriggerStyle};
use showcore::resolume_shortcuts::EffectControl;

const OPACITY_IDLE_SECS: f64 = 1.0;

pub(super) struct OpacityTake {
    block: String,
    start: u64,
    epoch: u64,
    last_at: f64,
}

// MIDI and Arena feedback are drained independently. Give an early OSC
// packet a short chance to meet its MIDI stroke, retaining its original frame.
const MIDI_LEAD_WAIT: f64 = 0.040;

pub(super) struct PendingOpacity {
    song: String,
    address: String,
    frame: u64,
    value: u16,
    epoch: u64,
    at: f64,
}

fn midi_owns_opacity(g: &Inner, address: &str) -> bool {
    let song = &g.project.active_folder_id;
    g.project.cues.values().any(|cue| {
        cue.folder_id.as_ref() == Some(song) && cue.osc_address.trim() == address
            && cue.midi_key.as_ref().is_some_and(|key| g.engine.recorder().fader_value(key).is_some())
    })
}

pub(super) fn flush_opacity(g: &mut Inner, now: f64) -> bool {
    let mut changed = false;
    while g.pending_opacity.front().is_some_and(|p| p.at + MIDI_LEAD_WAIT <= now) {
        let p = g.pending_opacity.pop_front().unwrap();
        if p.song == g.project.active_folder_id && !midi_owns_opacity(g, &p.address) {
            changed |= write_opacity(g, &p.address, p.frame, p.value, p.epoch, p.at);
        }
    }
    changed
}

pub(super) fn record_opacity_events(g: &mut Inner, events: &[OscEvent], now: f64) -> bool {
    if g.project.song_locked(&g.project.active_folder_id) { return false; }
    if !g.engine.midi_recording() { return false; }
    let mut changed = flush_opacity(g, now);
    for event in events {
        let address = event.address.trim();
        let Some(target) = ResolumeOpacity::from_address(address) else { continue };
        // Arena broadcasts every frame of a clip's opacity timeline on connect.
        // These are not fader gestures, even when the connect came from Arena.
        if let ResolumeOpacity::Clip { layer, clip } = target {
            if g.resolume.as_ref().is_some_and(|(_, map)| map.clips.iter().any(|c|
                c.timeline_opacity && u32::from(c.layer) + 1 == layer && u32::from(c.column) + 1 == clip
            )) { continue; }
        }
        let value = match event.args.first() {
            Some(OscArgValue::Float(value)) => opacity_milli(*value),
            Some(OscArgValue::Int(value @ (0 | 1))) => Some(*value as u16 * 1000),
            _ => None,
        };
        let Some(value) = value else { continue };
        if g.engine.is_own_opacity_echo(address, value) { continue; }

        // A fast CC sweep can advance several samples before Arena echoes it.
        // The entire open stroke owns its address, even with multiple cue aliases.
        if midi_owns_opacity(g, address) {
            g.opacity_takes.remove(address);
            continue;
        }
        let received = g.engine.osc_received_at(event);
        let frame = super::midi_capture_frame(&g.engine, &g.project.active_folder_id, received);
        let epoch = g.engine.clock().epoch();
        if g.project.cues.values().any(|cue| cue.osc_address.trim() == address
            && cue.midi_key.as_ref().is_some_and(super::keys_is_continuous))
        {
            g.pending_opacity.push_back(PendingOpacity {
                song: g.project.active_folder_id.clone(), address: address.into(), frame, value, epoch, at: now,
            });
        } else {
            changed |= write_opacity(g, address, frame, value, epoch, now);
        }
    }
    if changed { g.touch_performance(); }
    changed
}

fn write_opacity(g: &mut Inner, address: &str, frame: u64, value: u16, epoch: u64, now: f64) -> bool {
    if g.project.song_locked(&g.project.active_folder_id) { return false; }
    let song = &g.project.active_folder_id;
    let cue_id = g.project.cue_for_address_in(song, address).map(|cue| cue.id.clone());
    g.opacity_takes.retain(|_, take| now - take.last_at < OPACITY_IDLE_SECS);
    if let Some(take) = g.opacity_takes.get_mut(address) {
        if let Some(block) = g.project.instances.get_mut(&take.block).filter(|block| {
            take.epoch == epoch && block.start_frame == take.start && block.folder_id == *song
                && block.mode == CueMode::Float && Some(&block.cue_id) == cue_id.as_ref()
                && block.envelope.last().is_some_and(|point| {
                    frame >= block.start_frame.saturating_add(point.at)
                        && block.duration_frames == point.at.saturating_add(1)
                })
        }) {
            take.last_at = now;
            return showcore::midi_record::write_float_point(block, frame - take.start, value);
        }
    }

    let song = song.clone();
    let Some(cue_id) = cue_id.or_else(|| g.project.cue_for_inbound_opacity(&song, address, value)) else {
        return false;
    };
    let Ok(block) = showcore::midi_record::begin_float_take(&mut g.project, &cue_id, frame, value) else {
        return false;
    };
    g.opacity_takes.insert(address.to_owned(), OpacityTake { block, start: frame, epoch, last_at: now });
    true
}

pub(super) fn record_effect_buttons(g: &mut Inner, events: &[OscEvent], now: f64) -> bool {
    if g.project.song_locked(&g.project.active_folder_id) { return false; }
    if !g.engine.midi_recording() { return false; }
    let mut changed = false;
    for event in events {
        let address = event.address.trim();
        let Some(control) = EffectControl::from_address(address) else { continue };
        if !g.effect_buttons.is_button(&control, event.args.is_empty()) || g.engine.is_own_echo(address) {
            continue;
        }
        let Some(args) = effect_press_args(&event.args) else { continue };
        let song = g.project.active_folder_id.clone();
        let Some(cue) = g.project.cue_for_inbound_effect_button(&song, address, &args) else { continue };
        let frame = super::midi_capture_frame(&g.engine, &song, g.engine.osc_received_at(event));
        let captured = g.capture_echoes.take(address, now);
        if let Ok(block) = showcore::midi_record::record_effect_button(
            &mut g.project, &cue, frame, args, captured.as_deref(),
        ) {
            g.engine.acknowledge_recorded_trigger(&song, block);
            changed = true;
        }
    }
    if changed { g.touch_performance(); }
    changed
}

fn effect_press_args(args: &[OscArgValue]) -> Option<Vec<OscArg>> {
    match args.first() {
        None | Some(OscArgValue::Bool(true)) => {}
        Some(OscArgValue::Int(value)) if *value != 0 => {}
        Some(OscArgValue::Float(value)) if value.is_finite() && *value != 0.0 => {}
        _ => return None,
    }
    args.iter().map(|arg| match arg {
        OscArgValue::Int(value) => Some(OscArg::Int(*value)),
        OscArgValue::Float(value) if value.is_finite() => Some(OscArg::Float(*value)),
        OscArgValue::Bool(value) => Some(OscArg::Bool(*value)),
        OscArgValue::Str(value) => Some(OscArg::Str(value.clone())),
        _ => None,
    }).collect()
}

pub(super) fn clip_base(address: &str) -> Option<&str> {
    let base = address.trim().strip_suffix("/connect")?;
    let (layer, clip) = showcore::clip_state::parse_clip_path(base)?;
    (layer > 0 && clip > 0 && base.split('/').count() == 6).then_some(base)
}

fn apply_clip(cue: &mut Cue, clip: &ResolumeClip, fps: u32) -> bool {
    let mut changed = false;
    if cue.clip_name.is_none() && !clip.name.is_empty() {
        cue.clip_name = Some(clip.name.clone());
        changed = true;
    }
    if cue.video_length_frames.is_none() && clip.duration_secs > 0.0 {
        cue.video_length_frames = Some((clip.duration_secs * f64::from(fps)).round() as u64);
        cue.length_source = LengthSource::Resolume;
        changed = true;
    }
    if !matches!(
        cue.mode_source,
        ModeSource::Manual | ModeSource::MidiLearn | ModeSource::ResolumeLive
    ) {
        if let Some(mode) = clip.trigger_style.map(TriggerStyle::cue_mode) {
            changed |= set_mode(cue, mode, ModeSource::Resolume);
        }
    }
    changed
}

fn set_mode(cue: &mut Cue, mode: CueMode, source: ModeSource) -> bool {
    if cue.default_mode == mode && cue.mode_source == source {
        return false;
    }
    cue.default_mode = mode;
    cue.mode_source = source;
    cue.mode_observation = None;
    true
}

fn assign_key(project: &mut Project, cue_id: &str, address: &str, key: MidiControlKey) -> bool {
    if project.cue_locked(cue_id) { return false; }
    let Some(cue) = project.cues.get(cue_id) else {
        return false;
    };
    if cue.midi_key.as_ref() == Some(&key) {
        return true;
    }
    if project
        .midi_osc_address(&key)
        .is_some_and(|bound| bound != address)
        || cue.folder_id.as_ref().is_some_and(|song| {
            project
                .cues_of_key_in(song, &key)
                .iter()
                .any(|other| other.id != cue_id)
        })
    {
        return false;
    }
    project.cues.get_mut(cue_id).unwrap().midi_key = Some(key);
    // The address has already been checked as a clip connect and the cue exists.
    project.set_cue_osc_address(cue_id, address).is_ok()
}

pub(super) fn fill_saved_clip(g: &mut Inner, cue_id: &str, address: &str) -> bool {
    if g.project.cue_locked(cue_id) { return false; }
    if clip_base(address).is_none() {
        return false;
    }
    let map = g.resolume_map(false);
    let clip = clip_for_address(&map.clips, address).cloned();
    let fps = g.project.rate.nominal().max(1);
    let live_mode = clip_base(address)
        .and_then(|base| g.live_styles.effective(base))
        .map(TriggerStyle::cue_mode);
    let Some(cue) = g.project.cues.get_mut(cue_id) else {
        return false;
    };
    let mut changed = clip.as_ref().is_some_and(|clip| apply_clip(cue, clip, fps));
    if let Some(mode) = live_mode.filter(|_| cue.mode_source != ModeSource::Manual) {
        changed |= set_live_mode(cue, mode);
    }
    let needs_key = cue.midi_key.is_none();
    if changed {
        g.project.revision = g.project.revision.wrapping_add(1);
    }
    if needs_key {
        let clip_id = clip.and_then(|clip| clip.unique_id);
        let key = g
            .shortcut_map()
            .and_then(|map| map.unique_key_for_clip(address, clip_id))
            .cloned();
        if let Some(key) = key {
            changed |= assign_key(&mut g.project, cue_id, address, key);
        }
    }
    changed
}

#[derive(Clone, serde::Serialize)]
pub(super) struct ModeLearnStatus {
    cue_id: String,
    message: String,
}

pub(super) struct ModeLearn {
    pub(super) cue_id: String,
    address: String,
    expected: Option<MidiControlKey>,
    polled: bool,
    press: Option<LearnPress>,
}

impl ModeLearn {
    pub(super) fn is_test_clip(&self, address: &str) -> bool {
        self.press.is_some() && self.address == address
    }
}

struct LearnPress {
    key: MidiControlKey,
    down: f64,
    up: Option<f64>,
}

pub(super) fn start_mode_learn(
    g: &mut Inner,
    cue_id: &str,
    address: String,
    key: Option<MidiControlKey>,
) {
    g.mode_learn = Some(ModeLearn {
        cue_id: cue_id.into(),
        address,
        expected: key,
        polled: false,
        press: None,
    });
    mode_message(g, cue_id, "Giữ rồi nhả phím MIDI một lần");
}

fn mode_message(g: &mut Inner, cue_id: &str, message: impl Into<String>) {
    g.mode_learn_status = Some(ModeLearnStatus {
        cue_id: cue_id.into(),
        message: message.into(),
    });
}

pub(super) fn feed_mode_learn(g: &mut Inner, key: &MidiControlKey, on: bool, at: f64) -> bool {
    let Some(learn) = &mut g.mode_learn else {
        return false;
    };
    if key.kind != MidiControlKind::Note {
        return false;
    }
    if let Some(expected) = &learn.expected {
        if expected.channel != key.channel
            || expected.number != key.number
            || (!expected.port.is_empty() && expected.port != key.port)
        {
            return false;
        }
    }

    let mut message = None;
    match &mut learn.press {
        None if on => {
            learn.press = Some(LearnPress {
                key: key.clone(),
                down: at,
                up: None,
            });
            message = Some("Đang giữ phím · hãy nhả để xác nhận");
        }
        Some(press) if &press.key == key && !on && press.up.is_none() => {
            press.up = Some(at);
            message = Some("Đang kiểm tra phản hồi từ Resolume…");
        }
        Some(press) if &press.key == key => {}
        _ => return false,
    }

    // On a known clip, this explicit test gesture is separate from the take.
    // An unbound cue still sends its MIDI press through address Learn.
    let known_clip = !learn.address.is_empty();
    if let Some(message) = message {
        let cue_id = learn.cue_id.clone();
        mode_message(g, &cue_id, message);
    }
    known_clip
}

pub(super) fn settle_mode_learn(g: &mut Inner, now: f64) -> bool {
    let Some(learn) = &g.mode_learn else {
        return false;
    };
    let Some(press) = &learn.press else {
        return false;
    };
    let Some(up) = press.up else { return false };
    let settings = g.project.midi.settings();
    if now < up + settings.post_release_window_secs()
        || g.learn.armed_cue() == Some(learn.cue_id.as_str())
    {
        return false;
    }
    let learn = g.mode_learn.take().unwrap();
    let press = learn.press.unwrap();
    let id = &learn.cue_id;
    if g.project.cue_locked(id) { return false; }
    let Some(cue) = g.project.cues.get(id) else {
        return false;
    };
    let address = cue.osc_address.clone();
    let Some(base) =
        clip_base(&address).filter(|_| learn.address.is_empty() || learn.address == address)
    else {
        mode_message(g, id, "Chưa xác nhận · không tìm thấy đúng clip OSC");
        return false;
    };
    let fps = f64::from(g.project.rate.nominal().max(1));
    let observation = PressObservation {
        base: base.into(),
        t_on: press.down,
        t_off: up,
        video_len_secs: cue.video_length_frames.map(|frames| frames as f64 / fps),
    };
    let style = g.live_styles.effective(base);
    let saved = clip_for_address(&g.resolume_map(false).clips, &address)
        .and_then(|clip| clip.trigger_style);
    let toggle = style.or(saved) == Some(TriggerStyle::Toggle);
    let result = press_classify::classify(&observation, &settings, &g.clip_states);
    let mode = match result.class {
        PressClass::Piano if toggle => CueMode::Trigger,
        PressClass::Piano => CueMode::Hold,
        PressClass::Trigger => CueMode::Trigger,
        PressClass::Unknown
            if toggle
                && result.reason == Some(UnknownReason::NotRunning)
                && g.clip_states
                    .last_value_between(
                        base,
                        press.down - settings.bind_pre_roll_secs(),
                        press.down,
                    )
                    .is_some_and(|status| status.value == 3)
                && g.clip_states.has_value_between(
                    base,
                    1,
                    press.down,
                    (press.down + 0.12).min(up),
                ) =>
        {
            CueMode::Trigger
        }
        PressClass::Unknown => {
            let why = match result.reason {
                Some(UnknownReason::ReplacedBySibling) => "clip khác đã thay thế clip này",
                Some(UnknownReason::LayerCleared) => "layer đã bị xóa",
                Some(UnknownReason::HeldToClipEnd) => "hãy thử giữ ngắn hơn độ dài clip",
                Some(UnknownReason::NotRunning) => "clip không báo đang chạy khi giữ phím",
                _ => "chưa nhận được trạng thái OSC của clip",
            };
            mode_message(g, id, format!("Chưa xác nhận · {why}"));
            return false;
        }
    };
    let manual = g.project.cues[id].mode_source == ModeSource::Manual;
    let expected_mode = if manual {
        Some(g.project.cues[id].default_mode)
    } else {
        style.map(TriggerStyle::cue_mode)
    };
    if let Some(expected) = expected_mode.filter(|expected| *expected != mode) {
        mode_message(
            g,
            id,
            format!(
                "Chưa xác nhận · cue là {}, lượt thử cho thấy {}",
                expected.label(),
                mode.label()
            ),
        );
        return false;
    }
    if !assign_key(&mut g.project, id, &address, press.key) {
        mode_message(g, id, "Chưa xác nhận · phím đã được gán cho cue khác");
        return false;
    }
    let cue = g.project.cues.get_mut(id).unwrap();
    if !manual {
        set_mode(cue, mode, ModeSource::MidiLearn);
    }
    g.project.revision = g.project.revision.wrapping_add(1);
    mode_message(
        g,
        id,
        format!("{} · đã xác nhận khi nhả phím", mode.label()),
    );
    true
}

const COMPOSITION_STYLE: &str = "/composition/cliptriggerstyle";
const STYLE_WAIT: f64 = 0.15;

#[derive(Default)]
pub(super) struct LiveStyles {
    /// The value None means the clip inherits the composition style.
    clips: std::collections::HashMap<String, Option<TriggerStyle>>,
    composition: Option<TriggerStyle>,
    requested_at: std::collections::HashMap<String, f64>,
    pending: Vec<PendingConnect>,
}

struct PendingConnect {
    cue: String,
    address: String,
    frame: u64,
    captured: Option<String>,
    deadline: f64,
}

impl LiveStyles {
    fn effective(&self, base: &str) -> Option<TriggerStyle> {
        match self.clips.get(base)? {
            Some(style) => Some(*style),
            None => self.composition,
        }
    }

    pub(super) fn is_poll_reply(&self, event: &showcore::osc_in::OscEvent, now: f64) -> bool {
        if !event.from.is_some_and(|from| from.ip().is_loopback()) {
            return false;
        }
        let pending = |sent: f64| now < sent + STYLE_WAIT;
        if event.address == COMPOSITION_STYLE {
            return self.requested_at.values().copied().any(pending);
        }
        event
            .address
            .strip_suffix("/triggerstyle")
            .and_then(|base| self.requested_at.get(base).copied())
            .is_some_and(pending)
    }

    // Arena replies to string "?" on its configured OSC output.
    fn request(
        &mut self,
        project: &Project,
        socket: &std::net::UdpSocket,
        base: &str,
        now: f64,
    ) -> bool {
        if let Some(previous) = self.requested_at.get(base) {
            if now < previous + STYLE_WAIT {
                return true;
            }
        }
        let mut targets = project
            .osc_outputs
            .iter()
            .filter(|out| out.enabled && matches!(out.host.as_str(), "127.0.0.1" | "localhost"));
        let Some(target) = targets.next() else {
            return false;
        };
        if targets.next().is_some() {
            return false;
        }
        let poll = |address: String| {
            let packet = rosc::OscPacket::Message(rosc::OscMessage {
                addr: address,
                args: vec![rosc::OscType::String("?".into())],
            });
            rosc::encoder::encode(&packet)
                .is_ok_and(|data| socket.send_to(&data, ("127.0.0.1", target.port)).is_ok())
        };
        if !poll(format!("{base}/triggerstyle")) {
            return false;
        }
        poll(COMPOSITION_STYLE.into());
        self.requested_at.insert(base.to_owned(), now);
        true
    }
}

fn style_value(value: &showcore::osc_in::OscArgValue) -> Option<Option<TriggerStyle>> {
    use showcore::osc_in::OscArgValue::*;
    match value {
        Int(0) | Float(0.0) => Some(None),
        Int(1) | Float(1.0) => Some(Some(TriggerStyle::Normal)),
        Int(2) | Float(2.0) => Some(Some(TriggerStyle::Piano)),
        Int(3) | Float(3.0) => Some(Some(TriggerStyle::Toggle)),
        Str(s) if s == "0" || s.eq_ignore_ascii_case("composition determined") => Some(None),
        Str(s) => TriggerStyle::parse(s).map(Some),
        _ => None,
    }
}

pub(super) fn receive_style(g: &mut Inner, event: &showcore::osc_in::OscEvent) -> bool {
    if !event.from.is_some_and(|from| from.ip().is_loopback()) {
        return false;
    }
    let address = event.address.trim();
    if address != COMPOSITION_STYLE && !address.ends_with("/triggerstyle") {
        return false;
    }
    let Some(style) = event.args.first().and_then(style_value) else {
        return false;
    };
    let base = if address == COMPOSITION_STYLE {
        if g.live_styles.composition == style {
            return false;
        }
        g.live_styles.composition = style;
        None
    } else if let Some(base) = address.strip_suffix("/triggerstyle") {
        if clip_base(&format!("{base}/connect")).is_none() {
            return false;
        }
        if g.live_styles.clips.insert(base.into(), style) == Some(style) {
            return false;
        }
        Some(base)
    } else {
        return false;
    };

    let mut changed = false;
    for cue in g.project.cues.values_mut() {
        if g.project.folders.iter().any(|f| f.edit_locked && cue.folder_id.as_ref() == Some(&f.id)) { continue; }
        let Some(cue_base) = clip_base(&cue.osc_address) else {
            continue;
        };
        if base.is_some_and(|base| base != cue_base)
            || cue.mode_source == ModeSource::Manual
            || (cue.folder_id.as_deref() != Some(g.project.active_folder_id.as_str())
                && !g.live_styles.pending.iter().any(|take| take.cue == cue.id))
        {
            continue;
        }
        if let Some(mode) = g
            .live_styles
            .effective(cue_base)
            .map(TriggerStyle::cue_mode)
        {
            changed |= set_live_mode(cue, mode);
        }
    }
    changed
}

fn set_live_mode(cue: &mut Cue, mode: CueMode) -> bool {
    if cue.mode_source == ModeSource::MidiLearn && cue.default_mode == mode {
        return false;
    }
    set_mode(cue, mode, ModeSource::ResolumeLive)
}

pub(super) fn poll_learn_clip(g: &mut Inner, socket: &std::net::UdpSocket, now: f64) {
    let Some(learn) = &mut g.mode_learn else {
        return;
    };
    if learn.polled {
        return;
    }
    if let Some(base) = clip_base(&learn.address) {
        g.live_styles.request(&g.project, socket, base, now);
    }
    learn.polled = true;
}

pub(super) fn command_cue(project: &mut Project, song: &str, ev: &OscEvent) -> Option<String> {
    if showcore::model::project::group_or_column_label(&ev.address).is_some()
        && !showcore::learn::is_event_press(ev)
    {
        return None;
    }
    project.cue_for_inbound_connect(song, &ev.address, None)
}

pub(super) fn queue_connect(
    g: &mut Inner,
    socket: &std::net::UdpSocket,
    cue: String,
    address: String,
    frame: u64,
    now: f64,
) {
    let captured = g.capture_echoes.take(&address, now);
    let wait = clip_base(&address)
        .is_some_and(|base| g.live_styles.request(&g.project, socket, base, now));
    g.live_styles.pending.push(PendingConnect {
        cue,
        address,
        frame,
        captured,
        deadline: now + if wait { STYLE_WAIT } else { 0.0 },
    });
}

pub(super) fn flush_connects(g: &mut Inner, now: f64, force: bool) -> bool {
    if !force && g.live_styles.pending.iter().all(|take| now < take.deadline) {
        return false;
    }
    let mut changed = false;
    for take in std::mem::take(&mut g.live_styles.pending) {
        if !force && now < take.deadline {
            g.live_styles.pending.push(take);
            continue;
        }
        if g.project
            .cues
            .get(&take.cue)
            .is_none_or(|cue| cue.osc_address != take.address)
        {
            continue;
        }
        if let Ok(id) = showcore::midi_record::record_connect_report(
            &mut g.project,
            &take.cue,
            take.frame,
            take.captured.as_deref(),
        ) {
            changed |= take.captured.as_deref() != Some(id.as_str());
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{initial_inner, PlaybackEngine};
    use std::fs;

    const ADDRESS: &str = "/composition/layers/3/clips/2/connect";
    const CONNECTED: &str = "/composition/layers/3/clips/2/connected";

    #[test]
    fn record_and_replay_group_and_column_commands() {
        use crate::OscSink;
        use std::net::UdpSocket;
        use std::sync::{Arc, Mutex};
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(std::time::Duration::from_secs(1))).unwrap();
        let port = receiver.local_addr().unwrap().port();
        let mut project = Project::new("Group test");
        project.osc_outputs[0].port = port;
        project.osc_outputs[0].enabled = true;
        let song = project.active_folder_id.clone();
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.engine.set_midi_recording(true);
        g.engine.enable_osc_destination("127.0.0.1", port);
        g.engine.set_mode(showcore::router::OutputMode::Live);
        let mut sink = OscSink::new(Arc::new(Mutex::new(Vec::new())));
        for (path, args, label) in [
            ("/composition/groups/2/disconnectlayers", vec![], "Group 2 · Ngắt group"),
            ("/composition/columns/2/connect", vec![OscArgValue::Int(1)], "Column 2"),
            ("/composition/groups/1/columns/3/connect", vec![OscArgValue::Float(1.0)], "Group 1 · Column 3"),
        ] {
            let mut ev = OscEvent { address: path.into(), args, at_secs: 1.0, from: None };
            let id = command_cue(&mut g.project, &song, &ev).unwrap();
            assert_eq!(g.project.cues[&id].name, label);
            ev.args = vec![OscArgValue::Int(0)];
            assert!(command_cue(&mut g.project, &song, &ev).is_none());
            queue_connect(&mut g, &sink.sock, id.clone(), path.into(), 27, 1.0);
            assert!(flush_connects(&mut g, 1.0, false));
            g.touch_performance();
            let blocks = g.project.instances_of_cue(&id);
            assert_eq!(blocks.len(), 1);
            assert!(blocks[0].recorded && blocks[0].mode == CueMode::Trigger);
            assert_eq!(blocks[0].start_frame, 27);
            assert_eq!(g.engine.send_cue_now(&id, Some(&blocks[0].id), &mut sink), 1);
            let mut buf = [0; 256];
            let n = receiver.recv(&mut buf).unwrap();
            assert_eq!(showcore::osc_in::decode(&buf[..n]).unwrap(), (path.into(), vec![OscArgValue::Int(1)]));
            assert!(g.engine.is_own_echo(path));
        }
    }

    #[test]
    fn effect_buttons_record_and_replay_the_original_osc_arguments() {
        use crate::OscSink;
        use showcore::model::cue::OscArg;
        use showcore::osc_in::encode;
        use std::net::UdpSocket;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let up = "/composition/layers/20/clips/2/video/effects/hswipepro/effect/up";
        let layer = "/composition/layers/4/video/effects/cubetiles/effect/randomize";
        let layer_metadata = "/composition/selectedlayer/video/effects/cubetiles/effect/randomize";
        let choice = "/composition/layers/4/video/effects/cubetiles/effect/arrangement";
        let plain_event = "/composition/layers/4/video/effects/custompatch/effect/fire";
        let color = "/composition/layers/4/video/effects/custompatch/effect/color";
        let relative = "/composition/selectedclip/video/effects/hswipepro/effect/up";
        let files = tempfile::tempdir().unwrap();
        let shortcuts = files.path().join("Shortcuts/MIDI");
        fs::create_dir_all(&shortcuts).unwrap();
        fs::write(shortcuts.join("Existing.xml"), format!(r#"
            <Shortcuts>
                <Shortcut paramNodeName="ParamEvent"><ShortcutPath name="InputPath" path="{layer_metadata}"/></Shortcut>
                <Shortcut paramNodeName="ParamChoice"><ShortcutPath name="InputPath" path="{choice}"/></Shortcut>
            </Shortcuts>"#)).unwrap();

        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut project = Project::new("Effect recording");
        project.osc_outputs[0].port = receiver.local_addr().unwrap().port();
        project.osc_outputs[0].enabled = true;
        let song = project.active_folder_id.clone();
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.effect_buttons = showcore::resolume_shortcuts::EffectButtons::load(Some(files.path()));
        g.engine.start_osc_listener("127.0.0.1", 0).unwrap();
        let destination = g.engine.osc_listener_status().unwrap().bind_addr.unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let send = |g: &mut Inner, frame, address, args: &[OscArgValue]| {
            g.engine.set_playhead(&song, frame);
            sender.send_to(&encode(address, args), destination).unwrap();
            let deadline = Instant::now() + Duration::from_secs(1);
            loop {
                let events = g.engine.pump_osc_events(1);
                if !events.is_empty() {
                    let now = g.now_secs();
                    return record_effect_buttons(g, &events, now);
                }
                assert!(Instant::now() < deadline, "OSC datagram did not reach the listener");
                std::thread::sleep(Duration::from_millis(1));
            }
        };

        assert!(!send(&mut g, 10, up, &[OscArgValue::Int(1)]));
        g.engine.set_midi_recording(true);
        assert!(send(&mut g, 10, up, &[OscArgValue::Int(1)]));
        assert!(!send(&mut g, 11, relative, &[OscArgValue::Int(1)]));
        assert!(!send(&mut g, 12, up, &[OscArgValue::Int(0)]));
        assert!(!send(&mut g, 15, choice, &[OscArgValue::Int(1)]));
        assert!(!send(&mut g, 15, plain_event, &[OscArgValue::Int(1)]));
        assert!(!send(&mut g, 15, color, &[OscArgValue::Unsupported]));
        assert!(send(&mut g, 16, up, &[OscArgValue::Int(2)]));
        assert!(send(&mut g, 20, layer, &[OscArgValue::Bool(true)]));
        assert_eq!(g.project.cues.len(), 2);
        let cue_id = g.project.cue_for_address_in(&song, up).unwrap().id.clone();
        let blocks = g.project.instances_of_cue(&cue_id);
        assert_eq!(blocks.len(), 2);
        assert_eq!((blocks[0].start_frame, blocks[0].duration_frames), (10, 6));
        assert!(blocks.iter().all(|block| block.recorded && block.mode == CueMode::Trigger
            && block.track.starts_with('r')));
        assert_eq!(blocks[0].args, [OscArg::Int(1)]);
        assert_eq!(blocks[1].args, [OscArg::Int(2)]);
        let block_id = blocks[1].id.clone();

        g.engine.enable_osc_destination("127.0.0.1", receiver.local_addr().unwrap().port());
        g.engine.set_mode(showcore::router::OutputMode::Live);
        let mut sink = OscSink::new(Arc::new(Mutex::new(Vec::new())));
        assert_eq!(g.engine.send_cue_now(&cue_id, Some(&block_id), &mut sink), 1);
        let mut bytes = [0; 256];
        let n = receiver.recv(&mut bytes).unwrap();
        assert_eq!(showcore::osc_in::decode(&bytes[..n]).unwrap(), (up.into(), vec![OscArgValue::Int(2)]));
        assert!(!send(&mut g, 17, up, &[OscArgValue::Int(2)]), "output echo must not make a third block");
        assert_eq!(g.project.instances.len(), 3);
        assert!(send(&mut g, 23, plain_event, &[]));
        let cue = g.project.cue_for_address_in(&song, plain_event).unwrap();
        assert!(g.project.instances_of_cue(&cue.id)[0].args.is_empty());
    }

    #[test]
    fn an_effect_press_already_executed_in_resolume_replays_only_on_the_next_pass() {
        use showcore::engine::NullSink;
        use showcore::time::Rate;

        let mut project = Project::new("Recording during a show");
        project.rate = Rate::new(1, 1);
        project.osc_outputs[0].enabled = true;
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.engine.enable_osc_destination("127.0.0.1", 7001);
        g.engine.set_mode(showcore::router::OutputMode::Live);
        g.engine.set_midi_recording(true);
        g.engine.play_selected_song();
        let address = "/composition/layers/20/video/effects/hswipepro/effect/up";
        let event = OscEvent { address: address.into(), args: vec![OscArgValue::Int(1)], at_secs: 0.0, from: None };
        assert!(record_effect_buttons(&mut g, &[event], 0.0));
        assert_eq!(g.project.instances.len(), 1);
        assert!(g.engine.tick(&mut NullSink).is_empty());
        g.engine.pause_playing();
        g.engine.set_midi_recording(false);
        g.engine.seek(0);
        let replay = g.engine.tick(&mut NullSink);
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].osc_address, address);
        assert_eq!(replay[0].args, [OscArg::Int(1)]);
    }

    #[test]
    fn one_cc_sweep_records_once_despite_early_and_lagging_arena_feedback() {
        use showcore::midi_in::MidiInEvent;
        let address = "/composition/layers/2/video/opacity";
        let mut project = Project::new("CC7");
        let song = project.active_folder_id.clone();
        let mut cc = MidiInEvent {
            port: "APC40 mkII".into(), channel: 1, kind: MidiControlKind::ControlChange,
            number: 7, value: 2, on: true, at_secs: 0.0,
        };
        let id = project.cue_for_inbound_opacity(&song, address, 0).unwrap();
        project.cues.get_mut(&id).unwrap().midi_key = Some(cc.key());
        project.set_cue_osc_address(&id, address).unwrap();
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.engine.set_midi_default_frames(30);
        g.engine.set_midi_recording(true);
        let packet = |value| OscEvent {
            address: address.into(), args: vec![OscArgValue::Float(value)], at_secs: 0.0, from: None,
        };
        assert!(!record_opacity_events(&mut g, &[packet(0.008)], 0.0));
        for (index, sample) in [2, 6, 8, 11, 16, 19, 22, 25, 29, 34, 37, 40].into_iter().enumerate() {
            let frame = 413 + index as u64;
            cc.value = sample;
            g.engine.set_playhead(&song, frame);
            for gesture in g.engine.record_midi_event(&cc, frame) {
                showcore::midi_record::apply(&mut g.project, &song, &gesture).unwrap();
            }
            let echo = packet(f32::from(sample - 2) / 127.0);
            assert!(!record_opacity_events(&mut g, &[echo], 0.01 + index as f64 / 30.0));
        }
        assert_eq!(g.project.instances.len(), 1);
        let block = g.project.instances.values().next().unwrap();
        assert_eq!(block.envelope.len(), 12);
        assert_eq!(block.envelope.last().unwrap().value_milli, 314);
        let mut other = packet(0.5);
        other.address = "/composition/layers/3/video/opacity".into();
        assert!(record_opacity_events(&mut g, &[other], 0.5));
        for gesture in g.engine.tick_midi_recorder(460) {
            showcore::midi_record::apply(&mut g.project, &song, &gesture).unwrap();
        }
        g.engine.set_playhead(&song, 470);
        assert!(!record_opacity_events(&mut g, &[packet(0.72)], 2.0));
        g.engine.set_playhead(&song, 472);
        assert!(record_opacity_events(&mut g, &[], 2.05));
        assert_eq!(g.project.instances_of_cue(&id).len(), 2);
        assert_eq!(g.project.instances_of_cue(&id)[1].start_frame, 470);
    }

    #[test]
    fn osc_opacity_datagrams_record_float_keyframes_only_during_rec() {
        use showcore::model::instance::EnvPoint;
        use showcore::osc_in::{encode, OscArgValue};
        use std::net::UdpSocket;
        use std::time::{Duration, Instant};

        let mut project = Project::new("Opacity test");
        project.osc_outputs[0].enabled = true;
        let song = project.active_folder_id.clone();
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.engine.start_osc_listener("127.0.0.1", 0).unwrap();
        let destination = g.engine.osc_listener_status().unwrap().bind_addr.unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let opacity = "/composition/layers/2/video/opacity";
        let send = |g: &mut Inner, frame, address, value, now| {
            g.engine.set_playhead(&song, frame);
            sender.send_to(&encode(address, &[OscArgValue::Float(value)]), destination).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            let event = loop {
                if let Some(event) = g.engine.pump_osc_events(1).pop() { break event; }
                assert!(Instant::now() < deadline, "OSC datagram did not reach the listener");
                std::thread::sleep(Duration::from_millis(1));
            };
            record_opacity_events(g, &[event], now)
        };

        assert!(!send(&mut g, 20, opacity, 0.42, 0.0));
        assert!(g.project.cues.is_empty());
        g.engine.set_midi_recording(true);
        assert!(send(&mut g, 20, opacity, 0.0, 0.1));
        assert!(send(&mut g, 24, opacity, 0.413, 0.2));
        assert!(send(&mut g, 24, opacity, 0.417, 0.21));
        assert!(!send(&mut g, 24, "/composition/selectedlayer/video/opacity", 0.9, 0.22));
        assert!(!send(&mut g, 25, opacity, f32::NAN, 0.24));
        assert!(send(&mut g, 28, opacity, 1.0, 0.4));
        assert!(send(&mut g, 90, opacity, 0.623, 2.0));

        let cue = g.project.cue_for_address_in(&song, opacity).unwrap();
        assert_eq!(cue.default_mode, CueMode::Float);
        assert!(cue.midi_key.is_none());
        assert_eq!(g.project.cues.len(), 1);
        assert_eq!(g.project.instances.len(), 2);
        let blocks = g.project.instances_of_cue(&cue.id);
        let first = blocks[0];
        assert_eq!((first.start_frame, first.duration_frames, first.mode), (20, 9, CueMode::Float));
        assert!(first.recorded && first.track.starts_with('r'));
        assert_eq!(first.envelope, [EnvPoint::clamped(0, 0), EnvPoint::clamped(4, 417), EnvPoint::clamped(8, 1000)]);
        assert_eq!(blocks[1].envelope, [EnvPoint::clamped(0, 623)]);
        assert!(g.dirty);
        let timeline = super::super::instance_dtos(&g);
        let values: Vec<_> = timeline[0].envelope.iter().map(|point| (point.at, point.value_milli)).collect();
        assert_eq!(values, [(0, 0), (4, 417), (8, 1000)]);

        g.engine.set_midi_recording(false);
        assert!(!send(&mut g, 91, opacity, 0.9, 2.1));
        g.engine.play_selected_song();
        g.engine.pause_playing();
        g.engine.seek(24);
        g.engine.set_mode(showcore::router::OutputMode::Live);
        g.engine.enable_osc_destination("127.0.0.1", 7001);
        let values = g.engine.tick(&mut showcore::engine::NullSink);
        assert!(values.iter().any(|emission| emission.osc_address == opacity
            && emission.args == [showcore::model::cue::OscArg::Float(0.417)]));
    }

    #[test]
    fn intro_replay_skips_clip_timeline_but_keeps_manual_opacity() {
        let mut project = Project::new("Intro");
        project.folders[0].osc_in_enabled = true;
        project.folders[0].auto_trigger = true;
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        let mut map = showcore::resolume_map::CompositionMap::default();
        map.clips = showcore::resolume_map::parse_avc(r#"<Composition><Deck>
            <Clip layerIndex="13" columnIndex="0"><VideoTrack><Params>
                <ParamRange name="Opacity"><PhaseSourceTimeline/></ParamRange>
            </Params></VideoTrack></Clip>
            <Clip layerIndex="13" columnIndex="1"><VideoTrack><Params>
                <ParamRange name="Opacity"><PhaseSourceStatic/></ParamRange>
                <ParamRange name="Speed"><PhaseSourceTimeline/></ParamRange>
            </Params></VideoTrack></Clip>
        </Deck></Composition>"#).unwrap();
        g.resolume = Some((std::time::Instant::now(), map));
        g.engine.set_midi_recording(true);
        let packet = |scope: &str, value| OscEvent {
            address: format!("/composition/layers/{scope}/video/opacity"),
            args: vec![OscArgValue::Float(value)], at_secs: 0.0, from: None,
        };
        for i in 0..180 {
            let event = packet("14/clips/1", i as f32 / 180.0);
            assert!(!record_opacity_events(&mut g, &[event], i as f64 / 30.0));
        }
        assert!(g.project.instances.is_empty());
        assert!(record_opacity_events(&mut g, &[packet("14/clips/2", 0.4)], 6.0));
        assert!(record_opacity_events(&mut g, &[packet("14", 0.7)], 6.1));
        assert_eq!(g.project.instances.len(), 2);
    }

    #[test]
    fn osc_opacity_ignores_echoes_but_records_a_new_value_at_the_same_address() {
        use showcore::engine::NullSink;
        use showcore::osc_in::{OscArgValue, OscEvent};

        let mut project = Project::new("Opacity feedback test");
        project.osc_outputs[0].enabled = true;
        project.folders[0].osc_in_enabled = true;
        project.folders[0].auto_trigger = true;
        let song = project.active_folder_id.clone();
        let address = "/composition/layers/2/clips/3/video/opacity";
        let cue = project.cue_for_inbound_opacity(&song, address, 350).unwrap();
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        let event = |value| OscEvent {
            address: address.into(), args: vec![OscArgValue::Float(value)], at_secs: 0.0, from: None,
        };
        assert_eq!(g.engine.apply_osc_events(&[event(0.35)]), 0, "a recorded cue cannot trigger itself");
        g.engine.set_midi_recording(true);
        g.engine.set_mode(showcore::router::OutputMode::Live);
        g.engine.enable_osc_destination("127.0.0.1", 7001);
        assert_eq!(g.engine.send_cue_now(&cue, None, &mut NullSink), 1);
        assert!(!record_opacity_events(&mut g, &[event(0.35)], 0.01));
        assert!(record_opacity_events(&mut g, &[event(0.427)], 0.02));
        assert_eq!(g.project.instances.len(), 1);
        assert_eq!(g.project.instances_of_cue(&cue)[0].envelope[0].value_milli, 427);
    }

    fn fixture(style: u8) -> (tempfile::TempDir, Inner, String) {
        let files = tempfile::tempdir().unwrap();
        let compositions = files.path().join("Compositions");
        let shortcuts = files.path().join("Shortcuts");
        fs::create_dir(&compositions).unwrap();
        fs::create_dir_all(shortcuts.join("MIDI")).unwrap();
        fs::write(
            compositions.join("Show.avc"),
            format!(
                r#"
            <Composition currentDeckIndex="1">
                <Params><Param name="MidiShortcutPreset" value="Old"/></Params>
                <Deck deckIndex="0"><Clip layerIndex="2" columnIndex="1">
                    <Params><Param name="Name" value="Other"/>
                            <ParamChoice name="Clip Trigger Style" value="1"/></Params>
                </Clip></Deck>
                <Deck deckIndex="1"><Clip layerIndex="2" columnIndex="1">
                    <Params><Param name="Name" value="Current"/>
                            <ParamChoice name="Clip Trigger Style" value="{style}"/></Params>
                    <Transport><DurationSource defaultDuration="7.0s"/></Transport>
                </Clip></Deck>
            </Composition>"#
            ),
        )
        .unwrap();
        fs::write(
            shortcuts.join("activePresets.xml"),
            r#"<ShortcutPresetManager MidiShortcutPreset="Current"/>"#,
        )
        .unwrap();
        for (name, number) in [("Old", 40u32), ("Current", 16)] {
            let raw = number * 256 + 0x90;
            fs::write(
                shortcuts.join("MIDI").join(format!("{name}.xml")),
                format!(
                    r#"
                <MidiShortcutPreset name="{name}">
                    <Shortcut inputDeviceName="Controller">
                        <ShortcutPath name="InputPath" path="{ADDRESS}"/>
                        <RawInputMessage key="{raw}" value="127"/>
                    </Shortcut>
                </MidiShortcutPreset>"#
                ),
            )
            .unwrap();
        }

        let project = Project::new("Fixture");
        let engine = PlaybackEngine::new(project.clone(), 0);
        let mut g = initial_inner(project, engine);
        let map = showcore::resolume_map::load(Some(&compositions));
        g.resolume = Some((std::time::Instant::now(), map));
        let song = g.project.active_folder_id.clone();
        let cue_id = g
            .project
            .cue_for_inbound_connect(&song, ADDRESS, None)
            .unwrap();
        (files, g, cue_id)
    }

    #[test]
    fn saved_toggle_replaces_an_old_piano_guess_with_trigger() {
        let (_files, mut g, id) = fixture(3);
        let cue = g.project.cues.get_mut(&id).unwrap();
        cue.default_mode = CueMode::Hold;
        cue.mode_source = ModeSource::State;
        fill_saved_clip(&mut g, &id, ADDRESS);
        assert_eq!(g.project.cues[&id].default_mode, CueMode::Trigger);
        assert_eq!(g.project.cues[&id].mode_source, ModeSource::Resolume);
    }

    #[test]
    fn osc_capture_uses_live_toggle_or_piano_over_a_stale_file() {
        use showcore::osc_in::{OscArgValue, OscEvent};
        use std::net::UdpSocket;

        for (saved, live, expected) in [(2, 3, CueMode::Trigger), (1, 2, CueMode::Hold)] {
            let (_files, mut g, id) = fixture(saved);
            fill_saved_clip(&mut g, &id, ADDRESS);
            assert_ne!(g.project.cues[&id].default_mode, expected);
            let arena = UdpSocket::bind("127.0.0.1:0").unwrap();
            arena
                .set_read_timeout(Some(std::time::Duration::from_millis(250)))
                .unwrap();
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            g.project.osc_outputs[0].enabled = true;
            g.project.osc_outputs[0].port = arena.local_addr().unwrap().port();
            queue_connect(&mut g, &socket, id.clone(), ADDRESS.into(), 27, 1.0);
            assert!(!flush_connects(&mut g, 1.01, false));
            let style_address = "/composition/layers/3/clips/2/triggerstyle";
            let mut bytes = [0; 512];
            let (size, _) = arena.recv_from(&mut bytes).unwrap();
            let (_, packet) = rosc::decoder::decode_udp(&bytes[..size]).unwrap();
            assert_eq!(
                packet,
                rosc::OscPacket::Message(rosc::OscMessage {
                    addr: style_address.into(),
                    args: vec![rosc::OscType::String("?".into())],
                })
            );

            let reply = OscEvent {
                address: style_address.into(),
                args: vec![OscArgValue::Int(live)],
                at_secs: 1.02,
                from: Some(arena.local_addr().unwrap()),
            };
            assert!(receive_style(&mut g, &reply));
            assert!(flush_connects(&mut g, 1.2, false));
            let cue = &g.project.cues[&id];
            assert_eq!(
                (cue.default_mode, cue.mode_source),
                (expected, ModeSource::ResolumeLive)
            );
            assert!(g.project.instances.values().any(|block| {
                block.cue_id == id && block.mode == expected && block.start_frame == 27
            }));
        }
    }

    #[test]
    fn osc_capture_gets_piano_and_the_note_from_the_current_deck_and_preset() {
        let (_files, mut g, id) = fixture(2);
        assert!(fill_saved_clip(&mut g, &id, ADDRESS));
        let cue = &g.project.cues[&id];
        assert_eq!(cue.clip_name.as_deref(), Some("Current"));
        assert_eq!(cue.default_mode, CueMode::Hold);
        assert_eq!(cue.mode_source, ModeSource::Resolume);
        let key = cue.midi_key.clone().unwrap();
        assert_eq!(
            key,
            MidiControlKey::new("Controller", 1, MidiControlKind::Note, 16)
        );
        assert_eq!(g.project.midi_osc_address(&key), Some(ADDRESS));

        let block =
            showcore::midi_record::record_connect_report(&mut g.project, &id, 10, None).unwrap();
        assert_eq!(g.project.instances[&block].mode, CueMode::Hold);
    }

    #[test]
    fn one_matching_hold_and_release_confirms_piano_and_future_recordings_use_the_hold() {
        use showcore::record::{Gesture, GesturePhase};

        let (_files, mut g, id) = fixture(2);
        fill_saved_clip(&mut g, &id, ADDRESS);
        let key = g.project.cues[&id].midi_key.clone().unwrap();
        start_mode_learn(&mut g, &id, ADDRESS.into(), Some(key.clone()));
        let other_key = MidiControlKey::new("Other controller", 1, MidiControlKind::Note, 16);
        assert!(!feed_mode_learn(&mut g, &other_key, true, 1.0));
        assert!(feed_mode_learn(&mut g, &key, true, 1.0));
        g.clip_states.push_connected(CONNECTED, 3, 1.02);
        assert!(!settle_mode_learn(&mut g, 1.55));
        assert!(feed_mode_learn(&mut g, &key, false, 1.6));
        g.clip_states.push_connected(CONNECTED, 1, 1.62);
        assert!(!settle_mode_learn(&mut g, 1.8));
        assert!(settle_mode_learn(&mut g, 2.0));
        assert_eq!(g.project.cues[&id].mode_source, ModeSource::MidiLearn);
        assert!(g
            .mode_learn_status
            .as_ref()
            .unwrap()
            .message
            .starts_with("Piano"));
        assert!(g.mode_learn.is_none());

        let song = g.project.active_folder_id.clone();
        let mut press = Gesture {
            key,
            channel: 1,
            kind: MidiControlKind::Note,
            phase: GesturePhase::Press,
            start_frame: 30,
            duration_frames: 30,
            value_start: 100,
            value_end: 0,
        };
        let block = showcore::midi_record::apply(&mut g.project, &song, &press)
            .unwrap()
            .unwrap();
        press.phase = GesturePhase::Release;
        press.duration_frames = 18;
        showcore::midi_record::apply(&mut g.project, &song, &press).unwrap();
        assert_eq!(g.project.instances[&block].mode, CueMode::Hold);
        assert_eq!(g.project.instances[&block].duration_frames, 18);
    }

    #[test]
    fn one_release_can_correct_a_stale_file_and_rejects_missing_feedback() {
        for (style, state, confirms) in [(1, Some(3), true), (2, Some(3), true), (1, None, false)] {
            let (_files, mut g, id) = fixture(style);
            fill_saved_clip(&mut g, &id, ADDRESS);
            let key = g.project.cues[&id].midi_key.clone().unwrap();
            start_mode_learn(&mut g, &id, ADDRESS.into(), Some(key.clone()));
            feed_mode_learn(&mut g, &key, true, 1.0);
            if let Some(state) = state {
                g.clip_states.push_connected(CONNECTED, state, 1.02);
            }
            feed_mode_learn(&mut g, &key, false, 1.6);
            assert_eq!(settle_mode_learn(&mut g, 2.0), confirms);
            assert_eq!(
                g.project.cues[&id].mode_source,
                if confirms {
                    ModeSource::MidiLearn
                } else {
                    ModeSource::Resolume
                }
            );
            assert!(g.mode_learn.is_none());
            let message = &g.mode_learn_status.as_ref().unwrap().message;
            assert!(message.starts_with(if confirms {
                "Trigger"
            } else {
                "Chưa xác nhận"
            }));
        }
    }
}
