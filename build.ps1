<#
.SYNOPSIS
  Builds truclive-obs and lays it out as an OBS Studio plugin folder in dist\.

.DESCRIPTION
  dist\truclive-obs\                       the plugin folder, copied whole into C:\ProgramData\obs-studio\plugins\
    truclive-obs.dll                       where OBS Studio 33 and later look
    bin\64bit\truclive-obs.dll             where OBS Studio 30 to 32 look (33 skips it when the one above loads)
    LICENSE.txt, THIRD-PARTY-NOTICES.txt, RUST-STD-COPYRIGHT.html
  dist\truclive-obs-<version>-windows-x64.zip   the same folder, zipped

  -Test runs the reader's tests first. -Check verifies with dumpbin (Visual Studio Build Tools) that the DLL
  exports the module entry points OBS looks for and imports nothing but obs.dll, Windows system DLLs and the
  Visual C++ runtime that obs.dll itself loads (VCRUNTIME140.dll, the Universal CRT).
#>
param([switch]$Test, [switch]$Check)

# Native tools (cargo) report progress on stderr; only their exit codes count as failures.
$ErrorActionPreference = 'Continue'
$PSDefaultParameterValues['*:ErrorAction'] = 'Stop'
Set-Location $PSScriptRoot

if ($Test) {
    cargo test -p truclive-stream
    if ($LASTEXITCODE -ne 0) { throw 'tests failed' }
}

cargo build --release -p truclive-obs
if ($LASTEXITCODE -ne 0) { throw 'build failed' }

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$built = Join-Path $PSScriptRoot 'target\release\truclive_obs.dll'
$dist = Join-Path $PSScriptRoot 'dist'
$plugin = Join-Path $dist 'truclive-obs'

if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force (Join-Path $plugin 'bin\64bit') | Out-Null
Copy-Item $built (Join-Path $plugin 'truclive-obs.dll')
Copy-Item $built (Join-Path $plugin 'bin\64bit\truclive-obs.dll')
Copy-Item LICENSE (Join-Path $plugin 'LICENSE.txt')
Copy-Item THIRD-PARTY-NOTICES.md (Join-Path $plugin 'THIRD-PARTY-NOTICES.txt')
# The Rust standard library's notices, for the exact toolchain the DLL was built with.
$rustCopyright = Join-Path (rustc --print sysroot) 'share\doc\rust\COPYRIGHT-library.html'
if (-not (Test-Path $rustCopyright)) { throw "missing $rustCopyright (install the rust-docs component)" }
Copy-Item $rustCopyright (Join-Path $plugin 'RUST-STD-COPYRIGHT.html')

$zip = Join-Path $dist "truclive-obs-$version-windows-x64.zip"
Compress-Archive -Path $plugin -DestinationPath $zip

if ($Check) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    $dumpbin = Get-ChildItem (Join-Path $vs 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe') | Select-Object -Last 1
    if (-not $dumpbin) { throw 'dumpbin not found' }
    $dll = Join-Path $plugin 'truclive-obs.dll'

    $exports = & $dumpbin.FullName /nologo /exports $dll | Select-String '^\s+\d+\s+[0-9A-F]+\s+[0-9A-F]+\s+(\S+)' |
        ForEach-Object { $_.Matches[0].Groups[1].Value }
    foreach ($name in 'obs_module_load', 'obs_module_set_pointer', 'obs_module_ver') {
        if ($exports -notcontains $name) { throw "missing export $name" }
    }
    $deps = & $dumpbin.FullName /nologo /dependents $dll | Select-String '^\s+(\S+\.dll)\s*$' |
        ForEach-Object { $_.Matches[0].Groups[1].Value.ToLowerInvariant() }
    $allowed = 'obs.dll', 'kernel32.dll', 'ntdll.dll', 'vcruntime140.dll'
    $other = $deps | Where-Object { ($allowed -notcontains $_) -and ($_ -notlike 'api-ms-win-*') }
    if ($other) { throw "unexpected imports: $($other -join ', ')" }
    Write-Host "exports: $($exports -join ', ')"
    Write-Host "imports: $(($deps | Sort-Object -Unique) -join ', ')"
}

Write-Host "built $plugin"
Write-Host "zipped $zip"
