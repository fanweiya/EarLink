[CmdletBinding()]
param(
    [switch]$Unsigned,
    [switch]$SignLocally
)

$ErrorActionPreference = 'Stop'
if ($Unsigned.IsPresent -eq $SignLocally.IsPresent) {
    throw '请选择一种构建方式。试包使用 -Unsigned，原发布账户离线签名使用 -SignLocally。'
}
if ($SignLocally -and ($env:CI -or $env:GITHUB_ACTIONS)) {
    throw 'CI 构建只允许 -Unsigned，正式签名由独立的 GitHub 托管任务执行。'
}
$ProgressPreference = 'SilentlyContinue'
Set-Location -LiteralPath $PSScriptRoot

function Invoke-CargoBuildStep {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed ($LASTEXITCODE)" }
}

# Preserve the original donationware archive, including its license and signature.
$zip = Join-Path $PSScriptRoot 'vendor\VBCABLE_Driver_Pack46.zip'
New-Item -ItemType Directory -Path 'vendor','dist' -Force | Out-Null
if (-not (Test-Path -LiteralPath $zip)) {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -UseBasicParsing -Uri 'https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip' -OutFile $zip -TimeoutSec 90
}
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne 'BC44E8974191A5A2427D6C979E2DAB08DBB09925F3F435DFA2F0BA3E45B6EB90') {
    throw 'Unexpected VB-CABLE archive. Check the upstream package before building.'
}

# Do not publish developer-specific source and PDB paths in the installer.
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    '-Clink-arg=/PDBALTPATH:%_PDB%'
    "--remap-path-prefix=$env:USERPROFILE=profile"
    if ($env:CARGO_HOME) { "--remap-path-prefix=$env:CARGO_HOME=cargo" }
    if ($env:RUSTUP_HOME) { "--remap-path-prefix=$env:RUSTUP_HOME=rustup" }
    if ($env:CARGO_TARGET_DIR) { "--remap-path-prefix=$([IO.Path]::GetFullPath($env:CARGO_TARGET_DIR))=target" }
    "--remap-path-prefix=$PSScriptRoot=EarLink"
) -join [char]31
$meta = Invoke-CargoBuildStep metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
$binary = Join-Path $meta.target_directory 'release\earlink.exe'
$setup = Join-Path $PSScriptRoot 'dist\EarLink-Setup.exe'
Invoke-CargoBuildStep test --release --locked
Invoke-CargoBuildStep build --release --locked
$image = [IO.File]::ReadAllBytes($binary)
foreach ($encoding in @([Text.Encoding]::ASCII, [Text.Encoding]::Unicode)) {
    if ($encoding.GetString($image).Contains($env:USERPROFILE)) {
        throw 'Local user path found in the release image.'
    }
}
if ($Unsigned) {
    Copy-Item -LiteralPath $binary -Destination 'dist\EarLink-local.exe' -Force
    Write-Output 'Local unsigned build only. Do not distribute this build as an update.'
    return
}
Invoke-CargoBuildStep run --release --locked --example publisher -- sign $binary $setup
Invoke-CargoBuildStep run --release --locked --example publisher -- verify $setup
$hash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath 'dist\SHA256SUMS.txt' -Value "$hash  EarLink-Setup.exe" -Encoding ascii
Write-Output "Release package: $setup"
