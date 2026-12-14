#Requires -Version 7.0
param([switch]$WithWhisper)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
cargo build --locked --release
if ($LASTEXITCODE -ne 0) { throw 'Kompilacja nie powiodła się' }
New-Item -ItemType Directory -Force -Path dist | Out-Null
$version = (Get-Content -Raw tauri.conf.json | ConvertFrom-Json).version
$dest = "dist/Minuta-$version.exe"
Copy-Item -LiteralPath 'target/release/minuta.exe' -Destination $dest
if (!(Get-Process -Name Minuta -ErrorAction SilentlyContinue | Where-Object Path -eq (Join-Path $PWD 'dist\Minuta.exe'))) {
    Copy-Item -LiteralPath $dest -Destination 'dist/Minuta.exe'
}
if ($WithWhisper) { & ./whisper.ps1 }
Write-Host (Resolve-Path $dest)
