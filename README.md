# truclive-obs

An OBS Studio plugin that adds one audio source, **Trúc Live**. It plays the stream mix of Trúc Live, the
Windows app for recording and livestreaming flute and voice by Le Sy Hau: your microphone with its effects and
the backing track, already mixed and in step, on the stream's own timeline.

The plugin needs Trúc Live, with the stream sent to OBS. On its own it stays silent.

## Requirements

- Windows 10 or 11, 64-bit
- OBS Studio 30 or later, 64-bit
- Trúc Live, running on the same PC and the same Windows account

## Install by hand

1. Close OBS Studio.
2. Download `truclive-obs-<version>-windows-x64.zip` and extract it. It holds one folder, `truclive-obs`.
3. Copy that folder into `C:\ProgramData\obs-studio\plugins\` (create the `plugins` folder if it is missing).
   You should end up with:

   ```
   C:\ProgramData\obs-studio\plugins\truclive-obs\truclive-obs.dll
   C:\ProgramData\obs-studio\plugins\truclive-obs\bin\64bit\truclive-obs.dll
   ```

   OBS Studio 33 and later load the first file; OBS Studio 30 to 32 load the second. Keep both.
4. Start OBS Studio. In **Sources**, click **+** and choose **Trúc Live**.

For a portable OBS Studio 33 or later, copy the folder into the `plugins` folder at the root of the portable
installation instead; portable OBS ignores `C:\ProgramData`.

To uninstall, close OBS Studio and delete `C:\ProgramData\obs-studio\plugins\truclive-obs`.

## Using it

- Add the source once. It waits for Trúc Live and starts playing when Trúc Live streams to OBS; it is silent
  while Trúc Live is closed or not streaming.
- Trúc Live's stream already contains the backing track. Do not also capture Trúc Live's sound with another
  OBS source (Desktop Audio, Application Audio Capture), or it plays twice.
- After a crash, OBS Studio may offer Safe Mode, which starts without third-party plugins. In OBS Studio 32 and
  later, **Tools > Plugin Manager** turns the plugin on and off.
- The OBS log (**Help > Log Files**) has the plugin's lines, prefixed `[truclive-obs]`.

## How it works

Trúc Live writes the stream mix into a shared-memory ring, `Local\TrucLiveStream.v1`; the plugin reads it.
[PROTOCOL.md](PROTOCOL.md) is the specification both follow. The plugin opens the ring (trying again every
second while it does not exist), reads it every 5 ms, and hands OBS each new frame stamped with the moment
Trúc Live says it is on air, so OBS keeps it in sync with everything else. It writes a heartbeat into the ring
so Trúc Live can show that OBS is receiving. Trúc Live and the plugin share nothing else: no code, no library.

Where PROTOCOL.md leaves room, the reader does this:

- It reads `rate`, `channels`, `capacity`, `writer_pid` and `writer_state` inside the seqlock too, and starts
  again from the newest frames when any of the first four changes, or `written` goes back, even without a new
  epoch.
- It outputs nothing while `writer_pid` is 0, and lets go of the mapping when that process has exited.
- After copying frames it checks `written` again and drops the copy if the writer could have reached those
  slots meanwhile (more than `capacity - rate/10` frames ahead), then starts again.
- OBS uses a source's timestamps only within 2 seconds of the present (`MAX_TS_VAR` in libobs); further off, it
  plays the audio as it arrives. A stream delay must stay under that.

## Building

You need the Rust toolchain (stable, `x86_64-pc-windows-msvc`) and the Visual Studio Build Tools (for the MSVC
linker). Neither OBS Studio's sources nor its SDK are needed: the plugin declares the few libobs functions it
uses itself and imports them from `obs.dll` at load time.

```
.\build.ps1            # builds dist\truclive-obs\ and dist\truclive-obs-<version>-windows-x64.zip
.\build.ps1 -Test      # runs the reader's tests first
.\build.ps1 -Check     # also checks the DLL's exports and imports with dumpbin
```

The source is in two crates:

- `crates/truclive-stream` reads the protocol: the seqlock, the ring, epochs, timestamps, the reader thread.
  It does not depend on OBS; `cargo test -p truclive-stream` tests it against a test writer.
- `crates/truclive-obs` is the plugin: the module entry points and the source, feeding what the reader
  hands it to `obs_source_output_audio`.

Two tools check the plugin against OBS itself:

- `tools/obs-harness` loads the built DLL into libobs (OBS Studio's own `obs.dll`, without its window), creates
  the source, writes known frames into the ring and checks that they come out of the source in order and on
  time. Run it with OBS Studio's `bin\64bit` folder on `PATH`, given the DLL
  (`target\release\obs-harness.exe dist\truclive-obs\truclive-obs.dll`) or a folder of plugin folders
  (`target\release\obs-harness.exe dist`), which it searches as OBS Studio 33 searches
  `C:\ProgramData\obs-studio\plugins`. It uses the real ring name and refuses to run while Trúc Live is
  streaming to OBS.
- `tools/layout-check.c` prints the struct layouts of OBS Studio's headers, to compare with the ones the plugin
  declares (instructions in the file).

## License

Copyright (C) 2026 Le Sy Hau.

truclive-obs is free software: you can redistribute it and/or modify it under the terms of the GNU General
Public License as published by the Free Software Foundation, either version 2 of the License, or (at your
option) any later version. See [LICENSE](LICENSE) and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

Trúc Live itself is a separate program under its own license; it only shares audio with this plugin through
the shared memory described in PROTOCOL.md.

## Contact

Le Sy Hau, le.sy.hau@outlook.com
