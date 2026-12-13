# Only the synthetic project is included, with shortcuts and all OS application sources off.
function Assert-FlowMixedQuery([string]$query,[string[]]$expected,[string[]]$forbidden,[string]$capture) {
    Invoke-FlowLaunch @('--query',('"'+$query+'"'))
    $handle=Find-FlowWindow 'flowGo'
    for($i=0;$i -lt 35;$i++) {
        if([FlowSmoke]::Find($app.Id,'flowGo') -ne $handle){throw 'mixed test launcher no longer visible'}
        $element=[System.Windows.Automation.AutomationElement]::FromHandle($handle)
        $nodes=$element.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        $labels=@($nodes | ForEach-Object {$_.Current.Name})
        $missing=@($expected | Where-Object { $labels -notcontains $_ })
        if(!$missing.Count -and !($labels -like '正在检索*')){break}
        Start-Sleep -Milliseconds 100
    }
    if($capture){Save-FlowWindow $handle $capture}
    if($missing.Count){throw "missing in $capture - $($missing -join ',')"}
    foreach($name in $forbidden){if($labels -contains $name){throw "unrequested row in $capture - $name"}}
}
$caption='FlowFixture Alpha'
$beta='FlowFixture Beta'
$program='FlowWindowFixture'
$doc='FlowWindowFixture.txt'
$binary='FlowWindowFixture.exe'
Assert-FlowMixedQuery 'w FlowFixture' @('请在设置的搜索结果页开启窗口检索') @($caption,$beta) 'window-disabled'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '搜索结果'
Invoke-FlowButton $settings '按标题和程序查找窗口'
$p=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
if(!$p.search.windows -or $p.search.window_scope -ne 'Included' -or $p.source_options.running -or $p.shortcuts){throw 'unexpected scope'}
Save-FlowWindow $settings 'mixed-settings'
Assert-FlowMixedQuery 'FlowWindowFixture' @($program,$doc,$caption,$beta,'最佳匹配','窗口') @('EXE 文件') 'mixed'
Assert-FlowMixedQuery 'readme.txt' @('readme.txt') @($caption,$beta) 'mixed-selected-file'
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowButton $launcher '预览'
Assert-FlowPreview $launcher 'flowGo' 'hello' $true
Rename-Item -LiteralPath "$root/Project/readme.txt" -NewName 'renamed.txt'
Assert-FlowPreview $launcher 'flowGo' '请重新选择' $true
Assert-FlowPreview $launcher 'flowGo' 'hello' $false
Save-FlowWindow $launcher 'mixed-file-removed'
Assert-FlowMixedQuery 'app FlowWindowFixture' @($program) @($doc,$caption,$beta,$binary) 'only-app'
Assert-FlowMixedQuery 'f FlowWindowFixture' @($doc,$binary) @($caption,$beta,$program) 'only-files'
Assert-FlowMixedQuery 'w FlowWindowFixture' @($caption,$beta) @($doc,$program) 'only-windows'
Assert-FlowMixedQuery 'w Beta' @($beta) @($doc,$program,$caption) 'by-title'
$launcher=Find-FlowWindow 'flowGo'
New-Item -ItemType File -Path "$root/rename.flag" | Out-Null
Start-Sleep -Milliseconds 500
$updated=[FlowSmoke]::Find($number,'FlowFixture Updated')
if(!$updated){throw 'fixture did not change'}
Invoke-FlowEnter $launcher
Assert-FlowPreview $launcher 'flowGo' '系统拒绝切换' $true
if((Get-FlowUsage) -ne 1){throw 'stale window execution written to history'}
Assert-FlowMixedQuery 'w Updated' @('FlowFixture Updated') @($beta) 'new-title'
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
Start-Sleep -Milliseconds 600
if([FlowSmoke]::GetForegroundWindow() -eq $updated){
    Write-Output 'verified switch reached the synthetic window'
}else{
    Assert-FlowPreview $launcher 'flowGo' '系统拒绝切换' $true
    Write-Output 'foreground request refused with input retained'
}
if((Get-FlowUsage) -ne 1 -or @(Get-ChildItem -LiteralPath $root -Filter 'ready-*.txt').Count -ne 1){throw 'unexpected history or fallback launch'}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '搜索结果'
Invoke-FlowButton $settings '混排'
Invoke-FlowButton $settings '显示匹配的文件和文件夹'
Assert-FlowMixedQuery 'FlowWindowFixture' @($program,$caption) @($doc,'窗口范围') 'mixed-files-off'
Assert-FlowMixedQuery 'f FlowWindowFixture' @($doc,$binary) @($caption) ''
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '隐私与诊断'
Invoke-FlowButton $settings '不记录使用历史'
Assert-FlowMixedQuery 'w FlowFixture' @('隐私模式下已暂停窗口检索') @($caption,$beta,'FlowFixture Updated') 'window-private'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
foreach($file in @(Get-ChildItem -LiteralPath "$root/flowGo" -Recurse -File | Where-Object {$_.Extension -in '.json','.previous','.log','.cache'})){
    if((Get-Content -LiteralPath $file.FullName -Raw) -match 'FlowFixture (Alpha|Beta|Updated)|temporary:window:'){throw 'window snapshot persisted'}
}
Write-Output 'mixed, explicit app/files/windows, stale titles, privacy, history and source toggles passed'
