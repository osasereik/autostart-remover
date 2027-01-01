<#
.SYNOPSIS
    Builds Autostart Manager. Wraps `cargo` so the MinGW tools Rust's GNU
    toolchain needs (dlltool, as) are on PATH.

.EXAMPLE
    .\build.ps1                 # debug build
    .\build.ps1 --release       # release build -> target\release\autostart-manager.exe
    .\build.ps1 run --release   # build and launch
    .\build.ps1 test            # run unit tests
    .\build.ps1 package         # release build, then copy to dist\ as installer + portable exe
#>
param([Parameter(ValueFromRemainingArguments = $true)][string[]]$CargoArgs)

$ErrorActionPreference = 'Stop'

# Rust's x86_64-pc-windows-gnu toolchain ships dlltool but not the assembler it
# calls, so point PATH at a full MinGW-w64 install. WinLibs (winget id
# BrechtSanders.WinLibs.POSIX.UCRT) installs to %LOCALAPPDATA%\winlibs by default.
$candidates = @(
    "$env:LOCALAPPDATA\winlibs\mingw64\bin",
    "C:\mingw64\bin",
    "C:\msys64\mingw64\bin",
    "C:\msys64\ucrt64\bin"
)
$mingw = $candidates | Where-Object { Test-Path "$_\dlltool.exe" } | Select-Object -First 1
if ($mingw) {
    $env:PATH = "$mingw;$env:PATH"
} elseif (-not (Get-Command dlltool.exe -ErrorAction SilentlyContinue)) {
    Write-Warning "No MinGW-w64 found. Install one with: winget install BrechtSanders.WinLibs.POSIX.UCRT"
}

# "package": release build, then dist\AutostartManager-Setup.exe (the same program;
# an .exe with "setup" in its name runs the install step) and a portable copy.
if ($CargoArgs -and $CargoArgs[0] -eq 'package') {
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $dist = Join-Path $PSScriptRoot 'dist'
    New-Item -ItemType Directory -Force $dist | Out-Null
    $exe = Join-Path $PSScriptRoot 'target\release\autostart-manager.exe'
    Copy-Item $exe (Join-Path $dist 'AutostartManager-Setup.exe') -Force
    Copy-Item $exe (Join-Path $dist 'autostart-manager.exe') -Force
    Write-Host "Packaged to $dist"
    exit 0
}

if (-not $CargoArgs -or $CargoArgs[0].StartsWith('-')) {
    $CargoArgs = @('build') + $CargoArgs
}
& cargo @CargoArgs
exit $LASTEXITCODE
