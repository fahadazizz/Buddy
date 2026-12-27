# Builds Buddy and its setup program: target\BuddySetup.exe, the one file to
# give to people. Needs Rust (https://rustup.rs) and Microsoft's C++ build
# tools.
#
#   powershell -ExecutionPolicy Bypass -File package.ps1
$ErrorActionPreference = 'Stop'
$cargo = 'cargo'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
}
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$env:CARGO_ENCODED_RUSTFLAGS = @(
    # Microsoft's C runtime goes inside: a fresh Windows doesn't have it.
    '-Ctarget-feature=+crt-static'
    # The programs name the source files they were made from, but not the
    # folders of the person who built them.
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$PSScriptRoot=buddy"
) -join [char]0x1f
Push-Location $PSScriptRoot
try {
    & $cargo build --release --locked -p buddy-app
    if ($LASTEXITCODE -ne 0) { throw 'Buddy did not build; the messages above say why.' }
    $env:BUDDY_PROGRAMS = Join-Path $PSScriptRoot 'target\release'
    & $cargo build --release --locked -p buddy-setup
    if ($LASTEXITCODE -ne 0) { throw 'The setup did not build; the messages above say why.' }
    Copy-Item 'target\release\BuddySetup.exe' 'target\BuddySetup.exe' -Force
    $size = [math]::Round((Get-Item 'target\BuddySetup.exe').Length / 1MB, 1)
    Write-Host "Ready: $(Join-Path $PSScriptRoot 'target\BuddySetup.exe') ($size MB)"
} finally {
    $env:BUDDY_PROGRAMS = $null
    $env:CARGO_ENCODED_RUSTFLAGS = $null
    Pop-Location
}
