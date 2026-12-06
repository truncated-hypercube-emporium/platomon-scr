# Build platomon's installer, dist\platomon-setup.exe: one program carrying
# the screensaver, its settings, the metrics daemon, the terminal monitor,
# the sensor service and its PawnIO modules (dist\IntelMSR.bin and
# dist\LpcIO.bin, from https://github.com/namazso/PawnIO.Modules/releases).
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-setup.ps1
#
# Run dist\platomon-setup.exe to install (it asks for administrator rights),
# "platomon-setup uninstall" (or Settings > Apps) to remove.

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    & (Join-Path $PSScriptRoot 'build-scr.ps1')
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
    cargo build --release --bin platomon
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
    Copy-Item (Join-Path $target 'release\platomon.exe') (Join-Path $root 'dist\platomon.exe') -Force
    foreach ($m in 'IntelMSR.bin', 'LpcIO.bin') {
        if (-not (Test-Path (Join-Path $root "dist\$m"))) { throw "dist\$m is missing: get it from https://github.com/namazso/PawnIO.Modules/releases" }
    }
    $env:PLATOMON_DIST = Join-Path $root 'dist'
    cargo build --release -p platomon-setup
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
    $out = Join-Path $root 'dist\platomon-setup.exe'
    Copy-Item (Join-Path $target 'release\platomon-setup.exe') $out -Force
    Write-Host "built $out ($([math]::Round((Get-Item $out).Length / 1MB, 1)) MB)"
}
finally {
    Pop-Location
}
