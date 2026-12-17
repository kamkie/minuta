#Requires -Version 7.0
param([string]$Destination = (Join-Path $PSScriptRoot 'dist/pyannote'))
$ErrorActionPreference = 'Stop'
$root = (New-Item -ItemType Directory -Force -Path $Destination).FullName
$python = Join-Path $root 'env/Scripts/python.exe'
if (!(Test-Path -LiteralPath $python)) {
    & py -3.12 -m venv (Join-Path $root 'env')
    if ($LASTEXITCODE) { throw 'Install Python 3.12 x64 with the Windows Python launcher.' }
}
& $python -I -m pip install --only-binary=:all: --disable-pip-version-check 'numpy==2.3.5' 'onnxruntime==1.23.2' 'sherpa-onnx==1.12.29'
if ($LASTEXITCODE) { throw 'Could not install the local speaker runtime.' }

function Get-VoiceModel($Url, $Name, $Sha256) {
    $path = Join-Path $root $Name
    if ((Test-Path -LiteralPath $path) -and (Get-FileHash -LiteralPath $path).Hash -eq $Sha256) { return }
    & curl.exe -fsSL --connect-timeout 20 --max-time 300 -o "$path.partial" $Url
    if ($LASTEXITCODE -or (Get-FileHash -LiteralPath "$path.partial").Hash -ne $Sha256) {
        throw "Download failed or SHA-256 mismatch for $Name"
    }
    [IO.File]::Move("$path.partial", $path, $true)
}
$repo = 'https://github.com/k2-fsa/sherpa-onnx/releases/download'
Get-VoiceModel "$repo/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2" 'segmentation.tar.bz2' '24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488'
& tar.exe -xf (Join-Path $root 'segmentation.tar.bz2') -C $root --strip-components 1 'sherpa-onnx-pyannote-segmentation-3-0/model.onnx' 'sherpa-onnx-pyannote-segmentation-3-0/LICENSE'
if ($LASTEXITCODE -or (Get-FileHash -LiteralPath (Join-Path $root 'model.onnx')).Hash -ne '220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079') {
    throw 'Could not verify the pyannote model.'
}
Get-VoiceModel "$repo/speaker-recongition-models/wespeaker_en_voxceleb_resnet34_LM.onnx" 'embedding.onnx' 'ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b'
Write-Output "Speaker models installed in $root"
