//! The "Truc Live" audio source: one reader thread per source, feeding obs_source_output_audio.

use core::ffi::{c_char, c_int, c_void, CStr};
use core::fmt::{self, Write as _};
use core::ptr;
use std::panic::{catch_unwind, AssertUnwindSafe};

use truclive_stream::reader::Chunk;
use truclive_stream::runner::{Config, Level, Runner, Sink};

use crate::obs::*;

pub const SOURCE_ID: &CStr = c"truclive_audio";
pub const DISPLAY_NAME: &CStr = c"Trúc Live";

/// The `obs_source_info` this plugin registers.
pub fn source_info() -> obs_source_info {
    obs_source_info {
        id: SOURCE_ID.as_ptr(),
        type_: OBS_SOURCE_TYPE_INPUT,
        output_flags: OBS_SOURCE_AUDIO | OBS_SOURCE_DO_NOT_DUPLICATE,
        get_name: Some(get_name),
        create: Some(create),
        destroy: Some(destroy),
        get_width: None,
        get_height: None,
        get_defaults: None,
        get_properties: None,
        update: None,
        activate: None,
        deactivate: None,
        show: None,
        hide: None,
        video_tick: None,
        video_render: None,
        filter_video: None,
        filter_audio: None,
        enum_active_sources: None,
        save: None,
        load: None,
        mouse_click: None,
        mouse_move: None,
        mouse_wheel: None,
        focus: None,
        key_click: None,
        filter_remove: None,
        type_data: ptr::null_mut(),
        free_type_data: None,
        audio_render: None,
        enum_all_sources: None,
        transition_start: None,
        transition_stop: None,
        get_defaults2: None,
        get_properties2: None,
        audio_mix: None,
        icon_type: OBS_ICON_TYPE_AUDIO_INPUT,
    }
}

unsafe extern "C" fn get_name(_type_data: *mut c_void) -> *const c_char {
    DISPLAY_NAME.as_ptr()
}

unsafe extern "C" fn create(_settings: *mut obs_data_t, source: *mut obs_source_t) -> *mut c_void {
    catch_unwind(|| {
        let sink = ObsSink { source };
        match Runner::start(Config::default(), Box::new(sink)) {
            Ok(runner) => Box::into_raw(Box::new(runner)) as *mut c_void,
            Err(e) => {
                log(LOG_ERROR, format_args!("cannot start the reader thread: {e}"));
                ptr::null_mut()
            }
        }
    })
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // Dropping the runner stops its thread and waits for it, so no frame reaches OBS after this returns.
    let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(data as *mut Runner))));
}

/// Hands chunks to OBS from the reader thread. libobs copies the frames before obs_source_output_audio
/// returns, so the reader's scratch buffer can be reused at once.
struct ObsSink {
    source: *mut obs_source_t,
}

// libobs allows obs_source_output_audio from any thread, and the source outlives the thread (destroy joins it).
unsafe impl Send for ObsSink {}

impl Sink for ObsSink {
    fn audio(&mut self, chunk: &Chunk<'_>) {
        let mut data = [ptr::null(); MAX_AV_PLANES];
        data[0] = chunk.samples.as_ptr() as *const u8;
        let audio = obs_source_audio {
            data,
            frames: chunk.frames,
            speakers: if chunk.channels == 1 { SPEAKERS_MONO } else { SPEAKERS_STEREO },
            format: AUDIO_FORMAT_FLOAT,
            samples_per_sec: chunk.rate,
            timestamp: chunk.timestamp_ns,
        };
        unsafe { obs_source_output_audio(self.source, &audio) };
    }

    fn log(&mut self, level: Level, args: fmt::Arguments<'_>) {
        let level = match level {
            Level::Error => LOG_ERROR,
            Level::Warning => LOG_WARNING,
            Level::Info => LOG_INFO,
            Level::Debug => LOG_DEBUG,
        };
        log(level, args);
    }
}

/// A log line, formatted on the stack (no allocation), truncated to the buffer.
struct LineBuf {
    buf: [u8; 512],
    len: usize,
}

impl fmt::Write for LineBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len + 1 >= self.buf.len() {
                break;
            }
            self.buf[self.len] = if b == 0 { b'?' } else { b };
            self.len += 1;
        }
        Ok(())
    }
}

/// Writes `[truclive-obs] <args>` to the OBS log.
pub fn log(level: c_int, args: fmt::Arguments<'_>) {
    let mut line = LineBuf { buf: [0; 512], len: 0 };
    let _ = write!(line, "[truclive-obs] {args}");
    line.buf[line.len] = 0;
    unsafe { blog(level, c"%s".as_ptr(), line.buf.as_ptr() as *const c_char) };
}
