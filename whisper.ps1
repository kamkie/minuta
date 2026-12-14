#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$runtime = Join-Path $PSScriptRoot 'dist/whisper'
New-Item -ItemType Directory -Force -Path $runtime, 'target' | Out-Null
function Get-VerifiedDownload($Url, $Path, $Sha256) {
    if ((Test-Path -LiteralPath $Path) -and (Get-FileHash $Path).Hash -eq $Sha256) { return }
    & curl.exe -fsSL --connect-timeout 20 --max-time 900 -o "$Path.partial" $Url
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash "$Path.partial").Hash -ne $Sha256) {
        throw "Błąd pobierania lub niezgodna suma SHA256 pliku $Path"
    }
    [IO.File]::Move("$Path.partial", $Path, $true)
}
$zip = Join-Path $PSScriptRoot 'target/whisper-b5130.zip'
Get-VerifiedDownload 'https://github.com/ggml-org/whisper.cpp/releases/download/b5130/whisper-bin-x64.zip' $zip 'f9ec6c52a2e949b62ab51fa21d0d497958f9e41c3010c157c4e42932d5316f3c'
$archive = [IO.Compression.ZipFile]::OpenRead($zip)
try {
    foreach ($entry in $archive.Entries) {
        if ($entry.Name -eq 'whisper-cli.exe' -or $entry.Name -like '*.dll') {
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $runtime $entry.Name), $true)
        }
    }
} finally { $archive.Dispose() }
Get-VerifiedDownload 'https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin' "$runtime/model.bin" 'ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb'
