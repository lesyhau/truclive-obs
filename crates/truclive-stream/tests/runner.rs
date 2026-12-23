//! End-to-end tests of the reader thread against a real named file mapping written in real time by the test
//! writer. Every test uses a mapping name of its own, never Truc Live's.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use truclive_stream::clock::qpc_ns;
use truclive_stream::layout::*;
use truclive_stream::mapping::{current_pid, Mapping, OpenError};
use truclive_stream::reader::{frames_to_ns, Chunk};
use truclive_stream::runner::{live_threads, Config, Level, Runner, Sink};
use truclive_stream::testing::{click, ramp, unique_name, TestWriter};

/// The tests run one at a time: they are real-time, and one counts the process's reader threads.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

const RATE: u32 = 48_000;
const CH: u32 = 2;
const CAP: u32 = DEFAULT_CAPACITY;

#[derive(Debug, Clone)]
struct Got {
    first: u64,
    frames: u32,
    channels: u32,
    ts: u64,
    epoch: u64,
    rate: u32,
    received: i64,
    samples: Vec<f32>,
}

#[derive(Clone, Default)]
struct Collected {
    chunks: Arc<Mutex<Vec<Got>>>,
    logs: Arc<Mutex<Vec<String>>>,
}

impl Collected {
    fn chunks(&self) -> Vec<Got> {
        self.chunks.lock().unwrap().clone()
    }
    fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().clone()
    }
}

struct TestSink(Collected);

impl Sink for TestSink {
    fn audio(&mut self, c: &Chunk<'_>) {
        self.0.chunks.lock().unwrap().push(Got {
            first: c.first_frame,
            frames: c.frames,
            channels: c.channels,
            ts: c.timestamp_ns,
            epoch: c.epoch,
            rate: c.rate,
            received: qpc_ns(),
            samples: c.samples.to_vec(),
        });
    }
    fn log(&mut self, level: Level, args: std::fmt::Arguments<'_>) {
        self.0.logs.lock().unwrap().push(format!("{level:?}: {args}"));
    }
}

fn start(name: &str) -> (Runner, Collected) {
    let got = Collected::default();
    let config = Config { name: name.to_string(), ..Config::default() };
    let runner = Runner::start(config, Box::new(TestSink(got.clone()))).expect("start");
    (runner, got)
}

fn create(name: &str) -> Mapping {
    let (m, existed) = Mapping::create(name, mapping_size(CAP, CH).unwrap()).expect("create mapping");
    assert!(!existed, "test mapping name already in use");
    m
}

/// Writes frames as they fall due (frame `f` at `t0 + f / rate`, plus `delay`) for `ms` milliseconds.
fn stream(w: &mut TestWriter<'_>, delay: i64, ms: u64, f: &dyn Fn(u64, u32) -> f32) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        let now = qpc_ns() + delay;
        let due = ((now - w.t0).max(0) as u128 * w.rate as u128 / 1_000_000_000) as u64;
        if due > w.written() {
            w.write_with(due - w.written(), f);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn assert_frames(chunks: &[Got], f: &dyn Fn(u64, u32) -> f32) {
    for g in chunks {
        for i in 0..g.frames as u64 {
            for c in 0..g.channels {
                let v = g.samples[(i * g.channels as u64 + c as u64) as usize];
                assert_eq!(v, f(g.first + i, c), "frame {} channel {}", g.first + i, c);
            }
        }
    }
}

fn assert_contiguous(chunks: &[Got]) {
    for pair in chunks.windows(2) {
        assert_eq!(pair[1].first, pair[0].first + pair[0].frames as u64, "gap or overlap after frame {}", pair[0].first);
    }
}

fn assert_stamped(chunks: &[Got], w: &TestWriter<'_>) {
    for g in chunks {
        let d = g.ts as i64 - w.due(g.first);
        assert!(d.abs() <= 1, "chunk at frame {} is {} ns off its due time", g.first, d);
    }
}

#[test]
fn waits_for_the_mapping_then_hands_out_every_frame_on_time() {
    let _serial = serial();
    let name = unique_name("rt");
    let (mut runner, got) = start(&name);
    std::thread::sleep(Duration::from_millis(300));
    assert!(got.chunks().is_empty());
    assert!(got.logs().iter().any(|l| l.contains("waiting for Truc Live")), "{:?}", got.logs());

    let m = create(&name);
    let created = qpc_ns();
    let mut w = TestWriter::init(m.shared(), RATE, CH, CAP, 1, current_pid(), created);
    w.set_state(WRITER_STATE_WRITING);
    stream(&mut w, 0, 1600, &ramp);

    let chunks = got.chunks();
    assert!(!chunks.is_empty(), "nothing received; logs {:?}", got.logs());
    // It retries every second: found within one retry interval of the mapping appearing.
    let latency = chunks[0].received - created;
    assert!(latency < 1_150_000_000, "first frames {} ms after the mapping appeared", latency / 1_000_000);
    assert_contiguous(&chunks);
    assert_frames(&chunks, &ramp);
    assert_stamped(&chunks, &w);
    assert!(chunks.iter().all(|g| g.rate == RATE && g.channels == CH && g.epoch == 1 && g.frames as usize <= 1024));
    // Everything published up to the last poll arrived: the tail is within a few polls of the writer.
    let last = chunks.last().unwrap();
    let end = last.first + last.frames as u64;
    assert!(w.written() - end < RATE as u64 / 20, "reader {} frames behind", w.written() - end);
    // The first read started target (40 ms) behind written, or at frame 0.
    let first_written = chunks[0].first + 1920;
    assert!(chunks[0].first == 0 || chunks.iter().take_while(|g| g.first < first_written).map(|g| g.frames as u64).sum::<u64>() == 1920);

    // reader_ns: fresh, and moving.
    let r1 = m.shared().reader_ns();
    assert!((qpc_ns() - r1).abs() < 50_000_000, "reader_ns {} ms old", (qpc_ns() - r1) / 1_000_000);
    std::thread::sleep(Duration::from_millis(30));
    assert!(m.shared().reader_ns() > r1, "reader_ns not updated");

    runner.stop();
    let after = m.shared().reader_ns();
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(m.shared().reader_ns(), after, "reader_ns still written after stop");
    println!(
        "{} chunks, {} frames, first after {} ms; logs: {:?}",
        chunks.len(),
        chunks.iter().map(|g| g.frames as u64).sum::<u64>(),
        latency / 1_000_000,
        got.logs()
    );
}

#[test]
fn clicks_keep_their_place_on_a_delayed_stream() {
    let _serial = serial();
    // The stream runs 250 ms behind the headphones; a click every 100 ms must carry its due time.
    let name = unique_name("clicks");
    let m = create(&name);
    let delay = 250_000_000;
    let t0 = qpc_ns() + delay;
    let mut w = TestWriter::init(m.shared(), RATE, CH, CAP, 3, current_pid(), t0);
    w.set_state(WRITER_STATE_WRITING);
    let (mut runner, got) = start(&name);
    let every = RATE as u64 / 10;
    stream(&mut w, delay, 1200, &|f, _| click(f, every));
    runner.stop();

    let chunks = got.chunks();
    assert_contiguous(&chunks);
    let mut clicks = 0;
    for g in &chunks {
        for i in 0..g.frames as u64 {
            let frame = g.first + i;
            let v = g.samples[(i * CH as u64) as usize];
            assert_eq!(v, click(frame, every), "frame {frame}");
            if v == 1.0 {
                let at = g.ts as i64 + frames_to_ns(i, RATE);
                let due = t0 + frames_to_ns(frame, RATE);
                assert!((at - due).abs() <= 2, "click at frame {frame} lands {} ns off", at - due);
                // And it is on air a stream delay after it was written: in the future when received.
                assert!(at > g.received, "click stamped in the past on a delayed stream");
                clicks += 1;
            }
        }
    }
    assert!(clicks >= 10, "only {clicks} clicks");
}

#[test]
fn stopping_and_restarting_the_writer() {
    let _serial = serial();
    let name = unique_name("states");
    let m = create(&name);
    let mut w = TestWriter::init(m.shared(), RATE, CH, CAP, 1, current_pid(), qpc_ns());
    let (mut runner, got) = start(&name);

    // writer_state 0 even though frames are published: nothing out.
    stream(&mut w, 0, 200, &ramp);
    assert!(got.chunks().is_empty());
    w.set_state(WRITER_STATE_WRITING);
    stream(&mut w, 0, 300, &ramp);
    let on = got.chunks().len();
    assert!(on > 0);

    w.set_state(WRITER_STATE_STOPPED);
    std::thread::sleep(Duration::from_millis(20));
    let stopped_at = got.chunks().len();
    stream(&mut w, 0, 300, &ramp);
    assert_eq!(got.chunks().len(), stopped_at, "frames out while stopped");

    // Back on, same epoch: starts again 40 ms behind, not with the stopped backlog.
    w.set_state(WRITER_STATE_WRITING);
    stream(&mut w, 0, 200, &ramp);
    let chunks = got.chunks();
    let resumed = &chunks[stopped_at..];
    assert!(!resumed.is_empty());
    assert!(resumed[0].first > chunks[stopped_at - 1].first + 10_000, "resumed with the backlog");

    // A new epoch, at 44.1 kHz.
    w.new_epoch(2, 44_100, qpc_ns());
    stream(&mut w, 0, 300, &ramp);
    runner.stop();
    let chunks = got.chunks();
    let epoch2: Vec<Got> = chunks.iter().filter(|g| g.epoch == 2).cloned().collect();
    assert!(!epoch2.is_empty());
    assert!(epoch2.iter().all(|g| g.rate == 44_100));
    assert_contiguous(&epoch2);
    assert_frames(&epoch2, &ramp);
    assert_stamped(&epoch2, &w);
    assert!(got.logs().iter().any(|l| l.contains("stopped streaming")), "{:?}", got.logs());
    assert!(got.logs().iter().any(|l| l.contains("restarted its stream")), "{:?}", got.logs());
}

#[test]
fn a_writer_process_that_exits_is_noticed_and_the_mapping_released() {
    let _serial = serial();
    let name = unique_name("gone");
    // A stand-in writer process that lives about two seconds.
    let mut child = std::process::Command::new("cmd")
        .args(["/c", "ping -n 3 127.0.0.1 >nul"])
        .spawn()
        .expect("spawn cmd");
    let m = create(&name);
    let mut w = TestWriter::init(m.shared(), RATE, CH, CAP, 1, child.id(), qpc_ns());
    w.set_state(WRITER_STATE_WRITING);
    let (mut runner, got) = start(&name);
    stream(&mut w, 0, 300, &ramp);
    assert!(!got.chunks().is_empty(), "nothing received; logs {:?}", got.logs());

    child.kill().ok();
    child.wait().unwrap();
    let exited = qpc_ns();
    // Keep publishing, as if the frames were still coming: none may come out.
    stream(&mut w, 0, 100, &ramp);
    let late: Vec<Got> = got.chunks().into_iter().filter(|g| g.received > exited + 20_000_000).collect();
    assert!(late.is_empty(), "{} chunks after the writer exited", late.len());
    assert!(got.logs().iter().any(|l| l.contains("Truc Live closed")), "{:?}", got.logs());

    // The reader closed its handle: with ours gone too, the section no longer exists.
    drop(m);
    assert_eq!(Mapping::open(&name).err(), Some(OpenError::NotFound), "reader still holds the mapping");
    runner.stop();
}

#[test]
fn stop_is_prompt_even_while_waiting_to_retry() {
    let _serial = serial();
    let before = live_threads();
    let (mut runner, _got) = start(&unique_name("stop"));
    std::thread::sleep(Duration::from_millis(100)); // now inside the one-second retry wait
    assert_eq!(live_threads(), before + 1);
    let t = Instant::now();
    runner.stop();
    assert!(t.elapsed() < Duration::from_millis(100), "stop took {:?}", t.elapsed());
    assert_eq!(live_threads(), before);
}
