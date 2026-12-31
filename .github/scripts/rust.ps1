$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ($env:RUNNER_ENVIRONMENT -eq 'self-hosted') {
    $bin = 'C:\ci-tools\rustup\toolchains\stable-x86_64-pc-windows-msvc\bin'
    $cargoHome = Join-Path $env:RUNNER_TEMP 'cargo'
    New-Item -ItemType Directory -Path $cargoHome -Force | Out-Null
    "CARGO_HOME=$cargoHome" >> $env:GITHUB_ENV
    "CARGO_HTTP_PROXY=$env:HTTPS_PROXY" >> $env:GITHUB_ENV
    "CARGO_BUILD_JOBS=2" >> $env:GITHUB_ENV
    "RUSTUP_HOME=C:\ci-tools\rustup" >> $env:GITHUB_ENV
    $bin >> $env:GITHUB_PATH
    'C:\r-ear\externals\node24\bin' >> $env:GITHUB_PATH
    $env:Path = "$bin;$env:Path"
} else {
    rustup toolchain install stable --profile minimal --component rustfmt,clippy --no-self-update
    'RUSTUP_TOOLCHAIN=stable' >> $env:GITHUB_ENV
    $env:RUSTUP_TOOLCHAIN = 'stable'
}
rustc -Vv
cargo -V
cargo fmt --version
cargo clippy --version
