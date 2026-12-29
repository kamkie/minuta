#Requires -Version 7.0
param([string]$Destination = (Join-Path $PSScriptRoot 'dist/speakers'))
$ErrorActionPreference = 'Stop'
$root = (New-Item -ItemType Directory -Force -Path $Destination).FullName
$python = Join-Path $root 'env/Scripts/python.exe'
if (!(Test-Path -LiteralPath $python)) {
    & uv venv --python 3.12 (Join-Path $root 'env')
    if ($LASTEXITCODE) { throw 'Could not create the local Python 3.12 runtime.' }
}
& uv pip install --python $python --torch-backend cpu 'torch==2.8.0' 'torchaudio==2.8.0' 'whisperx==3.8.6' 'onnxruntime==1.32.0' 'transformers==4.57.6' 'lingua-language-detector==2.1.1' 'nltk==3.10.4' 'numpy==2.6.0'
if ($LASTEXITCODE) { throw 'Could not install the local speaker runtime.' }

function Get-SpeakerAsset($Url, $Name, $Digest) {
    $target = Join-Path $root $Name
    if ((Test-Path -LiteralPath $target) -and (Get-FileHash -LiteralPath $target).Hash -eq $Digest) { return }
    $parent = Split-Path $target
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
    $temp = Join-Path $parent ([guid]::NewGuid().ToString('N') + '.partial')
    try {
        Invoke-WebRequest -Uri $Url -OutFile $temp -TimeoutSec 900
        if ((Get-FileHash -LiteralPath $temp).Hash -ne $Digest) { throw "Checksum mismatch for $Name" }
        [IO.File]::Move($temp, $target, $true)
    } finally {
        if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
    }
}

$nemotron = 'https://huggingface.co/trishtan/nemotron-3-diarization-onnx/resolve/363f3c09898d45cfe3adbded4bf3f09f9ed4383a'
Get-SpeakerAsset "$nemotron/LICENSE" LICENSE '2ab44b68365473c112f5092211a38f231cb23e50de68b75a13369adbd76a74df'
Get-SpeakerAsset "$nemotron/NOTICE" NOTICE '8bbde4543d01c7f2488c7596cab3c31ddf19d7787576493f09b7e2df6627a9b8'
Get-SpeakerAsset "$nemotron/sortformer.onnx" sortformer.onnx 'b87e1ee58d2c57869ed076de064a10971186a4cbcb099df67e8f84b5867fd62f'
Get-SpeakerAsset "$nemotron/sortformer_stream.py" sortformer_stream.py '15a93a8d7c85ad0f8c6091d8550f087e2e1a3e995b762f1110a798d6e324f625'
Get-SpeakerAsset 'https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_resnet34_LM.onnx' embedding.onnx 'ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b'

$en = 'wav2vec2_fairseq_base_ls960_asr_ls960.pth'
Get-SpeakerAsset "https://download.pytorch.org/torchaudio/models/$en" $en '488fd4f16de84438ffc945334278c1b9fb9b7159a806c1080b16111a958c945d'
$pl = 'https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-polish/resolve/6b1cea36bd8bc5f65ec8081667cd9c0207d51970'
Get-SpeakerAsset "$pl/config.json" 'pl/config.json' '819dac7fa3ad7f4c11c15c2ede5f323effc5bcfaa311645a250392b65524c29c'
Get-SpeakerAsset "$pl/preprocessor_config.json" 'pl/preprocessor_config.json' 'ca5999a45e98bb76ea87a461ba28a23ad32a5bb9f733b8e0f6546ff38b6c612d'
Get-SpeakerAsset "$pl/special_tokens_map.json" 'pl/special_tokens_map.json' 'bb7068de1150661a10b55f9e4b12a0e77af8bf91f5e45e1b58afaf1d0e17f675'
Get-SpeakerAsset "$pl/vocab.json" 'pl/vocab.json' 'bf4603ae2fc39fa1e10a633b533c7535d7d6ffeb21181b6200c403264569cd0e'
Get-SpeakerAsset "$pl/pytorch_model.bin" 'pl/pytorch_model.bin' '1bd2a29f3b6093cc7a0f9ad39d56b5b11ae00f588878035e117e379dd3c204a6'
Get-SpeakerAsset 'https://raw.githubusercontent.com/nltk/nltk_data/gh-pages/packages/tokenizers/punkt_tab.zip' 'punkt_tab.zip' 'e57f64187974277726a3417ca6f181ec5403676c717672eef6a748a7b20e0106'
Expand-Archive -LiteralPath (Join-Path $root 'punkt_tab.zip') -DestinationPath (Join-Path $root 'nltk/tokenizers') -Force
Write-Output "Nemotron 3 and WhisperX installed in $root"
