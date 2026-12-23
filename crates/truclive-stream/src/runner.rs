//! The reader thread: opens the mapping (retrying every second while it is absent), polls it every few
//! milliseconds, hands the frames to a [`Sink`] and writes `reader_ns`. Allocates only when it starts (and in
//! whatever the sink's `log` does).

use core::fmt;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::clock::qpc_ns;
use crate::layout::MAPPING_NAME;
use crate::mapping::{Mapping, OpenError, WinProcessProbe};
use crate::reader::{Chunk, Problem, Reader, Resync, Status, CHUNK_FRAMES, MAX_CHANNELS};
use crate::sys;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Info,
    Debug,
}

/// Where the frames and log lines go. Called on the reader thread only.
pub trait Sink: Send {
    fn audio(&mut self, chunk: &Chunk<'_>);
    fn log(&mut self, level: Level, args: fmt::Arguments<'_>);
}

#[derive(Debug, Clone)]
pub struct Config {
    /// The mapping's name; [`MAPPING_NAME`] but in tests.
    pub name: String,
    /// Time between reads while connected.
    pub poll: Duration,
    /// Time between attempts to open the mapping while it does not exist.
    pub retry: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Config { name: MAPPING_NAME.to_string(), poll: Duration::from_millis(5), retry: Duration::from_secs(1) }
    }
}

static LIVE_THREADS: AtomicUsize = AtomicUsize::new(0);

/// Reader threads still running, across every [`Runner`] in the process.
pub fn live_threads() -> usize {
    LIVE_THREADS.load(Ordering::Acquire)
}

struct Event(sys::HANDLE);
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> io::Result<Event> {
        // Manual reset, initially clear.
        let h = unsafe { sys::CreateEventW(core::ptr::null(), 1, 0, core::ptr::null()) };
        if h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Event(h))
        }
    }
    fn set(&self) {
        unsafe { sys::SetEvent(self.0) };
    }
    fn is_set(&self) -> bool {
        unsafe { sys::WaitForSingleObject(self.0, 0) == sys::WAIT_OBJECT_0 }
    }
    /// Waits up to `d`; true when the event is set.
    fn wait(&self, d: Duration) -> bool {
        let ms = d.as_millis().min(u32::MAX as u128 - 1) as u32;
        unsafe { sys::WaitForSingleObject(self.0, ms) == sys::WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe { sys::CloseHandle(self.0) };
    }
}

/// A high-resolution waitable timer, so a 5 ms poll is 5 ms and not a 15.6 ms scheduler tick.
struct Timer(sys::HANDLE);

impl Timer {
    fn new() -> Option<Timer> {
        let mut h = unsafe {
            sys::CreateWaitableTimerExW(
                core::ptr::null(),
                core::ptr::null(),
                sys::CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                sys::TIMER_ALL_ACCESS,
            )
        };
        if h.is_null() {
            // Windows 10 before 1803: an ordinary timer.
            h = unsafe { sys::CreateWaitableTimerExW(core::ptr::null(), core::ptr::null(), 0, sys::TIMER_ALL_ACCESS) };
        }
        (!h.is_null()).then_some(Timer(h))
    }

    /// Waits `d` or until `stop` is set; true when `stop` is set.
    fn wait(&self, stop: &Event, d: Duration) -> bool {
        let due: i64 = -((d.as_nanos() / 100).max(1) as i64); // relative, 100 ns units
        let ok = unsafe { sys::SetWaitableTimer(self.0, &due, 0, core::ptr::null(), core::ptr::null(), 0) };
        if ok == 0 {
            return stop.wait(d);
        }
        let handles = [stop.0, self.0];
        let r = unsafe { sys::WaitForMultipleObjects(2, handles.as_ptr(), 0, sys::INFINITE) };
        r == sys::WAIT_OBJECT_0
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        unsafe { sys::CloseHandle(self.0) };
    }
}

/// A running reader thread. Stopping (or dropping) it joins the thread.
pub struct Runner {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Runner {
    pub fn start(config: Config, sink: Box<dyn Sink>) -> io::Result<Runner> {
        let stop = Arc::new(Event::new()?);
        let stop2 = stop.clone();
        LIVE_THREADS.fetch_add(1, Ordering::AcqRel);
        let spawned = std::thread::Builder::new().name("truclive-reader".into()).spawn(move || {
            run(&config, sink, &stop2);
            LIVE_THREADS.fetch_sub(1, Ordering::AcqRel);
        });
        match spawned {
            Ok(thread) => Ok(Runner { stop, thread: Some(thread) }),
            Err(e) => {
                LIVE_THREADS.fetch_sub(1, Ordering::AcqRel);
                Err(e)
            }
        }
    }

    /// Asks the thread to finish and waits for it. The thread wakes at once: it sleeps on the stop event.
    pub fn stop(&mut self) {
        self.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    Waiting(Option<OpenError>),
    Invalid(Problem),
    Stopped,
    Streaming,
}

fn run(config: &Config, mut sink: Box<dyn Sink>, stop: &Event) {
    let result = catch_unwind(AssertUnwindSafe(|| run_loop(config, &mut *sink, stop)));
    if result.is_err() {
        // The panic message went to stderr; the source stays silent until it is re-created.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            sink.log(Level::Error, format_args!("reader thread failed; the source is silent until OBS re-creates it"))
        }));
    }
}

fn run_loop(config: &Config, sink: &mut dyn Sink, stop: &Event) {
    unsafe { sys::SetThreadPriority(sys::GetCurrentThread(), sys::THREAD_PRIORITY_HIGHEST) };
    let timer = Timer::new();
    let mut buf = vec![0f32; CHUNK_FRAMES * MAX_CHANNELS as usize];
    let wname = sys::wide(&config.name);
    let mut reader = Reader::new();
    let mut probe = WinProcessProbe::new();
    let mut mapping: Option<Mapping> = None;
    let mut shown: Option<Shown> = None;

    while !stop.is_set() {
        if mapping.is_none() {
            match Mapping::open_wide(&wname) {
                Ok(m) => {
                    sink.log(Level::Info, format_args!("found the Truc Live stream ({})", config.name));
                    reader.desync();
                    probe.reset();
                    mapping = Some(m);
                }
                Err(e) => {
                    let now = Shown::Waiting(Some(e));
                    if shown != Some(now) {
                        match e {
                            OpenError::NotFound => sink.log(Level::Info, format_args!("waiting for Truc Live to stream to OBS")),
                            e => sink.log(Level::Warning, format_args!("cannot open the Truc Live stream: {e:?}; retrying")),
                        }
                        shown = Some(now);
                    }
                    if stop.wait(config.retry) {
                        break;
                    }
                    continue;
                }
            }
        }
        let m = mapping.as_ref().expect("mapping is open here");

        let status = reader.poll(m.shared(), &mut probe, &mut buf, &mut |c: &Chunk<'_>| sink.audio(c));

        if status == Status::WriterGone {
            sink.log(Level::Info, format_args!("Truc Live closed; waiting for it to stream again"));
            mapping = None; // unmaps and closes: the section goes away with its last handle
            probe.reset();
            reader.desync();
            shown = Some(Shown::Waiting(None));
            if stop.wait(config.retry) {
                break;
            }
            continue;
        }

        m.shared().set_reader_ns(qpc_ns());

        match status {
            Status::Invalid(p) if shown != Some(Shown::Invalid(p)) => {
                let level = if p == Problem::Magic { Level::Debug } else { Level::Warning };
                sink.log(level, format_args!("the Truc Live stream is not usable yet: {p:?}"));
                shown = Some(Shown::Invalid(p));
            }
            Status::Stopped if shown != Some(Shown::Stopped) => {
                sink.log(Level::Info, format_args!("Truc Live stopped streaming"));
                shown = Some(Shown::Stopped);
            }
            Status::Streaming { resync, .. } => {
                if shown != Some(Shown::Streaming) {
                    let (rate, channels) = (m.shared().rate(), m.shared().channels());
                    sink.log(Level::Info, format_args!("receiving from Truc Live: {rate} Hz, {channels} channels"));
                    shown = Some(Shown::Streaming);
                } else {
                    match resync {
                        None | Some(Resync::Start) => {}
                        Some(Resync::Epoch) => sink.log(Level::Info, format_args!("Truc Live restarted its stream; following")),
                        Some(r) => sink.log(Level::Warning, format_args!("resynchronized with Truc Live: {r:?}")),
                    }
                }
            }
            _ => {}
        }

        let woke = match &timer {
            Some(t) => t.wait(stop, config.poll),
            None => stop.wait(config.poll),
        };
        if woke {
            break;
        }
    }
}
