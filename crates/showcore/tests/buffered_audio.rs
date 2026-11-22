use showcore::audio::ring::{pcm_ring, Block, Epoch};

fn tag(epoch: u64, start: u64) -> Block {
    Block {
        epoch,
        start,
        channels: 2,
        sample_rate: 48_000,
    }
}

#[test]
fn partial_reads_never_play_an_old_epoch() {
    let epoch = Epoch::default();
    let (mut writer, mut reader) = pcm_ring(4, 8);
    assert!(writer.push(tag(epoch.current(), 0), &[1.0; 8]));
    let mut first = [0.0; 2];
    assert_eq!(reader.read_at(tag(epoch.current(), 0), &mut first), 0);
    assert_eq!(first, [1.0; 2]);
    let current = epoch.advance();
    assert!(writer.push(tag(current, 1), &[0.5; 4]));
    let mut next = [9.0; 6];
    assert_eq!(reader.read_at(tag(current, 1), &mut next), 1);
    assert_eq!(next, [0.5, 0.5, 0.5, 0.5, 0.0, 0.0]);
}

#[test]
fn late_or_wrong_format_pcm_is_discarded_and_future_pcm_waits() {
    let (mut writer, mut reader) = pcm_ring(4, 8);
    assert!(writer.push(
        Block {
            sample_rate: 44_100,
            ..tag(1, 0)
        },
        &[1.0; 4]
    ));
    assert!(writer.push(tag(1, 0), &[1.0; 4]));
    assert!(writer.push(tag(1, 4), &[0.5; 4]));
    let mut output = [42.0; 8];
    assert_eq!(reader.read_at(tag(1, 3), &mut output), 2);
    assert_eq!(output, [0.0, 0.0, 0.5, 0.5, 0.5, 0.5, 0.0, 0.0]);
}

#[test]
fn spsc_preserves_order_without_overwriting_unconsumed_slots() {
    let (mut writer, mut reader) = pcm_ring(4, 4);
    assert!(writer.push(tag(1, 0), &[0.0; 4]));
    assert!(writer.push(tag(1, 2), &[1.0; 4]));
    assert!(writer.push(tag(1, 4), &[2.0; 4]));
    assert!(writer.push(tag(1, 6), &[3.0; 4]));
    assert!(!writer.push(tag(1, 8), &[4.0; 4]));
    let producer = std::thread::spawn(move || {
        for n in 4..2000 {
            while !writer.push(tag(1, n * 2), &[n as f32; 4]) {
                std::thread::yield_now();
            }
        }
    });
    for n in 0..2000 {
        while reader.is_empty() {
            std::thread::yield_now();
        }
        let mut block = [0.0; 4];
        assert_eq!(reader.read_at(tag(1, n * 2), &mut block), 0);
        assert_eq!(block, [n as f32; 4]);
    }
    producer.join().unwrap();
}

#[test]
fn switches_the_existing_timeline_kernel_at_each_device_rate() {
    use showcore::audio::{
        mixer::{Mixer, Voice},
        resample::Quality,
        source::{SilentSource, SourceFormat},
    };
    use showcore::time::Rate;
    let mut mixer = Mixer::new(Rate::FPS_30);
    mixer.set_device_rate(48_000, Quality::Balanced);
    let mut voice = Voice::new(
        "resident",
        Box::new(SilentSource::new(
            SourceFormat {
                sample_rate: 44_100,
                channels: 1,
            },
            300_000,
        )),
        0,
    );
    voice.duration_frames = 90;
    mixer.add_voice(voice);
    let mut output = [0.0; 128];
    mixer.render_at(30.0, &mut output, 1, 48_000);
    for device_rate in [96_000, 44_100, 48_000] {
        mixer.set_device_rate(device_rate, Quality::Balanced);
        let voice = &mixer.voices()[0];
        if device_rate == 44_100 {
            assert!(voice.resamplers.is_empty());
        } else {
            assert!((voice.resamplers[0].step() - 44_100.0 / f64::from(device_rate)).abs() < 1e-12);
        }
        mixer.render_at(30.0, &mut output, 1, device_rate);
        assert!(
            (mixer.voices()[0].src_cursor - (44_100.0 + 128.0 * 44_100.0 / f64::from(device_rate)))
                .abs()
                < 1e-6
        );
    }
}

#[test]
fn buffered_sink_recovers_from_a_gap_and_rejects_pre_seek_pcm() {
    use showcore::{
        audio::{
            bridge::AudioBridge,
            buffered::{buffered_output, ClockPosition},
            AudioSink,
        },
        time::Rate,
    };
    use std::time::Instant;

    let epoch = Epoch::default();
    let bridge = AudioBridge::new();
    let (mut ahead, mut sink) = buffered_output(bridge.clone(), epoch.clone(), 2);
    let mut output = [0.0; 128];
    sink.render(&mut output, 2, 48_000);
    bridge.set_running(true);
    let clock = ClockPosition {
        frame: 25.0,
        rate: Rate::FPS_25,
        playing: false,
        trim_ppm: 0,
        published_at: Instant::now(),
    };
    assert!(
        ahead.produce(epoch.current(), clock, |position, format, reset, pcm| {
            assert_eq!(position, 25.0);
            assert_eq!(format.frames, 64);
            assert!(reset);
            pcm.fill(1.0);
        })
    );

    // A shorter callback must leave the remainder of the block in this epoch.
    let current = epoch.current();
    sink.render(&mut output[..64], 2, 48_000);
    assert_eq!(epoch.current(), current);
    assert_eq!(&output[..2], &[1.0 / 32.0; 2]);
    assert_eq!(&output[62..64], &[1.0; 2]);
    sink.render(&mut output[..64], 2, 48_000);
    assert_eq!(&output[..64], &[1.0; 64]);

    // An underrun fades down from the last audible sample, then to silence.
    sink.render(&mut output, 2, 48_000);
    assert_eq!(&output[..2], &[31.0 / 32.0; 2]);
    assert_eq!(&output[62..], &[0.0; 66]);
    assert_eq!(bridge.buffered_missing_frames(), 64);

    assert!(ahead.produce(current, clock, |_, _, _, pcm| pcm.fill(1.0)));
    epoch.advance();
    let after_seek = ClockPosition {
        frame: 250.0,
        ..clock
    };
    assert!(
        ahead.produce(epoch.current(), after_seek, |position, _, reset, pcm| {
            assert_eq!(position, 250.0);
            assert!(reset);
            pcm.fill(-1.0);
        })
    );
    sink.render(&mut output, 2, 48_000);
    assert!(output.iter().all(|&sample| sample < 0.0));
    assert_eq!(&output[126..], &[-1.0; 2]);

    // The callback detects the new device format and rejects any 48 kHz PCM.
    assert!(ahead.produce(epoch.current(), clock, |_, _, _, pcm| pcm.fill(1.0)));
    sink.render(&mut output, 2, 96_000);
    assert_eq!(output, [0.0; 128]);
    assert!(
        ahead.produce(epoch.current(), clock, |_, format, reset, pcm| {
            assert_eq!(format.sample_rate, 96_000);
            assert!(reset);
            pcm.fill(0.25);
        })
    );
    sink.render(&mut output, 2, 96_000);
    assert_eq!(&output[126..], &[0.25; 2]);
    assert_eq!(bridge.buffered_underruns(), 2);
}
