# 一键构建 hello-wasm 组件：plugin.wasm
# 依赖：rustup target add wasm32-unknown-unknown；cargo install wasm-tools --locked
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' }
cargo build --release --target wasm32-unknown-unknown --target-dir $target
if ($LASTEXITCODE -ne 0) { throw "cargo build 失败" }

$core = Join-Path $target 'wasm32-unknown-unknown\release\hello_wasm.wasm'
wasm-tools component new $core -o (Join-Path $PSScriptRoot 'plugin.wasm')
if ($LASTEXITCODE -ne 0) { throw "wasm-tools component new 失败" }
wasm-tools validate (Join-Path $PSScriptRoot 'plugin.wasm')
if ($LASTEXITCODE -ne 0) { throw "组件校验失败" }

$size = (Get-Item (Join-Path $PSScriptRoot 'plugin.wasm')).Length
Write-Host "已生成 plugin.wasm（$size 字节）"
