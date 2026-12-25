#Requires -Version 7.4
# Write local winget manifests for a published standalone program. Never submits them.
param(
    [Parameter(Mandatory)][string]$Version,
    # The released flowgo-<version>-windows-x64.exe. Downloaded from GitHub when omitted.
    [string]$Program,
    [string]$Out="$PSScriptRoot/../target/winget"
)
$ErrorActionPreference='Stop'
if($Version -notmatch '^\d+\.\d+\.\d+$'){throw 'expected a three-part version'}
# Earlier builds cannot recognize themselves when started through winget's link.
if([version]$Version -lt [version]'0.4.2'){throw 'winget requires flowGo 0.4.2 or later'}
$id='yz0812.flowGo'
$repo='https://github.com/yz0812/flowGo'
$url="$repo/releases/download/v$Version/flowgo-$Version-windows-x64.exe"
$folder=[IO.Path]::GetFullPath((Join-Path $Out "manifests/y/yz0812/flowGo/$Version"),$PWD.Path)
New-Item -ItemType Directory -Force -Path $folder | Out-Null
$download=$null
try{
    if(!$Program){
        $download=New-TemporaryFile
        curl.exe -q -fsSL --retry 3 -o $download.FullName $url
        if($LASTEXITCODE){throw "cannot download $url"}
        $Program=$download.FullName
    }
    $hash=(Get-FileHash -LiteralPath $Program -Algorithm SHA256).Hash
}finally{
    if($download){Remove-Item -LiteralPath $download.FullName}
}
$schema='1.10.0'
function Write-Manifest([string]$suffix,[string]$type,[string]$body){
    $text="# yaml-language-server: `$schema=https://aka.ms/winget-manifest.$type.$schema.schema.json`n`n" +
        "PackageIdentifier: $id`nPackageVersion: $Version`n$($body.Trim())`nManifestType: $type`nManifestVersion: $schema`n"
    [IO.File]::WriteAllText((Join-Path $folder "$id$suffix.yaml"),($text -replace "`r`n","`n"))
}
Write-Manifest '' 'version' 'DefaultLocale: zh-CN'
# The setup program refuses silent runs that flowGo did not start, so publish the
# standalone program. Its name must not be flowgo-portable.exe: that name selects
# a profile tied to the folder.
Write-Manifest '.installer' 'installer' @"
InstallerType: portable
Commands:
- flowgo
UpgradeBehavior: install
Installers:
- Architecture: x64
  InstallerUrl: $url
  InstallerSha256: $hash
"@
Write-Manifest '.locale.zh-CN' 'defaultLocale' @"
PackageLocale: zh-CN
Publisher: yz0812
PublisherUrl: https://github.com/yz0812
PublisherSupportUrl: $repo/issues
PackageName: flowGo
PackageUrl: $repo
License: MIT
LicenseUrl: $repo/blob/main/LICENSE
ShortDescription: 键盘启动器，提供快速本地文件搜索和面向 AI Agent 的 MCP 服务
Moniker: flowgo
Tags:
- launcher
- mcp
- search
ReleaseNotesUrl: $repo/releases/tag/v$Version
InstallationNotes: 运行 flowgo 启动程序。设置和索引保存在 %LOCALAPPDATA%\flowGo。升级前请从托盘退出 flowGo。
"@
if(Get-Command winget.exe -ErrorAction SilentlyContinue){
    winget.exe validate --manifest $folder --disable-interactivity | Out-Host
    if($LASTEXITCODE){throw 'winget rejected the manifests'}
}else{
    Write-Warning 'winget is not available; the manifests were not validated'
}
Write-Output $folder
