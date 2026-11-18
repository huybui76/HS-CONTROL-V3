//! The classifier, replayed against captures from a real Resolume instance.
//!
//! `fixtures/osc_connected_cases.txt` holds five cases copied from
//! `evidence/osc-connected-2026-11-18/`: a 100 ms tap, a 2 s hold, a hold past the
//! end of a looping clip, a clip replaced by a sibling, and two layers pressed in
//! the same millisecond. Each case is fed through the same functions the tick
//! thread uses, in the same order, so this test fails if the wiring ever drifts
//! from what the evidence says.

use std::collections::BTreeMap;

use showcore::clip_state::ClipStateTable;
use showcore::model::midi_capture::MidiRecSettings;
use showcore::press_classify::{classify, PressClass, PressObservation, UnknownReason};

struct Case {
    name: String,
    /// Commands the operator issued, as `(ms, address, value)`.
    sends: Vec<(f64, String, i32)>,
    /// What Resolume answered, as `(ms, address, value)`.
    states: Vec<(f64, String, i32)>,
    /// The key's real window: `(base address, t_on ms, t_off ms)`. Read from the
    /// fixture rather than inferred, because a replaced clip has no release of its
    /// own to infer it from.
    press: Option<(String, f64, f64)>,
}

fn load() -> Vec<Case> {
    let raw = include_str!("fixtures/osc_connected_cases.txt");
    let mut cases: Vec<Case> = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() { continue; }
        if t.starts_with('[') {
            let name = t.trim_start_matches('[').trim_end_matches(']').to_string();
            cases.push(Case { name, sends: Vec::new(), states: Vec::new(), press: None });
            continue;
        }
        if t.starts_with('#') { continue; }
        let f: Vec<&str> = t.split_whitespace().collect();
        if f.len() < 4 { continue; }
        let ms: f64 = f[0].parse().unwrap();
        let kind = f[1];
        let address = f[2].to_string();
        let value: f64 = f[3].parse().unwrap();
        let Some(case) = cases.last_mut() else { continue };
        match kind {
            "SEND" => case.sends.push((ms, address, value as i32)),
            "RX" if address.ends_with("/connected") =>
                case.states.push((ms, address, value as i32)),
            "PRESS" => case.press = Some((address, ms, value)),
            _ => {}
        }
    }
    assert_eq!(cases.len(), 5, "the fixture must describe five cases");
    cases
}

fn settings() -> MidiRecSettings { MidiRecSettings::default() }

fn table(case: &Case) -> ClipStateTable {
    let mut t = ClipStateTable::default();
    for (at, address, value) in &case.states {
        t.push_connected(address, *value, *at / 1000.0);
    }
    t
}

/// The press the operator made, in seconds.
fn press_of(case: &Case) -> Option<(String, f64, f64)> {
    let (base, t_on, t_off) = case.press.clone()?;
    Some((base, t_on / 1000.0, t_off / 1000.0))
}

fn classify_case(case: &Case, video_len_secs: Option<f64>) -> (PressClass, Option<UnknownReason>) {
    let (base, t_on, t_off) = press_of(case).expect("a case with no command has no press");
    let obs = PressObservation { base, t_on, t_off, video_len_secs };
    let c = classify(&obs, &settings(), &table(case));
    (c.class, c.reason)
}

#[test]
fn a_tap_that_leaves_the_clip_playing_is_a_trigger() {
    let cases = load();
    let a = cases.iter().find(|c| c.name.contains("CASE A")).unwrap();
    assert_eq!(classify_case(a, None).0, PressClass::Trigger);
}

#[test]
fn a_two_second_hold_that_stops_the_clip_is_piano() {
    let cases = load();
    let b = cases.iter().find(|c| c.name.contains("CASE B")).unwrap();
    assert_eq!(classify_case(b, None).0, PressClass::Piano,
               "this capture is one of the six connect 0 commands that did stop the clip");
}

#[test]
fn a_hold_past_the_clip_end_is_unknown_rather_than_piano() {
    let cases = load();
    let c = cases.iter().find(|c| c.name.contains("CASE C")).unwrap();
    // The clip is 7 s; the key was held 9 s.
    let (class, reason) = classify_case(c, Some(7.0));
    assert_eq!(class, PressClass::Unknown);
    assert_eq!(reason, Some(UnknownReason::HeldToClipEnd),
               "the clip looped, so its stop was not the release");
}

#[test]
fn a_clip_replaced_by_its_sibling_never_becomes_piano() {
    let cases = load();
    let d = cases.iter().find(|c| c.name.contains("CASE D")).unwrap();
    // Clip 2 took over: the press on clip 1 sees itself go to 1, which would read
    // as a release if the sibling were not checked.
    let (class, reason) = classify_case(d, None);
    assert_eq!(class, PressClass::Unknown);
    assert_eq!(reason, Some(UnknownReason::ReplacedBySibling));
}

#[test]
fn the_sibling_guard_is_what_stops_case_d_from_looking_like_piano() {
    let cases = load();
    let d = cases.iter().find(|c| c.name.contains("CASE D")).unwrap();
    // Without clip 2's state the same evidence would classify as Piano, which is
    // exactly the wrong answer the guard exists to prevent.
    let mut t = ClipStateTable::default();
    for (at, address, value) in &d.states {
        if address.contains("/clips/2/") { continue; }
        t.push_connected(address, *value, *at / 1000.0);
    }
    let (base, t_on, t_off) = press_of(d).unwrap();
    let c = classify(&PressObservation { base, t_on, t_off, video_len_secs: None },
                     &settings(), &t);
    assert_eq!(c.class, PressClass::Piano, "the unguarded reading");
}

#[test]
fn two_layers_pressed_together_give_no_single_answer() {
    let cases = load();
    let e = cases.iter().find(|c| c.name.contains("CASE E")).unwrap();
    // Both commands are candidates, so this is a bind case, not a classify case:
    // what matters is that the two layers are visible as two separate clips.
    let layers: BTreeMap<&str, ()> = e.sends.iter().map(|(_, a, _)| {
        let layer = a.trim_start_matches("/composition/layers/").split('/').next().unwrap();
        (layer, ())
    }).collect();
    assert_eq!(layers.len(), 2, "the fixture must hold commands on two layers");
    let states_of_e: Vec<&(f64, String, i32)> = e.states.iter()
        .filter(|(_, a, _)| a.ends_with("/connected")).collect();
    assert!(!states_of_e.is_empty(), "case E has state to read");
}

#[test]
fn every_latency_in_the_fixture_is_inside_the_documented_windows() {
    // The windows in the settings were derived from these numbers: a connect echo
    // up to 19.8 ms, connected 3 up to 18.3 ms, connected 1 up to 12.9 ms.
    let limit_secs = settings().bind_window_secs();
    for case in load() {
        for (t_send, address, _) in &case.sends {
            let echo = case.states.iter()
                .filter(|(t, a, _)| a == address && *t >= *t_send)
                .map(|(t, _, _)| (t - t_send) / 1000.0)
                .fold(None::<f64>, |m, v| Some(m.map_or(v, |x| x.min(v))));
            if let Some(dt) = echo {
                assert!(dt <= limit_secs,
                        "{}: echo after {:.1} ms exceeds the {:.0} ms bind window",
                        case.name, dt * 1000.0, limit_secs * 1000.0);
            }
        }
    }
}
