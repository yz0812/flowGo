# Dot-sourced from the isolated desktop smoke test after the first-run window opened.
function Wait-DisplayFile([string]$path){
    for($i=0;$i -lt 75;$i++){
        if(Test-Path -LiteralPath $path -PathType Leaf){return}
        Start-Sleep -Milliseconds 100
    }
    throw 'timed out waiting for display file'
}
function Open-DisplayPreview {
    if([FlowSmoke]::Find($app.Id,'flowGo 设置') -ne $settings){throw 'settings window was closed externally'}
    Invoke-FlowButton $settings '使用程序目录'
    Start-Sleep -Milliseconds 400
}
function Stop-TravelDesktop {
    Invoke-FlowButton $settings '常规'
    Invoke-FlowButton $settings '彻底退出 flowGo'
    if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0 -or (Test-Path "$profilePath/desktop.endpoint")){
        throw 'portable instance did not exit'
    }
}
$profiles=@(Get-ChildItem -LiteralPath "$root/flowGo/portable" -Directory)
if($profiles.Count -ne 1 -or $profiles[0].Name -cnotmatch '^[0-9a-f]{64}$'){throw 'portable profile not isolated'}
$profilePath=$profiles[0].FullName
$settingsFile="$profilePath/config/settings.json"
$displayFile=Join-Path $medium 'display-profile.json'
Invoke-FlowButton $guide '跳过'
Wait-DisplayFile $settingsFile
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '版本与便携'
Save-FlowWindow $settings 'version'
Open-DisplayPreview
Invoke-FlowButton $settings '保存显示设置'
Wait-DisplayFile $displayFile
$display=Get-Content -LiteralPath $displayFile -Raw | ConvertFrom-Json -AsHashtable
if($display.Count -ne 2 -or $display.version -ne 1 -or $display.display.Count -ne 3 -or
    $display.display.home -ne 'Grid' -or $display.display.appearance -ne 'System' -or !$display.display.hide_on_blur){
    throw 'unexpected portable projection'
}
Write-Output 'saved only the three display properties'
$before=(Get-FileHash $settingsFile).Hash
$display.display.appearance='Dark'
$display.display.home='List'
$display.display.hide_on_blur=$false
$display | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $displayFile -Encoding utf8NoBOM
Open-DisplayPreview
Save-FlowWindow $settings 'compare'
Invoke-FlowButton $settings '取消'
if((Get-FileHash $settingsFile).Hash -ne $before){throw 'cancelled import changed local data'}
Write-Output 'cancel preserved local settings'
Open-DisplayPreview
$display.display.home='Minimal'
$display | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $displayFile -Encoding utf8NoBOM
Invoke-FlowButton $settings '使用便携设置'
if((Get-FileHash $settingsFile).Hash -ne $before){throw 'stale preview changed preferences'}
Write-Output 'stale file rejected'
Open-DisplayPreview
Invoke-FlowButton $settings '使用便携设置'
for($i=0;$i -lt 60;$i++){
    if((Get-FileHash $settingsFile).Hash -ne $before){break}
    Start-Sleep -Milliseconds 100
}
$prefs=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
if($prefs.appearance -ne 'Dark' -or $prefs.home -ne 'Minimal' -or $prefs.hide_on_blur -or
    $prefs.autostart -or $prefs.files.enabled -or $prefs.favorites -contains 'installed-only'){
    throw 'failed to apply exactly the reviewed display settings'
}
Stop-TravelDesktop
$applied=(Get-FileHash -LiteralPath $settingsFile).Hash
$display.display.home='Grid'
$display | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $displayFile -Encoding utf8NoBOM
$app=Start-Process -FilePath $exe -ArgumentList '--settings' -Environment $envTest -PassThru -WindowStyle Hidden -RedirectStandardError "$root/restart.err"
$settings=Find-FlowWindow 'flowGo 设置'
if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $applied -or !(Test-Path "$profilePath/desktop.endpoint")){
    throw 'restart automatically loaded media settings or opened another profile'
}
Stop-TravelDesktop
Write-Output 'portable preview, cancellation, stale media, explicit display import and restart passed'
