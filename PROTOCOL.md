# Truc Live stream, shared-memory protocol, version 1

Truc Live's engine (studio-engine.exe) writes the stream mix here; the "Truc Live" OBS audio source reads it. Both run
in the same Windows session.

- **Name:** the file mapping `Local\TrucLiveStream.v1`. Created by the engine (CreateFileMappingW over the paging file)
  while the stream's destination is OBS, and kept for as long as the engine runs that way. The reader opens it
  (OpenFileMappingW, FILE_MAP_READ | FILE_MAP_WRITE, since it writes its heartbeat) and retries every second while it
  does not exist.
- **Size:** 4096-byte header, then `capacity * channels * 4` bytes of samples.
- **Byte order:** little-endian. Every field is naturally aligned.

## Header

| Offset | Type | Field | Meaning |
|---|---|---|---|
| 0 | 4 bytes | magic | ASCII `TLIV` |
| 4 | u32 | version | 1 |
| 8 | u32 | rate | sample rate, Hz |
| 12 | u32 | channels | 2 (interleaved stereo) |
| 16 | u32 | capacity | frames in the ring; a power of two (32768) |
| 20 | u32 | seq | seqlock: the writer makes it odd, updates `written` and `time_ns`, then makes it even again |
| 24 | u64 | written | frames written in total in this epoch |
| 32 | i64 | time_ns | when frame number `written` (the next one) is due on the stream's timeline: QueryPerformanceCounter in nanoseconds, the clock OBS's os_gettime_ns uses on Windows |
| 40 | u64 | epoch | changes whenever the writer starts anew or changes rate; a reader that sees a new epoch starts again from the newest frames |
| 48 | u32 | writer_pid | the engine's process id |
| 52 | u32 | writer_state | 1 while writing; 0 when stopped (the reader outputs nothing then) |
| 56 | i64 | reader_ns | written by the reader each time it reads (QPC ns), so Truc Live can say "OBS is receiving" (fresh within 2 s) |
| 64 | - | reserved | zero up to 4096 |
| 4096 | f32[] | samples | frame `i` at index `(i mod capacity) * channels` |

## Writer

1. Write the new frames into the ring.
2. Publish them: `seq += 1` (odd), set `written += n` and `time_ns`, `seq += 1` (even), with release ordering.

`time_ns` is the QPC time at which the frames just written are "on air". The stream may lag the headphones; mic and
backing are already in step inside the frames.

## Reader

1. Read `seq`; if it is odd, retry. Read `written`, `time_ns`, `epoch`, then `seq` again; retry if it changed.
2. Keep its own position. If the epoch changed, or it fell more than `capacity - rate/10` frames behind, start again at
   `written - target`, with `target` about 40 ms.
3. Hand frames `[pos, written)` to OBS with timestamp `time_ns - (written - pos) * 1e9 / rate`.
4. Write `reader_ns`.
