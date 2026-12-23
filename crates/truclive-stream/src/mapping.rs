//! Opening (and, for writers and tests, creating) the named file mapping, and telling whether the writer's
//! process is still running.

use core::ffi::c_void;
use core::ptr;

use crate::shared::Shared;
use crate::sys;

/// Why a mapping could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// No mapping by that name exists (the writer is not running in OBS mode).
    NotFound,
    /// The mapping exists but is smaller than a header.
    TooSmall(usize),
    /// Any other Win32 error code (for example ERROR_ACCESS_DENIED).
    Os(u32),
}

/// A mapped view of the named section. Unmapped and closed on drop.
pub struct Mapping {
    handle: sys::HANDLE,
    shared: Shared,
}

// The handle and view may be used and released from any thread; through `&Mapping` only the atomics of the
// shared view are reachable.
unsafe impl Send for Mapping {}
unsafe impl Sync for Mapping {}

impl Mapping {
    /// Opens an existing mapping for reading and writing (the reader writes `reader_ns`).
    pub fn open(name: &str) -> Result<Mapping, OpenError> {
        Self::open_wide(&sys::wide(name))
    }

    /// [`open`](Self::open) with the name already NUL-terminated UTF-16, so retrying allocates nothing.
    pub fn open_wide(wname: &[u16]) -> Result<Mapping, OpenError> {
        assert_eq!(wname.last(), Some(&0), "name not NUL-terminated");
        // SAFETY: wname is NUL-terminated and outlives the call.
        let handle = unsafe { sys::OpenFileMappingW(sys::FILE_MAP_READ | sys::FILE_MAP_WRITE, 0, wname.as_ptr()) };
        if handle.is_null() {
            let err = unsafe { sys::GetLastError() };
            return Err(if err == sys::ERROR_FILE_NOT_FOUND { OpenError::NotFound } else { OpenError::Os(err) });
        }
        Self::map(handle)
    }

    /// Creates the mapping over the paging file, `size` bytes, zero-filled. Returns `true` beside it when a
    /// mapping by that name already existed: Windows then hands back the existing section at its own size.
    pub fn create(name: &str, size: usize) -> Result<(Mapping, bool), OpenError> {
        let wname = sys::wide(name);
        let size64 = size as u64;
        // SAFETY: INVALID_HANDLE_VALUE asks for a paging-file section; wname is NUL-terminated.
        let handle = unsafe {
            sys::CreateFileMappingW(
                sys::INVALID_HANDLE_VALUE,
                ptr::null(),
                sys::PAGE_READWRITE,
                (size64 >> 32) as u32,
                size64 as u32,
                wname.as_ptr(),
            )
        };
        if handle.is_null() {
            return Err(OpenError::Os(unsafe { sys::GetLastError() }));
        }
        let existed = unsafe { sys::GetLastError() } == sys::ERROR_ALREADY_EXISTS;
        Self::map(handle).map(|m| (m, existed))
    }

    fn map(handle: sys::HANDLE) -> Result<Mapping, OpenError> {
        // SAFETY: handle is a valid section handle; mapping the whole section (size 0).
        let view = unsafe { sys::MapViewOfFile(handle, sys::FILE_MAP_READ | sys::FILE_MAP_WRITE, 0, 0, 0) };
        if view.is_null() {
            let err = unsafe { sys::GetLastError() };
            unsafe { sys::CloseHandle(handle) };
            return Err(OpenError::Os(err));
        }
        // The size of the view: the committed region starting at it (a paging-file section is committed whole).
        let mut info: sys::MEMORY_BASIC_INFORMATION = unsafe { core::mem::zeroed() };
        let got = unsafe { sys::VirtualQuery(view, &mut info, core::mem::size_of::<sys::MEMORY_BASIC_INFORMATION>()) };
        let len = if got == 0 { 0 } else { info.RegionSize };
        if len < crate::layout::HEADER_SIZE {
            unsafe {
                sys::UnmapViewOfFile(view);
                sys::CloseHandle(handle);
            }
            return Err(OpenError::TooSmall(len));
        }
        // SAFETY: a view is 64 KiB aligned and stays mapped until drop.
        let shared = unsafe { Shared::from_raw(view as *mut u8, len) }.expect("MapViewOfFile returned an unaligned view");
        Ok(Mapping { handle, shared })
    }

    pub fn shared(&self) -> &Shared {
        &self.shared
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the view and handle came from MapViewOfFile / Open|CreateFileMappingW and are released once.
        unsafe {
            sys::UnmapViewOfFile(self.shared.as_ptr() as *const c_void);
            sys::CloseHandle(self.handle);
        }
    }
}

/// Tells whether the writer's process is running.
pub trait ProcessProbe {
    fn alive(&mut self, pid: u32) -> bool;
}

/// Keeps a handle to the writer's process, so a reused process id cannot pass for the writer.
pub struct WinProcessProbe {
    pid: u32,
    handle: sys::HANDLE,
    state: ProbeState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeState {
    None,
    Handle,
    Gone,
    /// The process exists but cannot be opened (for example it runs elevated): assumed running.
    Unknown,
}

unsafe impl Send for WinProcessProbe {}

impl WinProcessProbe {
    pub fn new() -> Self {
        WinProcessProbe { pid: 0, handle: ptr::null_mut(), state: ProbeState::None }
    }

    /// Forgets the cached process.
    pub fn reset(&mut self) {
        if !self.handle.is_null() {
            unsafe { sys::CloseHandle(self.handle) };
            self.handle = ptr::null_mut();
        }
        self.pid = 0;
        self.state = ProbeState::None;
    }
}

impl Default for WinProcessProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessProbe for WinProcessProbe {
    fn alive(&mut self, pid: u32) -> bool {
        if pid != self.pid || self.state == ProbeState::None {
            self.reset();
            self.pid = pid;
            // SAFETY: plain call; a null result is handled.
            let h = unsafe { sys::OpenProcess(sys::SYNCHRONIZE | sys::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if h.is_null() {
                let err = unsafe { sys::GetLastError() };
                self.state = if err == sys::ERROR_INVALID_PARAMETER { ProbeState::Gone } else { ProbeState::Unknown };
            } else {
                self.handle = h;
                self.state = ProbeState::Handle;
            }
        }
        match self.state {
            ProbeState::Gone => false,
            ProbeState::Unknown => true,
            ProbeState::Handle => {
                // Signaled once the process has exited.
                let r = unsafe { sys::WaitForSingleObject(self.handle, 0) };
                if r == sys::WAIT_OBJECT_0 {
                    self.state = ProbeState::Gone;
                    false
                } else {
                    true
                }
            }
            ProbeState::None => unreachable!(),
        }
    }
}

impl Drop for WinProcessProbe {
    fn drop(&mut self) {
        self.reset();
    }
}

/// This process's id.
pub fn current_pid() -> u32 {
    unsafe { sys::GetCurrentProcessId() }
}
