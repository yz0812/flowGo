# Only the synthetic application in this isolated instance may be opened.
function Read-FlowQuickSettings {
    (Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
}
function Assert-FlowQuickIdle {
    Start-Sleep -Milliseconds 650
    if((Test-Path -LiteralPath "$root/started.txt") -or (Read-FlowQuickSettings).history.Count){
        throw 'unexpected launch or history from non-keyboard input'
    }
}
function Open-FlowQuickBindings([int]$index) {
    Invoke-FlowButton $settings '搜索与启动'
    Invoke-FlowButton $settings '别名与参数'
    Invoke-FlowButton $settings '管理绑定' $index
}
Invoke-FlowButton $settings '应用管理'
Invoke-FlowButton $settings '启动配置'
Set-FlowValue $settings '显示名称' '合成终端'
Set-FlowValue $settings '触发别名' 'v,vm'
Invoke-FlowButton $settings '保存'
$p=Read-FlowQuickSettings
$id=$p.aliases.vm[0]
if(!$id -or $p.aliases.v[0] -ne $id -or $p.quick_aliases.Count){throw 'ordinary profile is not manual by default'}
Open-FlowQuickBindings 0
Save-FlowWindow $settings 'quick-conflict'
Invoke-FlowButton $settings '延迟执行'
Invoke-FlowButton $settings '保存绑定'
if((Read-FlowQuickSettings).quick_aliases.Count){throw 'implicit grant'}
Set-FlowValue $settings '等待时间（毫秒）' '0'
Invoke-FlowButton $settings '允许此别名自动执行当前目标'
Invoke-FlowButton $settings '保存绑定'
if((Read-FlowQuickSettings).quick_aliases.Count){throw 'invalid delay accepted'}
Set-FlowValue $settings '等待时间（毫秒）' '350'
Save-FlowWindow $settings 'quick-delay'
Invoke-FlowButton $settings '保存绑定'
$p=Read-FlowQuickSettings
if($p.quick_aliases.v.trigger.Delay -ne 350 -or $p.quick_aliases.v.target.id -ne $id){throw 'delay not saved'}
Invoke-FlowButton $settings '管理绑定' 1
Invoke-FlowButton $settings '立即执行'
Invoke-FlowButton $settings '允许此别名自动执行当前目标'
Invoke-FlowButton $settings '保存绑定'
$p=Read-FlowQuickSettings
if($p.quick_aliases.vm.trigger -ne 'Immediate' -or $p.quick_aliases.Count -ne 2){throw 'immediate not saved independently'}
if((Get-Content -LiteralPath "$root/flowGo/config/settings.previous" -Raw).Contains('quick_aliases')){throw 'grant in backup'}
foreach($q in @('v','vm')){
    Invoke-FlowLaunch @('--query',$q)
    $launcher=Find-FlowWindow 'flowGo'
    Assert-FlowQuickIdle
}
Set-FlowValue $launcher '搜索应用、文件或命令' 'v'
Assert-FlowQuickIdle
Set-FlowValue $launcher '搜索应用、文件或命令' 'vm'
Assert-FlowQuickIdle
Save-FlowWindow $launcher 'quick-programmatic'
# Window-local messages are synthetic even when the search text matches exactly.
Set-FlowValue $launcher '搜索应用、文件或命令' ''
$tree=[System.Windows.Automation.AutomationElement]::FromHandle($launcher)
$edit=$tree.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,'搜索应用、文件或命令'))
$value=$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
if($value.Current.Value -ne ''){throw 'search field was not cleared'}
foreach($code in @(86,77)){
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne $launcher){throw 'unexpected test launcher'}
    $scan=if($code -eq 86){0x002F0001}else{0x00320001}
    $expected=if($code -eq 86){'v'}else{'vm'}
    # Let TranslateMessage enqueue WM_CHAR before the release. Winit looks ahead
    # for that character when deciding whether a keydown has associated text.
    if(![FlowSmoke]::PostMessage($launcher,256,$code,$scan)){throw 'local keydown failed'}
    try{
        for($i=0;$i -lt 40;$i++){
            Start-Sleep -Milliseconds 40
            if($value.Current.Value -eq $expected){break}
        }
        if($i -eq 40){
            Save-FlowWindow $launcher 'quick-message-failed'
            throw "window-local input did not produce $expected"
        }
    }finally{
        if([FlowSmoke]::Find($app.Id,'flowGo') -eq $launcher){
            [void][FlowSmoke]::PostMessage($launcher,257,$code,($scan -bor 0xC0000000))
        }
    }
    Assert-FlowQuickIdle
}
Invoke-FlowEnter $launcher
for($i=0;$i -lt 40;$i++){
    if((Test-Path -LiteralPath "$root/started.txt") -and (Read-FlowQuickSettings).history[0].id -eq $id){break}
    Start-Sleep -Milliseconds 100
}
if($i -eq 40){throw 'manual Enter did not open the fixture'}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Open-FlowQuickBindings 1
Invoke-FlowButton $settings '手动回车'
Invoke-FlowButton $settings '保存绑定'
$p=Read-FlowQuickSettings
if($p.quick_aliases.ContainsKey('vm') -or $p.quick_aliases.v.trigger.Delay -ne 350){throw 'grant revocation affected another alias'}
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
Invoke-FlowButton $settings 'Search & Launch'
Invoke-FlowButton $settings 'Aliases & arguments'
Assert-FlowPreview $settings 'flowGo Settings' 'Press Ctrl+K on a search result' $true
Invoke-FlowButton $settings 'Bindings'
Assert-FlowPreview $settings 'flowGo Settings' 'Manage alias · v' $true
Assert-FlowPreview $settings 'flowGo Settings' 'Longer alias vm' $true
$before=Get-Content -LiteralPath $settingsFile -Raw
Set-FlowValue $settings 'Delay in milliseconds' '0'
Invoke-FlowButton $settings 'Save bindings'
Assert-FlowPreview $settings 'flowGo Settings' 'Enter a whole number' $true
Invoke-FlowButton $settings 'Cancel'
if((Get-Content -LiteralPath $settingsFile -Raw) -cne $before){throw 'invalid delay or cancel changed the grant'}
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0 -or (Test-Path -LiteralPath "$root/flowGo/desktop.endpoint")){throw 'shutdown failure'}
Write-Output 'quick alias consent, conflicts, delay, independent immediate, prefill/UIA/message suppression, manual Enter, revocation and shutdown passed'
