#requires -Version 7.0
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$old=$env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath $root
try {
    $env:CARGO_ENCODED_RUSTFLAGS=(@("--remap-path-prefix=$env:USERPROFILE=/build/user","--remap-path-prefix=$($env:USERPROFILE.Replace('\','/'))=/build/user",'-Cstrip=symbols') -join [char]31)
    npm --prefix ui run build
    cargo build --target-dir target/portable --workspace --release --offline --locked -j 4
    # workspace 构建不一定刷新 archive-host 可执行文件，单独构建确保最新后台进包。
    cargo build --target-dir target/portable --release --offline --locked -p ccb-archive-host -j 4
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS=$old
    Pop-Location
}
