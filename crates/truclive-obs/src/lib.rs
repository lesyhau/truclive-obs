//! truclive-obs: an OBS Studio plugin adding the "Trúc Live" audio source, which plays the stream mix Truc Live
//! shares through memory (PROTOCOL.md).
//!
//! Copyright (C) 2026 Le Sy Hau <le.sy.hau@outlook.com>
//!
//! This program is free software: you can redistribute it and/or modify it under the terms of the GNU General
//! Public License as published by the Free Software Foundation, either version 2 of the License, or (at your
//! option) any later version. This program is distributed in the hope that it will be useful, but WITHOUT ANY
//! WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
//! GNU General Public License for more details (LICENSE).

#![cfg(windows)]

mod obs;
mod source;

use core::ffi::{c_char, c_void};
use core::mem::size_of;
use core::sync::atomic::{AtomicPtr, Ordering};
use std::panic::catch_unwind;
use std::time::{Duration, Instant};

use obs::*;

/// The libobs API this module needs: 30.0. libobs refuses modules that report a newer major.minor than its
/// own, and the source API used here is unchanged from 30.0 to 33.0.
const REQUIRED_LIBOBS: u32 = semantic_version(30, 0, 0);

static MODULE: AtomicPtr<obs_module_t> = AtomicPtr::new(core::ptr::null_mut());

// What OBS_DECLARE_MODULE() exports.

#[no_mangle]
pub extern "C" fn obs_module_set_pointer(module: *mut obs_module_t) {
    MODULE.store(module, Ordering::Release);
}

#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
    REQUIRED_LIBOBS
}

// Module callbacks.

#[no_mangle]
pub extern "C" fn obs_module_load() -> bool {
    catch_unwind(|| {
        let info = source::source_info();
        unsafe { obs_register_source_s(&info, size_of::<obs_source_info>()) };
        source::log(LOG_INFO, format_args!("version {} loaded", env!("CARGO_PKG_VERSION")));
        true
    })
    .unwrap_or(false)
}

#[no_mangle]
pub extern "C" fn obs_module_unload() {
    let _ = catch_unwind(|| {
        // OBS destroys every source, joining its reader thread, before it unloads modules. Should a thread
        // still run, give it a moment: its code is about to be unmapped.
        let deadline = Instant::now() + Duration::from_secs(2);
        while truclive_stream::runner::live_threads() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let left = truclive_stream::runner::live_threads();
        if left > 0 {
            source::log(LOG_WARNING, format_args!("{left} reader threads still running at unload"));
        }
    });
}

#[no_mangle]
pub extern "C" fn obs_module_name() -> *const c_char {
    source::DISPLAY_NAME.as_ptr()
}

#[no_mangle]
pub extern "C" fn obs_module_description() -> *const c_char {
    c"Plays the stream mix from Trúc Live, by Le Sy Hau.".as_ptr()
}

#[no_mangle]
pub extern "C" fn obs_module_author() -> *const c_char {
    c"Le Sy Hau".as_ptr()
}

/// The module handle libobs gave this plugin (OBS_DECLARE_MODULE's obs_current_module).
#[allow(dead_code)]
fn current_module() -> *mut c_void {
    MODULE.load(Ordering::Acquire)
}
