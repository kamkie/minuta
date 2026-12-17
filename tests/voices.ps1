#Requires -Version 7.0
param([Parameter(Mandatory)][string]$HomeDir)
$ErrorActionPreference='Stop'
$env:MINUTA_TEST_HOME=(Resolve-Path -LiteralPath $HomeDir).Path
Set-Location (Split-Path $PSScriptRoot)
$root=Join-Path $PWD ('_scratch/voices-'+[guid]::NewGuid().ToString('N'))
git check-ignore -q -- "$root/0.wav"
if ($LASTEXITCODE) { throw 'Expected an ignored fixture location.' }
$env:MINUTA_VOICE_FIXTURE=(New-Item -ItemType Directory -Path $root).FullName
$voice=New-Object -ComObject SAPI.SpVoice
$voices=$voice.GetVoices('Language=809')
$english=$voice.GetVoices('Language=409')
$phrases=@('Welcome back everyone. Today we need to discuss the design of the new application.','Thanks for the introduction. I would like to start with the plan for this Friday.','Let us go over the testing schedule before we decide when to publish the next version.','We have time to check the remaining issues and share our findings with the team.')
if (!$voices.Count -or !$english.Count) { throw 'Install SAPI voices for UK and US English.' }
for($i=0;$i -lt 4;$i++){
 $voice.Voice=if($i%2 -eq 0){$voices.Item(0)}else{$english.Item(0)}
 $stream=New-Object -ComObject SAPI.SpFileStream
 $stream.Format.Type=26
 $stream.Open((Join-Path $root "$i.wav"),3,$false)
 try{$voice.AudioOutputStream=$stream; $null=$voice.Speak($phrases[$i])}finally{$stream.Close()}
}
cargo test --locked --release voices::tests::live_fixture -- --ignored --nocapture
exit $LASTEXITCODE
