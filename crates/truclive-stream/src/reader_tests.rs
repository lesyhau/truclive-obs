//! Unit tests of the reader over a heap-backed view and the test writer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::layout::*;
use crate::reader::*;
use crate::shared::Shared;
use crate::testing::*;

const RATE: u32 = 48_000;
const CH: u32 = 2;
const CAP: u32 = DEFAULT_CAPACITY;
const PID: u32 = 4242;
const T0: i64 = 1_000_000_000_000; // 1000 s of uptime

#[derive(Debug, Clone)]
struct Got {
    first: u64,
    frames: u32,
    channels: u32,
    rate: u32,
    ts: u64,
    epoch: u64,
    samples: Vec<f32>,
}

fn poll_with(r: &mut Reader, s: &Shared, alive: bool, out: &mut Vec<Got>) -> Status {
    let mut buf = vec![0f32; CHUNK_FRAMES * MAX_CHANNELS as usize];
    let mut probe = FakeProbe(alive);
    r.poll(s, &mut probe, &mut buf, &mut |c: &Chunk<'_>| {
        assert_eq!(c.samples.len(), c.frames as usize * c.channels as usize);
        out.push(Got {
            first: c.first_frame,
            frames: c.frames,
            channels: c.channels,
            rate: c.rate,
            ts: c.timestamp_ns,
            epoch: c.epoch,
            samples: c.samples.to_vec(),
        })
    })
}

fn poll(r: &mut Reader, s: &Shared, out: &mut Vec<Got>) -> Status {
    poll_with(r, s, true, out)
}

/// The chunks are exactly frames `from..to` of the ramp, in order, contiguous.
fn assert_ramp(got: &[Got], from: u64, to: u64) {
    let mut next = from;
    for g in got {
        assert_eq!(g.first, next, "chunks not contiguous");
        for i in 0..g.frames as u64 {
            for c in 0..g.channels {
                let v = g.samples[(i * g.channels as u64 + c as u64) as usize];
                assert_eq!(v, ramp(g.first + i, c), "frame {} channel {}", g.first + i, c);
            }
        }
        next += g.frames as u64;
    }
    assert_eq!(next, to, "frames delivered up to {next}, expected {to}");
}

/// Every chunk is stamped with the due time of its first frame, to the nanosecond.
fn assert_stamps(got: &[Got], w: &TestWriter<'_>) {
    for g in got {
        let due = w.due(g.first);
        let d = g.ts as i64 - due;
        assert!(d.abs() <= 1, "chunk at frame {} stamped {} but due {} ({} ns off)", g.first, g.ts, due, d);
    }
}

fn streaming(frames: u64, resync: Option<Resync>) -> Status {
    Status::Streaming { frames, resync }
}

#[test]
fn layout_matches_the_spec() {
    assert_eq!((OFF_MAGIC, OFF_VERSION, OFF_RATE, OFF_CHANNELS, OFF_CAPACITY, OFF_SEQ), (0, 4, 8, 12, 16, 20));
    assert_eq!((OFF_WRITTEN, OFF_TIME_NS, OFF_EPOCH), (24, 32, 40));
    assert_eq!((OFF_WRITER_PID, OFF_WRITER_STATE, OFF_READER_NS, OFF_RESERVED), (48, 52, 56, 64));
    assert_eq!(mapping_size(32768, 2), Some(4096 + 32768 * 2 * 4));
    assert_eq!(frame_offset(0, 32768, 2), 4096);
    assert_eq!(frame_offset(32768 + 3, 32768, 2), 4096 + 3 * 8);
    assert_eq!(target_frames(48_000), 1920);
    assert_eq!(max_lag(48_000, 32768), Some(32768 - 4800));
}

#[test]
fn starts_target_behind_then_hands_out_every_new_frame() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 7, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(4800, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1920, Some(Resync::Start)));
    assert_ramp(&got, 4800 - 1920, 4800);
    assert_stamps(&got, &w);
    assert!(got.iter().all(|g| g.rate == RATE && g.channels == CH && g.epoch == 7));

    for block in 0..20 {
        got.clear();
        w.write_with(480, ramp);
        assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(480, None), "block {block}");
        assert_ramp(&got, 4800 + block * 480, 4800 + (block + 1) * 480);
        assert_stamps(&got, &w);
    }
    // Nothing new: nothing out.
    got.clear();
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(0, None));
    assert!(got.is_empty());
}

#[test]
fn starts_at_frame_zero_when_less_than_target_was_written() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(300, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(300, Some(Resync::Start)));
    assert_ramp(&got, 0, 300);
    assert_eq!(got[0].ts as i64, T0, "frame 0 is due at t0");
}

#[test]
fn hands_out_in_chunks_of_at_most_1024_frames_with_consistent_stamps() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(100, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    got.clear();
    w.write_with(3000, ramp);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(3000, None));
    assert_eq!(got.iter().map(|g| g.frames).collect::<Vec<_>>(), vec![1024, 1024, 952]);
    assert_ramp(&got, 100, 3100);
    assert_stamps(&got, &w);
    // 1024 frames at 48 kHz apart, to the nanosecond.
    let d = got[1].ts - got[0].ts;
    assert!((d as i64 - frames_to_ns(1024, RATE)).abs() <= 1);
}

#[test]
fn stamps_follow_time_ns_when_the_stream_is_delayed() {
    // The stream lags the headphones by 1.5 s: time_ns is in the future, and the stamps with it.
    let h = HeapShared::for_ring(CAP, CH);
    let delay = 1_500_000_000;
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0 + delay);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(4800, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    assert_stamps(&got, &w);
    assert_eq!(got[0].ts as i64, T0 + delay + frames_to_ns(4800 - 1920, RATE));
}

#[test]
fn outputs_nothing_while_stopped_and_restarts_fresh_after() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    // writer_state 0 from the start.
    w.write_with(4800, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    assert_eq!(poll(&mut r, h.shared(), &mut got), Status::Stopped);
    assert!(got.is_empty());

    w.set_state(WRITER_STATE_WRITING);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1920, Some(Resync::Start)));
    got.clear();

    w.set_state(WRITER_STATE_STOPPED);
    w.write_with(9600, ramp); // even if frames keep coming
    assert_eq!(poll(&mut r, h.shared(), &mut got), Status::Stopped);
    assert!(got.is_empty());

    // Back on: no backlog from the stopped time, just the target.
    w.set_state(WRITER_STATE_WRITING);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1920, Some(Resync::Start)));
    assert_ramp(&got, 14400 - 1920, 14400);
}

#[test]
fn outputs_nothing_when_the_writer_process_is_gone() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(4800, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    assert_eq!(poll_with(&mut r, h.shared(), false, &mut got), Status::WriterGone);
    assert!(got.is_empty());
    // Also when it died holding the seqlock odd.
    w.hold_odd();
    assert_eq!(poll_with(&mut r, h.shared(), false, &mut got), Status::WriterGone);
    assert!(got.is_empty());
}

#[test]
fn odd_seq_means_retry_later_without_losing_the_position() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(4800, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    got.clear();

    w.write_with(480, ramp);
    w.hold_odd();
    assert_eq!(poll(&mut r, h.shared(), &mut got), Status::Busy);
    assert!(got.is_empty());
    assert_eq!(r.position(), Some(4800));
    w.release_odd();
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(480, None));
    assert_ramp(&got, 4800, 5280);
}

#[test]
fn a_new_epoch_starts_again_from_the_newest_frames() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(20_000, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    got.clear();

    // The writer starts anew at 44.1 kHz, 10 s later; 2205 frames in.
    let t1 = T0 + 10_000_000_000;
    w.new_epoch(2, 44_100, t1);
    w.write_with(2205, ramp);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1764, Some(Resync::Epoch)));
    assert_ramp(&got, 2205 - 1764, 2205);
    assert_stamps(&got, &w);
    assert!(got.iter().all(|g| g.rate == 44_100 && g.epoch == 2));
}

#[test]
fn a_new_epoch_with_fewer_frames_than_target_starts_at_zero() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(20_000, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    got.clear();
    w.new_epoch(9, RATE, T0 + 5_000_000_000);
    w.write_with(128, ramp);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(128, Some(Resync::Epoch)));
    assert_ramp(&got, 0, 128);
    assert_eq!(got[0].ts as i64, T0 + 5_000_000_000);
}

#[test]
fn falling_more_than_capacity_minus_a_tenth_second_behind_restarts() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(4800, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    got.clear();

    let lag = max_lag(RATE, CAP).unwrap();
    // Exactly the limit: still read through, frame by frame.
    w.write_with(lag, ramp);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(lag, None));
    assert_ramp(&got, 4800, 4800 + lag);
    got.clear();

    // One more than the limit: restart at written - target.
    w.write_with(lag + 1, ramp);
    let end = 4800 + 2 * lag + 1;
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1920, Some(Resync::Behind { lag: lag + 1 })));
    assert_ramp(&got, end - 1920, end);
    assert_stamps(&got, &w);
}

#[test]
fn wraps_around_the_ring_many_times() {
    // A small ring (4096 frames at 8 kHz: max lag 3296) so the test laps it often.
    let cap = 4096;
    let rate = 8000;
    let h = HeapShared::for_ring(cap, CH);
    let mut w = TestWriter::init(h.shared(), rate, CH, cap, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    let mut r = Reader::new();
    let mut got = vec![];
    w.write_with(1000, ramp);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(320, Some(Resync::Start)));
    let start = 1000 - 320;
    // Odd block sizes so the wrap point falls everywhere in a block.
    let sizes = [1, 7, 333, 1024, 1500, 3000, 3296, 17, 2047, 2049];
    for i in 0..200 {
        w.write_with(sizes[i % sizes.len()], ramp);
        let s = poll(&mut r, h.shared(), &mut got);
        assert!(matches!(s, Status::Streaming { resync: None, .. }), "poll {i}: {s:?}");
    }
    assert_ramp(&got, start, w.written());
    assert_stamps(&got, &w);
    assert!(w.written() > 50 * cap as u64);
}

#[test]
fn written_going_back_without_a_new_epoch_restarts() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(10_000, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    got.clear();
    w.force_written(5000);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1920, Some(Resync::Backwards)));
    assert_eq!(got[0].first, 5000 - 1920);
}

#[test]
fn a_format_or_writer_change_without_a_new_epoch_restarts() {
    let h = HeapShared::for_ring(CAP, CH);
    let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(10_000, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    poll(&mut r, h.shared(), &mut got);
    h.shared().set_rate(44_100);
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1764, Some(Resync::Format)));
    h.shared().set_writer_pid(PID + 1);
    assert!(matches!(poll(&mut r, h.shared(), &mut got), Status::Streaming { resync: Some(Resync::Writer), .. }));
}

#[test]
fn unusable_headers_output_nothing() {
    fn check(setup: impl Fn(&Shared), expect: Problem, len: Option<usize>) {
        let h = match len {
            Some(l) => HeapShared::new(l),
            None => HeapShared::for_ring(CAP, CH),
        };
        if h.shared().len() >= HEADER_SIZE {
            let mut w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
            w.set_state(WRITER_STATE_WRITING);
            if h.shared().len() >= mapping_size(CAP, CH).unwrap() {
                w.write_with(4800, ramp);
            } else {
                w.publish(4800);
            }
            setup(h.shared());
        }
        let mut r = Reader::new();
        let mut got = vec![];
        assert_eq!(poll(&mut r, h.shared(), &mut got), Status::Invalid(expect));
        assert!(got.is_empty());
    }
    let fmt = |rate, channels, capacity| Problem::Format { rate, channels, capacity };
    check(|_| {}, Problem::NoHeader, Some(1024));
    check(|s| s.set_magic(*b"TLIX"), Problem::Magic, None);
    check(|s| s.set_magic([0; 4]), Problem::Magic, None);
    check(|s| s.set_version(2), Problem::Version(2), None);
    check(|s| s.set_channels(3), fmt(RATE, 3, CAP), None);
    check(|s| s.set_channels(0), fmt(RATE, 0, CAP), None);
    check(|s| s.set_capacity(30000), fmt(RATE, CH, 30000), None);
    check(|s| s.set_rate(0), fmt(0, CH, CAP), None);
    // 8192 frames cannot hold 0.1 s plus the target at 96 kHz.
    check(|s| { s.set_rate(96_000); s.set_capacity(8192) }, fmt(96_000, CH, 8192), None);
    check(|s| s.set_capacity(65536), Problem::TooSmall { need: mapping_size(65536, CH).unwrap(), have: mapping_size(CAP, CH).unwrap() }, None);
    check(|_| {}, Problem::TooSmall { need: mapping_size(CAP, CH).unwrap(), have: 8192 }, Some(8192));
    check(|s| s.set_writer_pid(0), Problem::NoWriter, None);
}

#[test]
fn mono_is_read_as_one_channel() {
    let h = HeapShared::for_ring(CAP, 1);
    let mut w = TestWriter::init(h.shared(), RATE, 1, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    w.write_with(2000, ramp);
    let mut r = Reader::new();
    let mut got = vec![];
    assert_eq!(poll(&mut r, h.shared(), &mut got), streaming(1920, Some(Resync::Start)));
    assert_ramp(&got, 80, 2000);
    assert!(got.iter().all(|g| g.channels == 1));
}

#[test]
fn reader_ns_is_the_readers_field() {
    let h = HeapShared::for_ring(CAP, CH);
    let w = TestWriter::init(h.shared(), RATE, CH, CAP, 1, PID, T0);
    w.set_state(WRITER_STATE_WRITING);
    assert_eq!(h.shared().reader_ns(), 0);
    h.shared().set_reader_ns(123_456);
    assert_eq!(h.shared().reader_ns(), 123_456);
    // The writer's fields are untouched by it.
    assert_eq!(h.shared().writer_state(), WRITER_STATE_WRITING);
    assert_eq!(h.shared().epoch(Ordering::Relaxed), 1);
}

/// A writer on another thread publishing as fast as it can, `time_ns` a function of `written`: every
/// snapshot the reader takes must pair them correctly (a torn read would not).
#[test]
fn seqlock_snapshots_are_never_torn() {
    let h = Arc::new(HeapShared::for_ring(CAP, CH));
    let done = Arc::new(AtomicBool::new(false));
    let h2 = h.clone();
    let done2 = done.clone();
    let writer = std::thread::spawn(move || {
        let mut w = TestWriter::init(h2.shared(), RATE, CH, CAP, 1, PID, T0);
        w.set_state(WRITER_STATE_WRITING);
        let mut n = 0u64;
        while !done2.load(Ordering::Relaxed) {
            w.publish(1 + (n % 7));
            n += 1;
            // A real writer publishes every few milliseconds; leave the reader a moment between updates.
            for _ in 0..64 {
                std::hint::spin_loop();
            }
        }
        n
    });
    while h.shared().magic() != MAGIC {
        std::hint::spin_loop();
    }
    let mut seen = 0u64;
    let mut busy = 0u64;
    let mut last = 0u64;
    for _ in 0..2_000_000 {
        match read_snapshot(h.shared()) {
            Some(s) => {
                assert_eq!(s.time_ns, T0 + frames_to_ns(s.written, RATE), "torn snapshot at written {}", s.written);
                assert!(s.written >= last, "written went back");
                last = s.written;
                seen += 1;
            }
            None => busy += 1,
        }
    }
    done.store(true, Ordering::Relaxed);
    let publishes = writer.join().unwrap();
    println!("{seen} consistent snapshots, {busy} polls busy, {publishes} publishes");
    assert!(publishes > 1000, "writer barely ran ({publishes} publishes)");
    assert!(seen > 100_000, "only {seen} snapshots ({busy} busy)");
}

/// A writer lapping the ring in blocks well under a tenth of a second while the reader stalls: between
/// polls (so it falls behind) and inside the sink (so the writer overwrites frames of the next chunk while
/// they are being copied). The reader must restart every time and never hand out an overwritten frame.
#[test]
fn overwritten_frames_are_never_handed_out() {
    let cap = 4096;
    let rate = 8000; // max lag 3296, writer blocks of 256
    let h = Arc::new(HeapShared::for_ring(cap, CH));
    let done = Arc::new(AtomicBool::new(false));
    let h2 = h.clone();
    let done2 = done.clone();
    let writer = std::thread::spawn(move || {
        let mut w = TestWriter::init(h2.shared(), rate, CH, cap, 1, PID, T0);
        w.set_state(WRITER_STATE_WRITING);
        let mut block = vec![0f32; 256 * CH as usize];
        while !done2.load(Ordering::Relaxed) {
            let first = w.written();
            for i in 0..256u64 {
                for c in 0..CH {
                    block[(i * CH as u64 + c as u64) as usize] = ramp(first + i, c);
                }
            }
            w.write(&block);
        }
    });
    let s = h.shared();
    while s.magic() != MAGIC || s.writer_state() != WRITER_STATE_WRITING {
        std::thread::yield_now();
    }
    let wait_for = |frames: u64| {
        while s.written(Ordering::Acquire) < frames {
            std::thread::yield_now();
        }
    };
    let mut r = Reader::new();
    let mut buf = vec![0f32; CHUNK_FRAMES * MAX_CHANNELS as usize];
    let mut probe = FakeProbe(true);
    let (mut checked, mut behind, mut overrun, mut chunks) = (0u64, 0u64, 0u64, 0u64);
    let mut bad = None;
    for i in 0..3000u64 {
        let stall_in_sink = i % 3 == 0;
        let status = r.poll(s, &mut probe, &mut buf, &mut |c: &Chunk<'_>| {
            for f in 0..c.frames as u64 {
                for ch in 0..c.channels {
                    let v = c.samples[(f * c.channels as u64 + ch as u64) as usize];
                    if v != ramp(c.first_frame + f, ch) && bad.is_none() {
                        bad = Some((c.first_frame + f, ch, v));
                    }
                }
            }
            checked += c.frames as u64;
            chunks += 1;
            if stall_in_sink {
                // Let the writer reach well past the next chunk's slots.
                wait_for(c.first_frame + c.frames as u64 + cap as u64 + 512);
            }
        });
        match status {
            Status::Streaming { resync: Some(Resync::Behind { .. }), .. } => behind += 1,
            Status::Streaming { resync: Some(Resync::Overrun), .. } => overrun += 1,
            _ => {}
        }
        // Stall between polls: 1 to 16 writer blocks, past the max lag from 13 blocks on.
        let now = s.written(Ordering::Acquire);
        wait_for(now + 256 * (1 + i % 16));
    }
    done.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    println!("{checked} frames in {chunks} chunks checked; restarts: {behind} behind, {overrun} overrun");
    assert_eq!(bad, None, "an overwritten frame was handed out");
    assert!(checked > 100_000, "only {checked} frames checked");
    assert!(behind > 100, "the reader rarely fell behind ({behind})");
    assert!(overrun > 100, "the writer rarely overran a copy ({overrun})");
}
