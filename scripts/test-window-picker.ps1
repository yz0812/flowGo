# This file runs only inside test-desktop.ps1's temporary WindowPicker fixture.
function Open-FlowWindowFixture {
    Invoke-FlowLaunch @('--query','FlowWindowFixture')
    $handle=Find-FlowWindow 'flowGo'
    $element=[System.Windows.Automation.AutomationElement]::FromHandle($handle)
    $nodes=$element.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    if(!($nodes | Where-Object { $_.Current.Name -like '*FlowWindowFixture*' })){throw 'fixture result missing'}
    Invoke-FlowEnter $handle
    Start-Sleep -Milliseconds 500
    return $handle
}
function Get-FlowUsage {
    $json=Get-Content -LiteralPath $settingsFile -Raw
    if($json -match 'FlowFixture (Alpha|Beta|Updated)'){throw 'window caption persisted'}
    $state=($json | ConvertFrom-Json -AsHashtable).preferences
    if($state.history.Count -ne 1 -or $state.history[0].id -notlike 'app:*'){throw 'unexpected history target'}
    return $state.history[0].count
}
function Wait-FlowFixture([int]$expected){
    for($i=0;$i -lt 45;$i++){
        $reports=@(Get-ChildItem -LiteralPath $root -Filter 'ready-*.txt')
        if($reports.Count -eq $expected){
            foreach($report in $reports){
                $number=[int](Get-Content -LiteralPath $report.FullName -Raw)
                if((Get-Process -Id $number).Path -ne $windowFixture){throw 'fixture process identity mismatch'}
                $number
            }
            return
        }
        Start-Sleep -Milliseconds 100
    }
    throw "did not find $expected running fixtures"
}
function Assert-FlowPicker([IntPtr]$handle) {
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne $handle){throw 'test picker not visible'}
}
try{
    $launcher=Open-FlowWindowFixture
    $number=Wait-FlowFixture 1
    if($Mixed){
        . "$PSScriptRoot/test-mixed.ps1"
        return
    }
    if((Get-FlowUsage) -ne 1){throw 'first launch missing'}
    $launcher=Open-FlowWindowFixture
    Assert-FlowPicker $launcher
    if(![FlowSmoke]::IsIconic([FlowSmoke]::Find($number,'FlowFixture Beta'))){throw 'fixture window not minimized'}
    $element=[System.Windows.Automation.AutomationElement]::FromHandle($launcher)
    $nodes=$element.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    $labels=$nodes | ForEach-Object { $_.Current.Name }
    $positions=foreach($label in '*返回','刷新','新建窗口'){
        $button=$nodes | Where-Object { $_.Current.Name -like $label -and $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button } | Select-Object -First 1
        if(!$button){throw "Missing picker button $label"}
        $rect=$button.Current.BoundingRectangle
        [int](($rect.Left + $rect.Width / 2 - $element.Current.BoundingRectangle.Left) * 96 / [FlowSmoke]::GetDpiForWindow($launcher))
    }
    if(![FlowSmoke]::HeaderIsClient($app.Id,$launcher,[int[]]$positions)){throw 'picker header is not in the client area'}
    if($labels -match '配置归属|切换窗口不会|无法确认启动配置|已核实配置|默认启动'){
        throw 'Ordinary window picker showed launch profile information'
    }
    Save-FlowWindow $launcher 'window-picker'
    Set-FlowValue $launcher '筛选窗口' 'Beta'
    Invoke-FlowButton $launcher '关闭'
    Save-FlowWindow $launcher 'window-confirm'
    Invoke-FlowEnter $launcher
    Invoke-FlowButton $launcher '取消'
    if([FlowSmoke]::Find($number,'FlowFixture Beta') -eq 0){throw 'cancelled close ran'}
    Invoke-FlowButton $launcher '关闭'
    New-Item -ItemType File -Path "$root/rename.flag" | Out-Null
    Start-Sleep -Milliseconds 450
    $updated=[FlowSmoke]::Find($number,'FlowFixture Updated')
    if(!$updated){throw 'fixture rename failed'}
    Invoke-FlowButton $launcher '确认关闭'
    if([FlowSmoke]::Find($number,'FlowFixture Updated') -ne $updated -or (Get-FlowUsage) -ne 1){throw 'stale close or usage'}
    Save-FlowWindow $launcher 'stale-window'
    Invoke-FlowButton $launcher '刷新'
    Invoke-FlowEnter $launcher
    Start-Sleep -Milliseconds 300
    Assert-FlowPicker $launcher
    Set-FlowValue $launcher '筛选窗口' 'Updated'
    if($ExpectFocusDenied -and [FlowSmoke]::GetForegroundWindow() -eq $launcher){throw 'expected a non-foreground launcher for the rejection case'}
    Invoke-FlowEnter $launcher
    Start-Sleep -Milliseconds 700
    if($ExpectFocusDenied){
        Assert-FlowPicker $launcher
        if([FlowSmoke]::GetForegroundWindow() -eq $updated -or (Get-FlowUsage) -ne 1){throw 'expected no switch and no successful usage'}
        $node=[System.Windows.Automation.AutomationElement]::FromHandle($launcher)
        $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        $edit=$children | Where-Object { $_.Current.Name -eq '筛选窗口' } | Select-Object -First 1
        if($edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -cne 'Updated'){throw 'failure discarded the filter'}
        if(!($children | Where-Object { $_.Current.Name -like '*系统拒绝*' })){throw 'no rejection notice'}
        if(@(Get-ChildItem -LiteralPath $root -Filter 'ready-*.txt').Count -ne 1){throw 'unexpected retry process'}
        Save-FlowWindow $launcher 'activation-refused'
        Invoke-FlowLaunch @('--settings')
        $settings=Find-FlowWindow 'flowGo 设置'
        Invoke-FlowButton $settings '常规'
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
        Write-Output 'foreground rejection kept picker, filter and history without retry passed'
        return
    }
    if([FlowSmoke]::IsIconic($updated) -or [FlowSmoke]::GetForegroundWindow() -ne $updated -or (Get-FlowUsage) -ne 2){throw 'switch did not reach the chosen window'}
    $launcher=Open-FlowWindowFixture
    Assert-FlowPicker $launcher
    Set-FlowValue $launcher '筛选窗口' 'Alpha'
    Invoke-FlowButton $launcher '关闭'
    Invoke-FlowButton $launcher '确认关闭'
    if([FlowSmoke]::Find($number,'FlowFixture Alpha') -ne 0 -or [FlowSmoke]::Find($number,'FlowFixture Updated') -ne $updated -or (Get-FlowUsage) -ne 2){throw 'confirmed close affected the wrong window or usage'}
    # With one window left the same application can be activated directly.
    $launcher=Open-FlowWindowFixture
    if([FlowSmoke]::GetForegroundWindow() -ne $updated -or (Get-FlowUsage) -ne 3){throw 'single window not activated'}
    Invoke-FlowLaunch @('--query','FlowWindowFixture')
    $launcher=Find-FlowWindow 'flowGo'
    # Only send the action menu shortcut to the foreground fixture launcher.
    Add-Type -AssemblyName System.Windows.Forms
    Assert-FlowPicker $launcher
    if([FlowSmoke]::GetForegroundWindow() -ne $launcher){throw 'fixture launcher lost focus'}
    [System.Windows.Forms.SendKeys]::SendWait('^k')
    Start-Sleep -Milliseconds 450
    Save-FlowWindow $launcher 'window-menu'
    Set-FlowValue $launcher '搜索操作' '选择已有窗口'
    Invoke-FlowEnter $launcher
    Start-Sleep -Milliseconds 450
    Assert-FlowPicker $launcher
    Invoke-FlowButton $launcher '新建窗口'
    $ids=@(Wait-FlowFixture 2)
    if((Get-FlowUsage) -ne 4 -or $ids -notcontains $number){throw 'new window launch failed'}
    Invoke-FlowLaunch @('--settings')
    $settings=Find-FlowWindow 'flowGo 设置'
    Invoke-FlowButton $settings '常规'
    Invoke-FlowButton $settings '彻底退出 flowGo'
    if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
    Write-Output 'window header, menu, selection, stale title, refresh, restore, activation, cancel, close, new process and history passed'
}finally{
    New-Item -ItemType File -Path "$root/end.flag" -Force | Out-Null
    for($i=0;$i -lt 40;$i++){
        if(@(Get-ChildItem -LiteralPath $root -Filter 'ready-*.txt').Count -eq @(Get-ChildItem -LiteralPath $root -Filter 'done-*.txt').Count){break}
        Start-Sleep -Milliseconds 100
    }
}
