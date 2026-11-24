use super::Inner;
use showcore::model::cue::{Cue, CueMode, ModeSource};
use showcore::model::{LengthSource, MidiControlKey, MidiControlKind, Project};
use showcore::press_classify::{self, PressClass, PressObservation, UnknownReason};
use showcore::resolume_map::{clip_for_address, ResolumeClip, TriggerStyle};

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
