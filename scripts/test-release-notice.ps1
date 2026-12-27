#Requires -Version 7.4
$ErrorActionPreference='Stop'
$dir=Join-Path (Resolve-Path target).Path ('notice-test-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $dir | Out-Null
$exe=Join-Path $dir 'flowgo.exe'
Set-Content -LiteralPath $exe -Value 'inert fixture' -Encoding ascii
$prior=$env:FLOWGO_RELEASE_MODULUS
$channel=$env:FLOWGO_RELEASE_CHANNEL
$key=[Security.Cryptography.RSA]::Create(3072)
try {
    cargo build --locked --offline -p flowgo-storage --example notice
    if($LASTEXITCODE){throw 'Cannot build notice check'}
    $env:FLOWGO_RELEASE_CHANNEL='preview'
    $env:FLOWGO_RELEASE_MODULUS=[Convert]::ToHexString($key.ExportParameters($false).Modulus)
    $argsForNotice=@{Key=$key;Installer=$exe;Program=$exe;Notices=$exe;Version='1.2.3';Changes='更新样例';Permissions='不增加权限'}
    ./scripts/new-release-notice.ps1 @argsForNotice
    & target/debug/examples/notice.exe $exe
    if($LASTEXITCODE){throw 'Signature cross-check failed'}
    $refused=$false
    try { ./scripts/new-release-notice.ps1 @argsForNotice } catch { $refused=$_.Exception.Message -eq 'Refusing to replace a sidecar' }
    if(!$refused){throw 'Existing files were not protected'}
    $package=Join-Path $dir 'embedded.exe'
    Copy-Item -LiteralPath $exe -Destination $package
    $argsForNotice.Installer=$package
    ./scripts/new-release-notice.ps1 @argsForNotice -Embed
    $notice=Get-Content -LiteralPath "$package.json" -Raw | ConvertFrom-Json
    if($notice.bytes -ne (Get-Item -LiteralPath $package).Length -or
       $notice.sha256 -ne (Get-FileHash -LiteralPath $package).Hash){
        throw 'Detached manifest does not cover final installer'
    }
    & target/debug/examples/notice.exe $package --embedded
    if($LASTEXITCODE){throw 'Embedded signature cross-check failed'}
}finally{
    $key.Dispose()
    $env:FLOWGO_RELEASE_MODULUS=$prior
    $env:FLOWGO_RELEASE_CHANNEL=$channel
}
