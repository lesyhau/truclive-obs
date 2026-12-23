//! Loads the built plugin into libobs, without OBS Studio's window, and checks it end to end: libobs accepts
//! the module, registers the source as written, creates it, and the frames a test writer puts into the stream
//! mapping come out of the source, in order, on time; destroying the source stops the reader.
//!
//!   set PATH=C:\Program Files\obs-studio\bin\64bit;%PATH%
//!   target\release\obs-harness.exe dist\truclive-obs\truclive-obs.dll
//!   target\release\obs-harness.exe dist
//!
//! Given the DLL, it opens that file as a module. Given a folder holding plugin folders (dist, laid out like
//! C:\ProgramData\obs-studio\plugins), it finds the plugin as OBS Studio 33's frontend does: the current
//! layout (<name>\<name>.dll) first, then the legacy one (<name>\bin\64bit\<name>.dll), and checks that
//! the current one was loaded.
//!
//! It uses Truc Live's real mapping name, as the plugin does: it refuses to run (exit code 2) while that
//! mapping exists, so never while Truc Live streams to OBS. It touches no OBS settings or folders: libobs runs
//! in this process with a scratch config folder, and no video, outputs or audio devices.
//!
//! Copyright (C) 2026 Le Sy Hau. GPL-2.0-or-later.

use std::ffi::{c_char, c_void, CStr, CString};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use truclive_stream::clock::qpc_ns;
use truclive_stream::layout::*;
use truclive_stream::mapping::{current_pid, Mapping};
use truclive_stream::testing::{ramp, TestWriter};

#[repr(C)]
struct obs_audio_info {
    samples_per_sec: u32,
    speakers: u32,
}

#[repr(C)]
struct audio_data {
    data: [*mut u8; 8],
    frames: u32,
    timestamp: u64,
}

#[repr(C)]
struct obs_runtime_module_info {
    binary: *const c_char,
    data: *const c_char,
    type_: u32,
    name: *const c_char,
}

#[repr(C)]
struct obs_module_failure_info {
    failed_modules: *mut *mut c_char,
    count: usize,
}

const OBS_MODULE_TYPE_PLUGIN: u32 = 2;
const OBS_MODULE_TYPE_LEGACY_PLUGIN: u32 = 3;

type CaptureFn = unsafe extern "C" fn(param: *mut c_void, source: *mut c_void, audio: *const audio_data, muted: bool);

#[link(name = "obs", kind = "raw-dylib")]
extern "C" {
    fn obs_startup(locale: *const c_char, module_config_path: *const c_char, store: *mut c_void) -> bool;
    fn obs_shutdown();
    fn obs_get_version_string() -> *const c_char;
    fn obs_reset_audio(oai: *const obs_audio_info) -> bool;
    fn obs_open_module(module: *mut *mut c_void, path: *const c_char, data_path: *const c_char) -> i32;
    fn obs_init_module(module: *mut c_void) -> bool;
    fn obs_load_plugins(info: *mut obs_runtime_module_info, error: *mut obs_module_failure_info);
    fn obs_module_failure_info_free(mfi: *mut obs_module_failure_info);
    fn obs_get_module(name: *const c_char) -> *mut c_void;
    fn obs_get_module_binary_path(module: *mut c_void) -> *const c_char;
    fn obs_is_legacy_module(module: *mut c_void) -> bool;
    fn obs_source_get_display_name(id: *const c_char) -> *const c_char;
    fn obs_get_source_output_flags(id: *const c_char) -> u32;
    fn obs_source_get_icon_type(id: *const c_char) -> u32;
    fn obs_source_create(id: *const c_char, name: *const c_char, settings: *mut c_void, hotkeys: *mut c_void) -> *mut c_void;
    fn obs_source_release(source: *mut c_void);
    fn obs_source_add_audio_capture_callback(source: *mut c_void, cb: CaptureFn, param: *mut c_void);
    fn obs_source_remove_audio_capture_callback(source: *mut c_void, cb: CaptureFn, param: *mut c_void);
}

const RATE: u32 = 48_000;
const SPEAKERS_STEREO: u32 = 2;

/// What the capture callback saw, per call: first frame number (decoded from the ramp), frames, timestamp,
/// and whether the call's frames were exactly the ramp from there.
#[derive(Clone, Copy, Debug)]
struct Seen {
    first: u64,
    frames: u32,
    ts: u64,
    exact: bool,
}

static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

unsafe extern "C" fn capture(_param: *mut c_void, _source: *mut c_void, audio: *const audio_data, _muted: bool) {
    let a = &*audio;
    if a.frames == 0 || a.data[0].is_null() || a.data[1].is_null() {
        return;
    }
    // libobs hands planar float at its own rate (48 kHz here, as the stream): plane 0 left, plane 1 right.
    let l = std::slice::from_raw_parts(a.data[0] as *const f32, a.frames as usize);
    let r = std::slice::from_raw_parts(a.data[1] as *const f32, a.frames as usize);
    let first = (l[0] as f64 * (1u64 << 20) as f64).round() as u64;
    let exact = (0..a.frames as usize).all(|i| l[i] == ramp(first + i as u64, 0) && r[i] == ramp(first + i as u64, 1));
    SEEN.lock().unwrap().push(Seen { first, frames: a.frames, ts: a.timestamp, exact });
}

fn fail(msg: String) -> ExitCode {
    eprintln!("FAIL: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let Some(target) = std::env::args().nth(1) else {
        eprintln!("usage: obs-harness <path to truclive-obs.dll | folder of plugin folders>");
        return ExitCode::from(64);
    };
    let target = std::fs::canonicalize(&target).map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/"));
    let Ok(target) = target else { return fail("plugin DLL or folder not found".into()) };
    let discover = std::path::Path::new(&target).is_dir();

    // The stream mapping must not exist yet: then nothing else (Truc Live) is using the name.
    let (mapping, existed) = match Mapping::create(MAPPING_NAME, mapping_size(DEFAULT_CAPACITY, 2).unwrap()) {
        Ok(m) => m,
        Err(e) => return fail(format!("cannot create the stream mapping: {e:?}")),
    };
    if existed {
        eprintln!("SKIP: {MAPPING_NAME} already exists (Truc Live is streaming to OBS); not touching it");
        return ExitCode::from(2);
    }

    let scratch = std::env::temp_dir().join("truclive-obs-harness");
    let _ = std::fs::create_dir_all(&scratch);
    let config = CString::new(scratch.join("config").to_string_lossy().replace('\\', "/")).unwrap();
    let data = CString::new(scratch.join("data").to_string_lossy().replace('\\', "/")).unwrap();
    let target_c = CString::new(target.clone()).unwrap();
    let id = c"truclive_audio";

    unsafe {
        if !obs_startup(c"en-US".as_ptr(), config.as_ptr(), std::ptr::null_mut()) {
            return fail("obs_startup failed".into());
        }
        println!("libobs {}", CStr::from_ptr(obs_get_version_string()).to_string_lossy());
        if !obs_reset_audio(&obs_audio_info { samples_per_sec: RATE, speakers: SPEAKERS_STEREO }) {
            return fail("obs_reset_audio failed".into());
        }

        if discover {
            // OBS Studio 33's order (frontend/plugin-manager/PluginModuleLoader_Windows.cpp).
            for (binary, kind) in [("%module%", OBS_MODULE_TYPE_PLUGIN), ("%module%/bin/64bit", OBS_MODULE_TYPE_LEGACY_PLUGIN)] {
                let binary = CString::new(format!("{target}/{binary}")).unwrap();
                let data = CString::new(format!("{target}/%module%/data")).unwrap();
                let mut info = obs_runtime_module_info { binary: binary.as_ptr(), data: data.as_ptr(), type_: kind, name: std::ptr::null() };
                let mut failure = obs_module_failure_info { failed_modules: std::ptr::null_mut(), count: 0 };
                obs_load_plugins(&mut info, &mut failure);
                let failed = failure.count;
                obs_module_failure_info_free(&mut failure);
                if failed != 0 {
                    return fail(format!("{failed} modules failed to load from {target}"));
                }
            }
            let module = obs_get_module(c"truclive-obs".as_ptr());
            if module.is_null() {
                return fail(format!("no truclive-obs module found in {target}"));
            }
            let path = CStr::from_ptr(obs_get_module_binary_path(module)).to_string_lossy().into_owned();
            let legacy = obs_is_legacy_module(module);
            println!("discovered {path} (legacy location: {legacy})");
            if legacy || path.contains("/bin/64bit/") {
                return fail("OBS 33 loaded the legacy copy, not the current one".into());
            }
        } else {
            let mut module = std::ptr::null_mut();
            let code = obs_open_module(&mut module, target_c.as_ptr(), data.as_ptr());
            if code != 0 {
                return fail(format!("obs_open_module returned {code}"));
            }
            if !obs_init_module(module) {
                return fail("obs_init_module (obs_module_load) failed".into());
            }
        }

        let name = obs_source_get_display_name(id.as_ptr());
        if name.is_null() {
            return fail("source truclive_audio not registered".into());
        }
        let name = CStr::from_ptr(name).to_str().unwrap_or("?").to_string();
        let flags = obs_get_source_output_flags(id.as_ptr());
        let icon = obs_source_get_icon_type(id.as_ptr());
        println!("registered: truclive_audio, display name {name:?}, output flags {flags:#x}, icon type {icon}");
        if name != "Trúc Live" || flags != (1 << 1 | 1 << 7) || icon != 4 {
            return fail("registration differs from what the plugin declares".into());
        }

        // The writer: real time, frames due as they are written.
        let mapping = Arc::new(mapping);
        let done = Arc::new(AtomicBool::new(false));
        let t0 = qpc_ns();
        let (m2, done2) = (mapping.clone(), done.clone());
        let writer = std::thread::spawn(move || {
            let mut w = TestWriter::init(m2.shared(), RATE, 2, DEFAULT_CAPACITY, 1, current_pid(), t0);
            w.set_state(WRITER_STATE_WRITING);
            while !done2.load(Ordering::Relaxed) {
                let due = ((qpc_ns() - t0) as u128 * RATE as u128 / 1_000_000_000) as u64;
                if due > w.written() {
                    w.write_with(due - w.written(), ramp);
                }
                std::thread::sleep(Duration::from_millis(3));
            }
            w.set_state(WRITER_STATE_STOPPED);
            w.written()
        });

        let source = obs_source_create(id.as_ptr(), c"Truc Live harness".as_ptr(), std::ptr::null_mut(), std::ptr::null_mut());
        if source.is_null() {
            done.store(true, Ordering::Relaxed);
            return fail("obs_source_create returned NULL".into());
        }
        obs_source_add_audio_capture_callback(source, capture, std::ptr::null_mut());
        let started = Instant::now();
        std::thread::sleep(Duration::from_millis(2000));

        let heartbeat = mapping.shared().reader_ns();
        let heartbeat_age_ms = (qpc_ns() - heartbeat) / 1_000_000;
        obs_source_remove_audio_capture_callback(source, capture, std::ptr::null_mut());
        obs_source_release(source);
        // Destruction is deferred to libobs's destruction thread; the reader thread is joined there.
        std::thread::sleep(Duration::from_millis(300));
        let after_release = mapping.shared().reader_ns();
        std::thread::sleep(Duration::from_millis(100));
        let still_reading = mapping.shared().reader_ns() != after_release;
        done.store(true, Ordering::Relaxed);
        let written = writer.join().unwrap();
        obs_shutdown();
        println!("libobs shut down after {:?}", started.elapsed());

        let seen = SEEN.lock().unwrap().clone();
        let frames: u64 = seen.iter().map(|s| s.frames as u64).sum();
        println!("{} audio callbacks, {frames} frames; writer wrote {written}", seen.len());
        if seen.is_empty() {
            return fail("no audio came out of the source".into());
        }
        if let Some(bad) = seen.iter().find(|s| !s.exact) {
            return fail(format!("callback at frame {} is not the writer's frames", bad.first));
        }
        for pair in seen.windows(2) {
            if pair[1].first != pair[0].first + pair[0].frames as u64 {
                return fail(format!("gap or overlap after frame {}", pair[0].first));
            }
        }
        // The timestamps libobs saw, against when the writer said each first frame is due.
        let offs: Vec<i64> = seen.iter().map(|s| s.ts as i64 - (t0 + truclive_stream::reader::frames_to_ns(s.first, RATE))).collect();
        let (lo, hi) = (offs.iter().min().unwrap(), offs.iter().max().unwrap());
        println!("timestamp minus due time: {lo} .. {hi} ns");
        if lo.abs() > 1_000_000 || hi.abs() > 1_000_000 {
            return fail("timestamps more than 1 ms off the writer's".into());
        }
        println!("reader_ns {heartbeat_age_ms} ms old while the source existed");
        if !(0..100).contains(&heartbeat_age_ms) {
            return fail("reader_ns not fresh".into());
        }
        if still_reading {
            return fail("reader_ns still written after the source was destroyed".into());
        }
        println!("PASS");
    }
    ExitCode::SUCCESS
}
