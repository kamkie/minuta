$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$dir = Join-Path $PWD '_scratch/speech'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$voice = New-Object -ComObject SAPI.SpVoice
$voice.Voice = $voice.GetVoices('Language=415').Item(0)
$stream = New-Object -ComObject SAPI.SpFileStream
$stream.Format.Type = 18
$stream.Open((Join-Path $dir 'audio.wav'), 3, $false)
try {
    $voice.AudioOutputStream = $stream
    $null = $voice.Speak('Dzień dobry, dzisiaj rozmawiamy o planie projektu. Kolejne spotkanie odbędzie się w piątek.')
} finally { $stream.Close() }
cargo test --locked --release whisper::tests::polish_fixture -- --ignored --nocapture
exit $LASTEXITCODE
