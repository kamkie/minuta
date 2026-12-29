#Requires -Version 7.0
param([string]$Destination = (Join-Path $PSScriptRoot 'dist/cohere'))
$ErrorActionPreference = 'Stop'
$root = (New-Item -ItemType Directory -Force -Path $Destination).FullName
function Get-SpeechAsset($Url, $Name, $Digest) {
    $path = Join-Path $root $Name
    if ((Test-Path -LiteralPath $path) -and (Get-FileHash -LiteralPath $path).Hash -eq $Digest) { return }
    $temp = Join-Path $root ([guid]::NewGuid().ToString('N') + '.partial')
    try {
        & curl.exe -fsSL --connect-timeout 20 --speed-limit 1024 --speed-time 60 -o $temp $Url
        if ($LASTEXITCODE -or (Get-FileHash -LiteralPath $temp).Hash -ne $Digest) { throw "Download or checksum failed for $Name" }
        [IO.File]::Move($temp, $path, $true)
    } finally {
        if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
    }
}

$release = 'https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0'
$archive = 'transcribe-native-0.6.0-windows-x86_64-cpu-vulkan.tar.gz'
$wheel = 'transcribe_cpp-0.6.0-py3-none-any.whl'
Get-SpeechAsset "$release/$archive" $archive 'd30604227513b5b6545544940806379b5d4e2349efd47265d4db6611cdab453f'
Get-SpeechAsset "$release/$wheel" $wheel 'ff3d52a1ae704163a5340ff19c92842b8a9906ca44e1d87e4c5c2178b596d85f'
& tar.exe -xzf (Join-Path $root $archive) -C $root
if ($LASTEXITCODE) { throw 'Cannot extract transcribe.cpp' }
$python = Join-Path $root 'env/Scripts/python.exe'
if (!(Test-Path -LiteralPath $python)) {
    & uv venv --python 3.13 (Join-Path $root 'env')
    if ($LASTEXITCODE) { throw 'Cannot create Python environment' }
}
& uv pip install --python $python 'numpy==2.4.3' (Join-Path $root $wheel)
if ($LASTEXITCODE) { throw 'Cannot install the transcription runtime' }
$models = 'https://huggingface.co/handy-computer'
Get-SpeechAsset "$models/smart-turn-v3.2-gguf/resolve/c298dfe77553dc2f15a2b2ffee6d256abf96e82a/smart-turn-v3.2-F32.gguf" 'turn.gguf' '7c3d8410ed81d11380e47eb8bde21b8277573f36827f09ed841b62cce9e4135d'
Get-SpeechAsset "$models/cohere-transcribe-2.0-gguf/resolve/c5ee570b152bafdede71a08da15a10526d889209/cohere-transcribe-2.0-Q8_0.gguf" 'cohere.gguf' '5541edf296d1c2eac72aa299d653ad750dc1161c8986e1a3df560c3f1507d9ca'
Write-Output "Cohere Transcribe 2 and Smart Turn 3.2 installed in $root"
