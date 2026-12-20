#Requires -Version 7.0
param([switch]$WithWhisper, [switch]$PassThru)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
cargo build --locked --release
if ($LASTEXITCODE -ne 0) { throw 'Minuta build failed.' }
New-Item -ItemType Directory -Force -Path dist | Out-Null
$metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Could not locate the Minuta build.' }
$exe = Get-Item -LiteralPath (Join-Path $metadata.target_directory 'release/minuta.exe')
$version = $exe.VersionInfo.ProductVersion
if (!$version -or $version -cne $exe.VersionInfo.FileVersion) { throw 'Invalid Minuta version resources.' }
$dest = "dist/Minuta-$version.exe"
Copy-Item -LiteralPath $exe.FullName -Destination $dest
if (!(Get-Process -Name Minuta -ErrorAction SilentlyContinue | Where-Object Path -eq (Join-Path $PWD 'dist\Minuta.exe'))) {
    Copy-Item -LiteralPath $dest -Destination 'dist/Minuta.exe'
}
if ($WithWhisper) { & ./whisper.ps1 }
Write-Host (Resolve-Path $dest)
if ($PassThru) { Get-Item -LiteralPath $dest }
