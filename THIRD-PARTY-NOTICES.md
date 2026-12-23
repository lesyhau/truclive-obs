# Third-party notices

truclive-obs is Copyright (C) 2026 Le Sy Hau and licensed under the GNU General Public License, version 2 or
(at your option) any later version (LICENSE). The plugin DLL also contains, or relies on, the following.

## Rust standard library (statically linked)

The DLL is written in Rust and contains parts of the Rust standard library (`core`, `alloc`, `std`,
`panic_unwind` and the crates they build on, among them `hashbrown`, `compiler_builtins`, `rustc-demangle`,
`addr2line`, `gimli`, `object`, `miniz_oxide`, `adler2`, `memchr` and `cfg-if`). Copyright: The Rust Project
Developers (see https://thanks.rust-lang.org) and the authors named in the file below. They are licensed under
the Apache License 2.0 or the MIT license, at the licensee's option; truclive-obs uses them under the MIT
license. Exceptions: the Unicode tables in `core` are under the Unicode License v3, and the parts of LLVM's
compiler-rt in `compiler_builtins` under the Apache License 2.0 with LLVM exception.

The exact list for the toolchain the DLL was built with is RUST-STD-COPYRIGHT.html, next to the DLL in the
plugin folder (build.ps1 copies it from the toolchain's share/doc/rust/COPYRIGHT-library.html).

The MIT license:

    Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
    documentation files (the "Software"), to deal in the Software without restriction, including without
    limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
    the Software, and to permit persons to whom the Software is furnished to do so, subject to the following
    conditions:

    The above copyright notice and this permission notice shall be included in all copies or substantial
    portions of the Software.

    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
    LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO
    EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN
    AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
    OR OTHER DEALINGS IN THE SOFTWARE.

## OBS Studio (not included)

The plugin calls libobs (obs.dll), part of OBS Studio, Copyright (C) Lain Bailey and the OBS Studio
contributors, licensed under the GNU General Public License, version 2 or later
(https://github.com/obsproject/obs-studio). obs.dll is not distributed with the plugin; the plugin declares the
few libobs types and functions it uses itself (crates/truclive-obs/src/obs.rs), following the OBS Studio
33.0.1 headers.

## Microsoft Visual C++ runtime (not included)

Like obs.dll itself, the DLL uses the Visual C++ runtime (VCRUNTIME140.dll) and the Universal C Runtime that
is part of Windows. Neither is distributed with the plugin: OBS Studio's installer provides the first, and
obs.dll has it loaded before any plugin.
