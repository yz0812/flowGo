# Dot-source only from test-desktop.ps1. All restarts share its disposable data directory.
function Assert-FlowProtected([string]$expected) {
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne 0){throw 'launcher appeared before explicit request'}
    if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $expected){throw 'settings changed without approval'}
    if(@(Get-ChildItem -LiteralPath "$root/flowGo/logs" -File -Filter '*.jsonl').Count){throw 'protected startup persisted diagnostics'}
    foreach($unexpected in @('flowGo/applications-v1.cache','flowGo/file-index-v1.cache','flowGo/clipboard-v1','started.txt')){
        if(Test-Path -LiteralPath "$root/$unexpected"){throw "unexpected protected-start effect $unexpected"}
    }
}
function Assert-FlowRecoveryExit {
    if(!$app.WaitForExit(4000) -or $app.ExitCode -ne 0 -or (Test-Path -LiteralPath "$root/flowGo/desktop.endpoint")){
        throw 'recovery shutdown failure'
    }
}
function Start-FlowRecovery([string]$option,[string]$label) {
    Start-Process -FilePath $exe -ArgumentList $option -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/$label.err"
}
# Protected startup bypasses saved preferences and uses the Windows display language.
$recoveryEnglish=(([FlowSmoke]::GetUserDefaultUILanguage() -band 0x3ff) -eq 9)
function Get-RecoveryText([string]$zh,[string]$en) {
    if($recoveryEnglish){return $en}
    return $zh
}
$recoveryTitle=Get-RecoveryText 'flowGo 设置' 'flowGo Settings'
$settings=Find-FlowWindow $recoveryTitle
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '启动安全模式与本机恢复点' 'Safe mode & restore points') $true
Assert-FlowPreview $settings $recoveryTitle 'LoadFailed' $true
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '命令列表 · 收藏 2 项 · 别名 1 组' 'Command list · Favorites 2 · Aliases 1') $true
Save-FlowWindow $settings 'recovery-points'
Invoke-FlowButton $settings (Get-RecoveryText '打开本机日志' 'Open logs')
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '本机日志筛选' 'Filter local logs') $true
Assert-FlowPreview $settings $recoveryTitle 'LoadFailed' $true
Invoke-FlowButton $settings (Get-RecoveryText '返回' 'Back')
Invoke-FlowButton $settings (Get-RecoveryText '新建基础配置' 'New settings')
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '恢复变更确认' 'Review changes') $true
Invoke-FlowButton $settings (Get-RecoveryText '取消' 'Cancel')
Invoke-FlowButton $settings (Get-RecoveryText '预览' 'Preview')
Assert-FlowPreview $settings $recoveryTitle 'quarantine' $true
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '跟随系统' 'Follow system') $true
Save-FlowWindow $settings 'recovery-review'
Invoke-FlowButton $settings (Get-RecoveryText '取消' 'Cancel')
Assert-FlowProtected $original
if(Test-Path -LiteralPath "$root/flowGo/quarantine"){throw 'original was copied before consent'}
Invoke-FlowButton $settings (Get-RecoveryText '预览' 'Preview')
Invoke-FlowButton $settings (Get-RecoveryText '确认恢复' 'Confirm restore')
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '配置已恢复' 'Settings restored') $true
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '确认恢复' 'Confirm restore') $false
$fixed=(Get-FileHash -LiteralPath $settingsFile).Hash
Assert-FlowProtected $fixed
$copies=@(Get-ChildItem -LiteralPath "$root/flowGo/quarantine" -Filter 'settings-broken-*.bin')
if($copies.Count -ne 1 -or (Get-FileHash -LiteralPath $copies[0].FullName).Hash -ne $original){throw 'original bytes were not preserved'}
$repaired=Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable
$p=$repaired.preferences
if(!$p.private -or !$p.onboarded -or $p.autostart -or $p.shortcuts -or $p.clipboard.history -or $p.history.Count -or $p.folders.Count -or $p.arguments.Count -or $p.aliases.demo[0] -ne 'notepad' -or ($p.favorites -join ',') -ne 'settings,notepad' -or $p.home -ne 'List'){
    throw 'unexpected recovery projection'
}
Invoke-FlowButton $settings (Get-RecoveryText '退出' 'Quit')
Assert-FlowRecoveryExit

# A future schema must never be treated as a corrupt file, even with a usable checkpoint.
Set-Content -LiteralPath $settingsFile -Value '{"version":9001,"unknown":{"next":true}}' -Encoding utf8NoBOM
$future=(Get-FileHash -LiteralPath $settingsFile).Hash
$app=Start-FlowRecovery '--background' 'future'
for($attempt=0; $attempt -lt 100 -and !(Test-Path -LiteralPath "$root/flowGo/desktop.endpoint"); $attempt++){
    Start-Sleep -Milliseconds 100
}
Start-Sleep -Milliseconds 500
if($app.HasExited -or [FlowSmoke]::Find($app.Id,$recoveryTitle) -ne 0){throw 'background startup exited or opened recovery'}
Assert-FlowProtected $future
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow $recoveryTitle
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '新版配置受保护' 'Newer settings protected') $true
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '预览' 'Preview') $false
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '新建基础配置' 'New settings') $false
Save-FlowWindow $settings 'recovery-future'
Assert-FlowProtected $future
Invoke-FlowButton $settings (Get-RecoveryText '退出' 'Quit')
Assert-FlowRecoveryExit
$app=Start-FlowRecovery '--safe-mode' 'manual'
$settings=Find-FlowWindow $recoveryTitle
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '手动安全模式' 'Manual safe mode') $true
Assert-FlowPreview $settings $recoveryTitle 'LoadFailed' $false
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '预览' 'Preview') $false
$other=Start-FlowRecovery '--safe-mode' 'duplicate'
try{
    if(!$other.WaitForExit(5000) -or $other.ExitCode -eq 0){throw 'second instance incorrectly accepted safe mode'}
}finally{
    if(!$other.HasExited){Stop-Process -InputObject $other}
}
Assert-FlowProtected $future
Invoke-FlowButton $settings (Get-RecoveryText '退出' 'Quit')
Assert-FlowRecoveryExit

# Normal restart with the repaired projection. A healthy restore must keep live history and privacy.
$repaired | ConvertTo-Json -Depth 18 | Set-Content -LiteralPath $settingsFile -Encoding utf8NoBOM
$app=Start-FlowRecovery '--settings' 'restart'
$settings=Find-FlowWindow $recoveryTitle
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '只读安全模式已开启' 'Read-only mode. Settings and history are not saved.') $false
Invoke-FlowLaunch @('--query','demo')
$main=Find-FlowWindow 'flowGo'
Assert-FlowPreview $main 'flowGo' '记事本' $true
Invoke-FlowButton $settings (Get-RecoveryText '常规' 'General')
Invoke-FlowButton $settings (Get-RecoveryText '彻底退出 flowGo' 'Quit flowGo')
Assert-FlowRecoveryExit
$p.home='Minimal'
$p.favorites=@('settings')
$p.aliases=@{}
$p.history=@(@{id='kept-history';last=321;count=7})
$repaired | ConvertTo-Json -Depth 18 | Set-Content -LiteralPath $settingsFile -Encoding utf8NoBOM
$before=(Get-FileHash -LiteralPath $settingsFile).Hash
$app=Start-FlowRecovery '--settings' 'healthy'
$settings=Find-FlowWindow $recoveryTitle
Invoke-FlowButton $settings (Get-RecoveryText '隐私与诊断' 'Privacy & Diagnostics')
Invoke-FlowButton $settings (Get-RecoveryText '查看恢复点' 'Restore points')
Invoke-FlowButton $settings (Get-RecoveryText '预览' 'Preview')
Invoke-FlowButton $settings (Get-RecoveryText '取消' 'Cancel')
if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $before){throw 'healthy restore wrote without approval'}
Invoke-FlowButton $settings (Get-RecoveryText '预览' 'Preview')
Invoke-FlowButton $settings (Get-RecoveryText '确认恢复' 'Confirm restore')
Assert-FlowPreview $settings $recoveryTitle (Get-RecoveryText '已应用恢复点' 'Restore point applied.') $true
$p=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
if(!$p.private -or $p.history[0].id -ne 'kept-history' -or $p.autostart -or $p.folders.Count -or $p.clipboard.history -or $p.arguments.Count -or $p.aliases.demo[0] -ne 'notepad' -or $p.home -ne 'List'){throw 'healthy restore changed live permissions or history'}
if((Get-Content -LiteralPath $previous -Raw | ConvertFrom-Json -AsHashtable).preferences.home -ne 'Minimal'){throw 'pre-restore snapshot missing'}
if(Test-Path -LiteralPath "$root/started.txt"){throw 'action replayed'}
Invoke-FlowButton $settings (Get-RecoveryText '常规' 'General')
Invoke-FlowButton $settings (Get-RecoveryText '彻底退出 flowGo' 'Quit flowGo')
Assert-FlowRecoveryExit
Write-Output 'recovery cancel, preserved original, protected repair, future schema, manual start, rejected duplicate, restart, alias and safe merge passed'
