#Requires -Version 7.0
param([switch]$WithWhisper)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
cargo build --locked --release
if ($LASTEXITCODE -ne 0) { throw 'Minuta build failed.' }
New-Item -ItemType Directory -Force -Path dist | Out-Null
$metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Could not read the Minuta version.' }
$version = $metadata.packages[0].version
$dest = "dist/Minuta-$version.exe"
Copy-Item -LiteralPath 'target/release/minuta.exe' -Destination $dest
if (!(Get-Process -Name Minuta -ErrorAction SilentlyContinue | Where-Object Path -eq (Join-Path $PWD 'dist\Minuta.exe'))) {
    Copy-Item -LiteralPath $dest -Destination 'dist/Minuta.exe'
}
if ($WithWhisper) { & ./whisper.ps1 }
Write-Host (Resolve-Path $dest)
