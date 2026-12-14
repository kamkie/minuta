#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
cargo build --locked --release
if ($LASTEXITCODE -ne 0) { throw 'Kompilacja nie powiodła się' }
New-Item -ItemType Directory -Force -Path dist | Out-Null
Copy-Item -LiteralPath 'target/release/minuta.exe' -Destination 'dist/Minuta.exe'
