//! The part of libobs's C API this plugin uses, declared by hand from the OBS Studio 33.0.1 headers
//! (libobs/obs-source.h, libobs/obs.h, libobs/media-io/audio-io.h, libobs/util/base.h) and imported from
//! obs.dll without an import library.

#![allow(non_camel_case_types, dead_code)]

use core::ffi::{c_char, c_int, c_void};
use core::mem::{offset_of, size_of};

/// Opaque `obs_source_t`.
pub type obs_source_t = c_void;
/// Opaque `obs_data_t`.
pub type obs_data_t = c_void;
/// Opaque `obs_module_t`.
pub type obs_module_t = c_void;

/// `MAKE_SEMANTIC_VERSION(major, minor, patch)`.
pub const fn semantic_version(major: u32, minor: u32, patch: u32) -> u32 {
    (major << 24) | (minor << 16) | patch
}

// enum obs_source_type
pub const OBS_SOURCE_TYPE_INPUT: u32 = 0;

// output_flags
pub const OBS_SOURCE_AUDIO: u32 = 1 << 1;
pub const OBS_SOURCE_DO_NOT_DUPLICATE: u32 = 1 << 7;

// enum obs_icon_type
pub const OBS_ICON_TYPE_AUDIO_INPUT: u32 = 4;

// enum audio_format
pub const AUDIO_FORMAT_FLOAT: u32 = 4;

// enum speaker_layout
pub const SPEAKERS_MONO: u32 = 1;
pub const SPEAKERS_STEREO: u32 = 2;

// util/base.h log levels
pub const LOG_ERROR: c_int = 100;
pub const LOG_WARNING: c_int = 200;
pub const LOG_INFO: c_int = 300;
pub const LOG_DEBUG: c_int = 400;

pub const MAX_AV_PLANES: usize = 8;

/// A callback slot this plugin leaves empty: every slot is a pointer-sized, nullable function pointer.
pub type Unused = Option<unsafe extern "C" fn()>;

/// `struct obs_source_info`, from its start up to and including `icon_type`.
///
/// libobs takes the size with the struct (`obs_register_source_s`), copies that many bytes and zeroes the
/// rest, so registering this prefix is how a plugin built against an older layout works with newer libobs.
/// These fields are identical, in this order, in OBS 30.0.0, 32.2.2 and 33.0.1 (only fields after
/// `filter_add` were added since), so the plugin registers on OBS 30 and later.
#[repr(C)]
pub struct obs_source_info {
    pub id: *const c_char,
    pub type_: u32,
    pub output_flags: u32,
    pub get_name: Option<unsafe extern "C" fn(type_data: *mut c_void) -> *const c_char>,
    pub create: Option<unsafe extern "C" fn(settings: *mut obs_data_t, source: *mut obs_source_t) -> *mut c_void>,
    pub destroy: Option<unsafe extern "C" fn(data: *mut c_void)>,
    pub get_width: Unused,
    pub get_height: Unused,
    pub get_defaults: Unused,
    pub get_properties: Unused,
    pub update: Unused,
    pub activate: Unused,
    pub deactivate: Unused,
    pub show: Unused,
    pub hide: Unused,
    pub video_tick: Unused,
    pub video_render: Unused,
    pub filter_video: Unused,
    pub filter_audio: Unused,
    pub enum_active_sources: Unused,
    pub save: Unused,
    pub load: Unused,
    pub mouse_click: Unused,
    pub mouse_move: Unused,
    pub mouse_wheel: Unused,
    pub focus: Unused,
    pub key_click: Unused,
    pub filter_remove: Unused,
    pub type_data: *mut c_void,
    pub free_type_data: Unused,
    pub audio_render: Unused,
    pub enum_all_sources: Unused,
    pub transition_start: Unused,
    pub transition_stop: Unused,
    pub get_defaults2: Unused,
    pub get_properties2: Unused,
    pub audio_mix: Unused,
    pub icon_type: u32,
}

/// `struct obs_source_audio`.
#[repr(C)]
pub struct obs_source_audio {
    pub data: [*const u8; MAX_AV_PLANES],
    pub frames: u32,
    pub speakers: u32,
    pub format: u32,
    pub samples_per_sec: u32,
    pub timestamp: u64,
}

// The layouts, as MSVC x64 lays out the 33.0.1 headers (checked with cl.exe: tools/layout-check.c).
const _: () = assert!(offset_of!(obs_source_info, get_name) == 16);
const _: () = assert!(offset_of!(obs_source_info, type_data) == 216);
const _: () = assert!(offset_of!(obs_source_info, icon_type) == 288);
const _: () = assert!(size_of::<obs_source_info>() == 296);
const _: () = assert!(offset_of!(obs_source_audio, frames) == 64);
const _: () = assert!(offset_of!(obs_source_audio, samples_per_sec) == 76);
const _: () = assert!(offset_of!(obs_source_audio, timestamp) == 80);
const _: () = assert!(size_of::<obs_source_audio>() == 88);

#[link(name = "obs", kind = "raw-dylib")]
extern "C" {
    pub fn obs_register_source_s(info: *const obs_source_info, size: usize);
    pub fn obs_source_output_audio(source: *mut obs_source_t, audio: *const obs_source_audio);
    pub fn blog(log_level: c_int, format: *const c_char, ...);
}
