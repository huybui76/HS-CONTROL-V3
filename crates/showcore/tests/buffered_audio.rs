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
