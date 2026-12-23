//! Typed, atomic access to the shared header and ring.
//!
//! Another process writes this memory concurrently, so every access goes through an atomic of the field's
//! width (plain loads and stores on x86-64); nothing here ever forms a `&` or `&mut` to plain data in the
//! mapping.

use core::ptr::NonNull;
use core::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering};

use crate::layout::*;

/// A view of a mapping: `len` bytes at `base`, 8-byte aligned.
pub struct Shared {
    base: NonNull<u8>,
    len: usize,
}

// The view is only ever accessed through atomics.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    /// # Safety
    /// `base` must be 8-byte aligned and `base..base + len` readable and writable for as long as the
    /// returned value (or anything borrowed from it) is used.
    pub unsafe fn from_raw(base: *mut u8, len: usize) -> Option<Shared> {
        let base = NonNull::new(base)?;
        if (base.as_ptr() as usize) % 8 != 0 {
            return None;
        }
        Some(Shared { base, len })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_ptr(&self) -> *mut u8 {
        self.base.as_ptr()
    }

    #[inline]
    fn u32_at(&self, off: usize) -> &AtomicU32 {
        assert!(off % 4 == 0 && off + 4 <= self.len, "u32 field out of the view");
        // SAFETY: in bounds and aligned (checked above, base is 8-aligned).
        unsafe { &*(self.base.as_ptr().add(off) as *const AtomicU32) }
    }

    #[inline]
    fn u64_at(&self, off: usize) -> &AtomicU64 {
        assert!(off % 8 == 0 && off + 8 <= self.len, "u64 field out of the view");
        // SAFETY: as above.
        unsafe { &*(self.base.as_ptr().add(off) as *const AtomicU64) }
    }

    #[inline]
    fn i64_at(&self, off: usize) -> &AtomicI64 {
        assert!(off % 8 == 0 && off + 8 <= self.len, "i64 field out of the view");
        // SAFETY: as above.
        unsafe { &*(self.base.as_ptr().add(off) as *const AtomicI64) }
    }

    /// True when the view can hold at least the header.
    pub fn has_header(&self) -> bool {
        self.len >= HEADER_SIZE
    }

    pub fn magic(&self) -> [u8; 4] {
        self.u32_at(OFF_MAGIC).load(Ordering::Relaxed).to_le_bytes()
    }
    pub fn version(&self) -> u32 {
        self.u32_at(OFF_VERSION).load(Ordering::Relaxed)
    }
    pub fn rate(&self) -> u32 {
        self.u32_at(OFF_RATE).load(Ordering::Relaxed)
    }
    pub fn channels(&self) -> u32 {
        self.u32_at(OFF_CHANNELS).load(Ordering::Relaxed)
    }
    pub fn capacity(&self) -> u32 {
        self.u32_at(OFF_CAPACITY).load(Ordering::Relaxed)
    }
    pub fn seq(&self, order: Ordering) -> u32 {
        self.u32_at(OFF_SEQ).load(order)
    }
    pub fn written(&self, order: Ordering) -> u64 {
        self.u64_at(OFF_WRITTEN).load(order)
    }
    pub fn time_ns(&self) -> i64 {
        self.i64_at(OFF_TIME_NS).load(Ordering::Relaxed)
    }
    pub fn epoch(&self, order: Ordering) -> u64 {
        self.u64_at(OFF_EPOCH).load(order)
    }
    pub fn writer_pid(&self) -> u32 {
        self.u32_at(OFF_WRITER_PID).load(Ordering::Relaxed)
    }
    pub fn writer_state(&self) -> u32 {
        self.u32_at(OFF_WRITER_STATE).load(Ordering::Relaxed)
    }
    pub fn reader_ns(&self) -> i64 {
        self.i64_at(OFF_READER_NS).load(Ordering::Relaxed)
    }

    /// The reader's heartbeat (PROTOCOL.md, Reader step 4).
    pub fn set_reader_ns(&self, ns: i64) {
        self.i64_at(OFF_READER_NS).store(ns, Ordering::Release);
    }

    // Writer-side stores, used by the test writer.
    pub fn set_magic(&self, magic: [u8; 4]) {
        self.u32_at(OFF_MAGIC).store(u32::from_le_bytes(magic), Ordering::Relaxed);
    }
    pub fn set_version(&self, v: u32) {
        self.u32_at(OFF_VERSION).store(v, Ordering::Relaxed);
    }
    pub fn set_rate(&self, v: u32) {
        self.u32_at(OFF_RATE).store(v, Ordering::Relaxed);
    }
    pub fn set_channels(&self, v: u32) {
        self.u32_at(OFF_CHANNELS).store(v, Ordering::Relaxed);
    }
    pub fn set_capacity(&self, v: u32) {
        self.u32_at(OFF_CAPACITY).store(v, Ordering::Relaxed);
    }
    pub fn set_seq(&self, v: u32, order: Ordering) {
        self.u32_at(OFF_SEQ).store(v, order);
    }
    pub fn set_written(&self, v: u64) {
        self.u64_at(OFF_WRITTEN).store(v, Ordering::Relaxed);
    }
    pub fn set_time_ns(&self, v: i64) {
        self.i64_at(OFF_TIME_NS).store(v, Ordering::Relaxed);
    }
    pub fn set_epoch(&self, v: u64) {
        self.u64_at(OFF_EPOCH).store(v, Ordering::Relaxed);
    }
    pub fn set_writer_pid(&self, v: u32) {
        self.u32_at(OFF_WRITER_PID).store(v, Ordering::Relaxed);
    }
    pub fn set_writer_state(&self, v: u32) {
        self.u32_at(OFF_WRITER_STATE).store(v, Ordering::Release);
    }

    /// Copies `frames` frames starting at frame number `first` out of a ring of `capacity` frames (a power of
    /// two) into `out`, interleaved. Wraps around the end of the ring.
    ///
    /// Panics unless the ring fits the view and `out` holds `frames * channels` samples.
    pub fn read_frames(&self, capacity: u32, channels: u32, first: u64, frames: usize, out: &mut [f32]) {
        let ring = mapping_size(capacity, channels).expect("ring size overflows");
        assert!(capacity.is_power_of_two() && ring <= self.len, "ring outside the view");
        let ch = channels as usize;
        assert!(out.len() >= frames * ch, "output buffer too small");
        let base = self.base.as_ptr();
        for i in 0..frames {
            let off = frame_offset(first.wrapping_add(i as u64), capacity, channels);
            for c in 0..ch {
                // SAFETY: off + (c + 1) * 4 <= ring <= len (frame_offset masks the slot), and the address is
                // 4-aligned because HEADER_SIZE and the sample size are.
                let bits = unsafe { (*(base.add(off + c * SAMPLE_SIZE) as *const AtomicU32)).load(Ordering::Relaxed) };
                out[i * ch + c] = f32::from_bits(bits);
            }
        }
    }

    /// Writes interleaved samples for frames `first..` into the ring (the writer's step 1). Test writer only.
    pub fn write_frames(&self, capacity: u32, channels: u32, first: u64, samples: &[f32]) {
        let ring = mapping_size(capacity, channels).expect("ring size overflows");
        assert!(capacity.is_power_of_two() && ring <= self.len, "ring outside the view");
        let ch = channels as usize;
        let base = self.base.as_ptr();
        for (i, frame) in samples.chunks_exact(ch).enumerate() {
            let off = frame_offset(first.wrapping_add(i as u64), capacity, channels);
            for (c, s) in frame.iter().enumerate() {
                // SAFETY: as in read_frames.
                unsafe { (*(base.add(off + c * SAMPLE_SIZE) as *const AtomicU32)).store(s.to_bits(), Ordering::Relaxed) };
            }
        }
    }
}
