$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$folder = Join-Path $env:LOCALAPPDATA ("EarLink\VB-CABLE-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $folder | Out-Null
$zip = Join-Path $folder 'VB-CABLE.zip'
if ($env:EARLINK_VB_ZIP) {
    Copy-Item -LiteralPath $env:EARLINK_VB_ZIP -Destination $zip
} else {
    Invoke-WebRequest -UseBasicParsing -Uri 'https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip' -OutFile $zip -TimeoutSec 45
}
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne 'BC44E8974191A5A2427D6C979E2DAB08DBB09925F3F435DFA2F0BA3E45B6EB90') {
    throw 'Unexpected driver package'
}
Expand-Archive -LiteralPath $zip -DestinationPath $folder
$exe = Join-Path $folder 'VBCABLE_Setup_x64.exe'
if ((Get-AuthenticodeSignature -LiteralPath $exe).Status -ne 'Valid') {
    throw 'Invalid installer signature'
}
Start-Process -FilePath $exe -WorkingDirectory $folder -Verb RunAs
