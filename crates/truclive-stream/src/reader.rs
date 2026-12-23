//! The reader of PROTOCOL.md, "Reader": seqlock snapshot, position keeping, resynchronization and timestamps.
//! Pure logic over a [`Shared`] view, so it runs under `cargo test` without OBS.

use core::hint::spin_loop;
use core::sync::atomic::{fence, Ordering};

use crate::layout::*;
use crate::mapping::ProcessProbe;
use crate::shared::Shared;

/// How far behind `written` a reader starts after a (re)start, in milliseconds (PROTOCOL.md, Reader step 2).
pub const TARGET_MS: u32 = 40;

/// Most frames handed to the sink in one chunk.
pub const CHUNK_FRAMES: usize = 1024;

/// Highest channel count accepted (the protocol uses 2).
pub const MAX_CHANNELS: u32 = 2;

/// Seqlock attempts per poll before giving up until the next poll (the writer may have died mid-update).
pub const SEQ_ATTEMPTS: u32 = 64;

/// The fields read under the seqlock (PROTOCOL.md, Reader step 1). The format fields are read inside it too,
/// so a writer that changes them under the seqlock is seen consistently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub rate: u32,
    pub channels: u32,
    pub capacity: u32,
    pub written: u64,
    pub time_ns: i64,
    pub epoch: u64,
    pub writer_pid: u32,
    pub writer_state: u32,
}

/// Reads a consistent snapshot: `seq` even and unchanged across the reads. `None` when the writer kept it odd
/// or kept changing it for [`SEQ_ATTEMPTS`] attempts.
pub fn read_snapshot(s: &Shared) -> Option<Snapshot> {
    for _ in 0..SEQ_ATTEMPTS {
        let s1 = s.seq(Ordering::Acquire);
        if s1 & 1 != 0 {
            spin_loop();
            continue;
        }
        let snap = Snapshot {
            written: s.written(Ordering::Relaxed),
            time_ns: s.time_ns(),
            epoch: s.epoch(Ordering::Relaxed),
            rate: s.rate(),
            channels: s.channels(),
            capacity: s.capacity(),
            writer_pid: s.writer_pid(),
            writer_state: s.writer_state(),
        };
        fence(Ordering::Acquire);
        let s2 = s.seq(Ordering::Relaxed);
        if s1 == s2 {
            return Some(snap);
        }
        spin_loop();
    }
    None
}

/// Why the header cannot be read as protocol version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The view is smaller than the 4096-byte header.
    NoHeader,
    /// `magic` is not `TLIV` (not written yet, or not this protocol).
    Magic,
    /// A version this reader does not speak.
    Version(u32),
    /// `rate`, `channels` or `capacity` out of range, or the ring too small for the rate.
    Format { rate: u32, channels: u32, capacity: u32 },
    /// The ring does not fit the mapping.
    TooSmall { need: usize, have: usize },
    /// `writer_pid` is 0.
    NoWriter,
}

/// Why the reader restarted at `written - target`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resync {
    /// First frames since connecting, or since the writer stopped or the header was unusable.
    Start,
    /// The epoch changed.
    Epoch,
    /// The rate, channel count or capacity changed without a new epoch.
    Format,
    /// Another writer process without a new epoch.
    Writer,
    /// `written` went backwards without a new epoch.
    Backwards,
    /// The reader fell more than `capacity - rate/10` frames behind.
    Behind { lag: u64 },
    /// The writer overwrote frames while they were being copied; they were discarded.
    Overrun,
}

/// The result of one poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Nothing output: the header is unusable.
    Invalid(Problem),
    /// Nothing output: no consistent snapshot this time.
    Busy,
    /// Nothing output: `writer_state` is 0.
    Stopped,
    /// Nothing output: the writer's process has exited. The caller closes the mapping.
    WriterGone,
    /// Frames handed to the sink (possibly none), after the restart named in `resync` if there was one.
    Streaming { frames: u64, resync: Option<Resync> },
}

/// Frames handed to OBS: interleaved f32, all from one epoch, the first due at `timestamp_ns`.
#[derive(Debug)]
pub struct Chunk<'a> {
    pub samples: &'a [f32],
    pub frames: u32,
    pub channels: u32,
    pub rate: u32,
    /// When the first frame is due, QPC nanoseconds (PROTOCOL.md, Reader step 3).
    pub timestamp_ns: u64,
    /// Number of the first frame within the epoch.
    pub first_frame: u64,
    pub epoch: u64,
}

/// Frames a reader starts behind `written` at `rate`.
pub fn target_frames(rate: u32) -> u64 {
    rate as u64 * TARGET_MS as u64 / 1000
}

/// The furthest a reader may fall behind before restarting: `capacity - rate/10` (PROTOCOL.md, Reader step 2).
/// `None` when the ring is too small for the rate to leave room for the target.
pub fn max_lag(rate: u32, capacity: u32) -> Option<u64> {
    let lag = (capacity as u64).checked_sub(rate as u64 / 10)?;
    (lag > target_frames(rate)).then_some(lag)
}

fn validate(snap: &Snapshot, view_len: usize) -> Result<u64, Problem> {
    let format = Problem::Format { rate: snap.rate, channels: snap.channels, capacity: snap.capacity };
    if !(1000..=768_000).contains(&snap.rate) || snap.channels == 0 || snap.channels > MAX_CHANNELS {
        return Err(format);
    }
    if !snap.capacity.is_power_of_two() {
        return Err(format);
    }
    let lag = max_lag(snap.rate, snap.capacity).ok_or(format)?;
    let need = mapping_size(snap.capacity, snap.channels).ok_or(format)?;
    if need > view_len {
        return Err(Problem::TooSmall { need, have: view_len });
    }
    if snap.writer_pid == 0 {
        return Err(Problem::NoWriter);
    }
    Ok(lag)
}

/// `n * 1e9 / rate`, rounded to the nearest nanosecond.
#[inline]
pub fn frames_to_ns(n: u64, rate: u32) -> i64 {
    ((n as u128 * 1_000_000_000 + rate as u128 / 2) / rate as u128) as i64
}

/// The reader's own state: its position in the writer's epoch.
#[derive(Debug)]
pub struct Reader {
    pos: u64,
    epoch: u64,
    rate: u32,
    channels: u32,
    capacity: u32,
    pid: u32,
    synced: bool,
    pending: Option<Resync>,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

impl Reader {
    pub fn new() -> Self {
        Reader { pos: 0, epoch: 0, rate: 0, channels: 0, capacity: 0, pid: 0, synced: false, pending: None }
    }

    /// The next frame number to hand out, once streaming.
    pub fn position(&self) -> Option<u64> {
        self.synced.then_some(self.pos)
    }

    /// Forgets the position: the next frames start again at `written - target`.
    pub fn desync(&mut self) {
        self.synced = false;
    }

    /// One read (PROTOCOL.md, Reader steps 1 to 3): hands every frame in `[pos, written)` to `sink` in chunks
    /// of at most [`CHUNK_FRAMES`]. `buf` is the caller's scratch buffer, at least
    /// `CHUNK_FRAMES * MAX_CHANNELS` samples, so polling allocates nothing. Step 4, `reader_ns`, is the caller's.
    pub fn poll(
        &mut self,
        s: &Shared,
        probe: &mut dyn ProcessProbe,
        buf: &mut [f32],
        sink: &mut dyn FnMut(&Chunk<'_>),
    ) -> Status {
        assert!(buf.len() >= CHUNK_FRAMES * MAX_CHANNELS as usize, "scratch buffer too small");
        if !s.has_header() {
            self.desync();
            return Status::Invalid(Problem::NoHeader);
        }
        if s.magic() != MAGIC {
            self.desync();
            return Status::Invalid(Problem::Magic);
        }
        let version = s.version();
        if version != VERSION {
            self.desync();
            return Status::Invalid(Problem::Version(version));
        }
        let snap = match read_snapshot(s) {
            Some(snap) => snap,
            None => {
                // A writer that died mid-update leaves seq odd: still notice that it is gone.
                let pid = s.writer_pid();
                if pid != 0 && !probe.alive(pid) {
                    self.desync();
                    return Status::WriterGone;
                }
                return Status::Busy;
            }
        };
        let max_lag = match validate(&snap, s.len()) {
            Ok(lag) => lag,
            Err(p) => {
                self.desync();
                return Status::Invalid(p);
            }
        };
        if !probe.alive(snap.writer_pid) {
            self.desync();
            return Status::WriterGone;
        }
        if snap.writer_state != WRITER_STATE_WRITING {
            self.desync();
            return Status::Stopped;
        }

        let resync = if !self.synced {
            Some(self.pending.take().unwrap_or(Resync::Start))
        } else if snap.epoch != self.epoch {
            Some(Resync::Epoch)
        } else if (snap.rate, snap.channels, snap.capacity) != (self.rate, self.channels, self.capacity) {
            Some(Resync::Format)
        } else if snap.writer_pid != self.pid {
            Some(Resync::Writer)
        } else if snap.written < self.pos {
            Some(Resync::Backwards)
        } else if snap.written - self.pos > max_lag {
            Some(Resync::Behind { lag: snap.written - self.pos })
        } else {
            None
        };
        if resync.is_some() {
            self.pos = snap.written.saturating_sub(target_frames(snap.rate));
            self.epoch = snap.epoch;
            self.rate = snap.rate;
            self.channels = snap.channels;
            self.capacity = snap.capacity;
            self.pid = snap.writer_pid;
            self.synced = true;
            self.pending = None;
        }

        let ch = snap.channels as usize;
        let mut delivered = 0u64;
        while self.pos < snap.written {
            let n = (snap.written - self.pos).min(CHUNK_FRAMES as u64) as usize;
            let out = &mut buf[..n * ch];
            s.read_frames(snap.capacity, snap.channels, self.pos, n, out);
            // The copy is good only if the writer cannot have reached these slots meanwhile: it publishes after
            // writing, so the slot of `pos` is safe while `written` stays within `max_lag` (its block in flight
            // being under rate/10 frames), and the epoch is the same.
            fence(Ordering::Acquire);
            let w_now = s.written(Ordering::Acquire);
            let e_now = s.epoch(Ordering::Acquire);
            if e_now != snap.epoch || w_now < self.pos || w_now - self.pos > max_lag {
                self.synced = false;
                self.pending = Some(Resync::Overrun);
                break;
            }
            let behind = snap.written - self.pos;
            let ts = snap.time_ns.saturating_sub(frames_to_ns(behind, snap.rate)).max(0) as u64;
            sink(&Chunk {
                samples: out,
                frames: n as u32,
                channels: snap.channels,
                rate: snap.rate,
                timestamp_ns: ts,
                first_frame: self.pos,
                epoch: snap.epoch,
            });
            self.pos += n as u64;
            delivered += n as u64;
        }
        Status::Streaming { frames: delivered, resync }
    }
}
