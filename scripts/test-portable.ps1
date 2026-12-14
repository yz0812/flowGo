#Requires -Version 7.4
$ErrorActionPreference='Stop'
$archive=./scripts/build-portable.ps1
$folder=Join-Path (Resolve-Path 'target').Path ('travel-'+[guid]::NewGuid().ToString('N'))
$media=Join-Path $folder '便携 样本'
Expand-Archive -LiteralPath $archive -DestinationPath $media
$names=@('flowgo-portable.exe','PORTABLE.md','THIRD-PARTY.txt')
$actual=@(Get-ChildItem -LiteralPath $media -Force -Name)
if(Compare-Object $names $actual -CaseSensitive){throw 'unexpected ZIP contents'}
foreach($name in $names){
    $before=Join-Path (Split-Path $archive -Parent) $name
    if((Get-FileHash -LiteralPath "$media/$name").Hash -ne (Get-FileHash -LiteralPath $before).Hash){throw "changed $name"}
}
$installed="$folder/Local/flowGo/config"
New-Item -ItemType Directory -Path $installed | Out-Null
$sample='{"version":1,"preferences":{"onboarded":true,"private":true,"favorites":["installed-only"]}}'
Set-Content -LiteralPath "$installed/settings.json" -Value $sample -Encoding utf8NoBOM -NoNewline
./scripts/test-desktop.ps1 -Release -TravelFixture $folder
if((Get-Content -LiteralPath "$installed/settings.json" -Raw) -cne $sample){throw 'installed profile was modified'}
$names+='display-profile.json'
if(Compare-Object $names @(Get-ChildItem -LiteralPath $media -Force -Name) -CaseSensitive){throw 'unexpected files on portable medium'}
Write-Output "portable archive and isolated desktop passed $folder"
