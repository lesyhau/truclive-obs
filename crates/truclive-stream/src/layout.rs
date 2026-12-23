//! The shared-memory layout of protocol version 1 (PROTOCOL.md, "Header").

/// The file mapping's name. `Local\` is the caller's Windows session.
pub const MAPPING_NAME: &str = "Local\\TrucLiveStream.v1";

/// ASCII `TLIV`.
pub const MAGIC: [u8; 4] = *b"TLIV";
pub const VERSION: u32 = 1;

/// Bytes before the first sample.
pub const HEADER_SIZE: usize = 4096;
/// Bytes per sample (f32).
pub const SAMPLE_SIZE: usize = 4;

pub const OFF_MAGIC: usize = 0;
pub const OFF_VERSION: usize = 4;
pub const OFF_RATE: usize = 8;
pub const OFF_CHANNELS: usize = 12;
pub const OFF_CAPACITY: usize = 16;
pub const OFF_SEQ: usize = 20;
pub const OFF_WRITTEN: usize = 24;
pub const OFF_TIME_NS: usize = 32;
pub const OFF_EPOCH: usize = 40;
pub const OFF_WRITER_PID: usize = 48;
pub const OFF_WRITER_STATE: usize = 52;
pub const OFF_READER_NS: usize = 56;
/// First reserved byte; zero up to `HEADER_SIZE`.
pub const OFF_RESERVED: usize = 64;

/// `writer_state` while the writer is writing.
pub const WRITER_STATE_WRITING: u32 = 1;
/// `writer_state` when the writer has stopped.
pub const WRITER_STATE_STOPPED: u32 = 0;

/// The ring capacity the writer uses (a power of two). A reader accepts any power of two that fits the mapping.
pub const DEFAULT_CAPACITY: u32 = 32768;

/// Size of a mapping holding `capacity` frames of `channels` samples, or `None` on overflow.
pub fn mapping_size(capacity: u32, channels: u32) -> Option<usize> {
    (capacity as usize)
        .checked_mul(channels as usize)?
        .checked_mul(SAMPLE_SIZE)?
        .checked_add(HEADER_SIZE)
}

/// Byte offset of the first sample of frame `frame` in a ring of `capacity` frames (a power of two).
#[inline]
pub fn frame_offset(frame: u64, capacity: u32, channels: u32) -> usize {
    let slot = (frame & (capacity as u64 - 1)) as usize;
    HEADER_SIZE + slot * channels as usize * SAMPLE_SIZE
}
