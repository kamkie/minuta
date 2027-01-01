#Requires -Version 7.0
param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$directory = (New-Item -ItemType Directory -Path $Destination).FullName
$voice = New-Object -ComObject SAPI.SpVoice

function New-SpeechSpan($Id, $Start, $Channel, $Language, $Text) {
    $lcid = if ($Language -eq 'pl') { '415' } elseif ($Channel -eq 'mic') { '809' } else { '409' }
    $voice.Voice = $voice.GetVoices("Language=$lcid").Item(0)
    $stream = New-Object -ComObject SAPI.SpFileStream
    $stream.Format.Type = 26 # 24 kHz mono PCM16
    $stream.Open((Join-Path $directory "$Id.wav"), 3, $false)
    try {
        $voice.AudioOutputStream = $stream
        $null = $voice.Speak($Text)
        $duration = [int][Math]::Floor($stream.Seek(0, 1) / 48)
    } finally { $stream.Close() }
    return @{
        id=$Id; meeting='demo'; split='tune'; kind='synthetic'; wav="$Id.wav"
        origin_ms=$Start; start_ms=$Start; end_ms=($Start + $duration); channel=$Channel
        speaker=$voice.Voice.GetDescription(); language=$Language; text=$Text
    }
}

$opening = New-SpeechSpan 'opening' 0 'system' 'pl' 'Wróćmy do spotkania.'
$question = New-SpeechSpan 'question' $opening.end_ms 'mic' 'en' 'What happened?'
$question.switch_from = 'pl'
$answer = New-SpeechSpan 'answer' $question.end_ms 'system' 'en' 'Sure.'
$answer.first_reply = $true
$back = New-SpeechSpan 'back' $answer.end_ms 'system' 'pl' 'Zacznijmy od początku.'
$back.switch_from = 'en'
@{ version=1; spans=@($opening, $question, $answer, $back) } |
    ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8 -LiteralPath (Join-Path $directory 'fixture.json')
