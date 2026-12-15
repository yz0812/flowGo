# Run via test-desktop.ps1 -Release -Measure Resident, Startup, Display, Wake, Cycles, Input, InputProbe, InputOverlap or InputTrace.
# Use a separate profile with just the built-in search targets and no history.
if(!$Measure -or !$envTest -or !$root -or !$Release){throw 'use test-desktop.ps1 -Release -Measure <mode>'}
. "$PSScriptRoot/performance-summary.ps1"
$envTest.Remove('CPUI_TRACE')
$interactive=$Measure -in @('Display','Wake','Cycles','Input','InputProbe','InputOverlap','InputTrace')
if($interactive){
    . "$PSScriptRoot/test-interactive-performance.ps1"
    New-Item -ItemType Directory -Path "$root/Downloads" | Out-Null
}
$settingsFile="$root/flowGo/config/settings.json"
New-Item -ItemType Directory -Path "$root/flowGo/config" | Out-Null
@{version=1;preferences=@{
    onboarded=$true;shortcuts=$false;private=$true;errors=$false
    hide_on_blur=(!$interactive)
    source_options=@{system=($Measure -notin @('Display','Wake','Cycles'));control_panel=$interactive};home='List'
}} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $settingsFile -Encoding utf8NoBOM
$initialHash=(Get-FileHash -LiteralPath $settingsFile).Hash

function Get-FlowHostInfo {
    $os=Get-CimInstance Win32_OperatingSystem -Property Version,OSArchitecture,TotalVisibleMemorySize
    $cpu=Get-CimInstance Win32_Processor -Property Name,NumberOfLogicalProcessors | Select-Object -First 1
    $drive=(Get-Item -LiteralPath $exe).PSDrive.Name
    $disk=Get-Partition -DriveLetter $drive | Get-Disk
    $power=Get-CimInstance Win32_Battery -Property BatteryStatus | Select-Object -First 1
    @{
        version=$os.Version; architecture=$os.OSArchitecture
        memory_KiB=$os.TotalVisibleMemorySize
        cpu=$cpu.Name.Trim(); threads=$cpu.NumberOfLogicalProcessors
        storage=[string]$disk.BusType; storage_bytes=$disk.Size
        filesystem=(Get-Volume -DriveLetter $drive).FileSystem
        battery_status=if($power){[string]$power.BatteryStatus}else{'not reported'}
        build_profile=$profileDir
        binary_bytes=(Get-Item -LiteralPath $exe).Length
        sha256=(Get-FileHash -LiteralPath $exe).Hash
        mode='A'; clock_utc=[DateTime]::UtcNow.ToString('o')
    }
}
function Get-FlowSample([bool]$hidden) {
    $app.Refresh()
    if($app.HasExited){throw 'launcher exited during measurement'}
    $id=$app.Id
    if($hidden){
        foreach($title in @('flowGo','flowGo 设置','flowGo · 首次引导','flowGo 文件搜索')){
            if([FlowSmoke]::Find($id,$title) -ne 0){throw "unexpected visible window during hidden measurement ($title)"}
        }
    }
    # Mode A should have no children. Fail the sample instead of undercounting them.
    if(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=$id" -Property ProcessId){
        throw 'unexpected child process in pure launcher mode'
    }
    $counter=Get-CimInstance -ClassName Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$id" -Property WorkingSetPrivate,IDProcess
    if(!$counter -or $counter.WorkingSetPrivate -le 0){throw 'private working set unavailable'}
    $app.Refresh()
    [ordered]@{
        elapsed_ms=[math]::Round($timer.Elapsed.TotalMilliseconds,2)
        private_working_set_B=[long]$counter.WorkingSetPrivate
        working_set_B=$app.WorkingSet64; private_commit_B=$app.PrivateMemorySize64
        handles=$app.HandleCount; threads=$app.Threads.Count
        cpu_ms=$app.TotalProcessorTime.TotalMilliseconds; children=0
    }
}

function Measure-FlowResident {
    # Warm the real launcher once, then use its own close-to-tray path.
    $main=Find-FlowWindow 'flowGo'
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne $main -or ![FlowSmoke]::PostMessage($main,16,0,0)){
        throw 'launcher could not be hidden'
    }
    Start-Sleep -Seconds 10
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $samples=@(Get-FlowSample $true)
    $start=$samples[0]
    for($i=1;$i -le 30;$i++){
        $next=$start.elapsed_ms+10000*$i-$timer.Elapsed.TotalMilliseconds
        if($next -gt 0){Start-Sleep -Milliseconds ([int][math]::Ceiling($next))}
        $samples+=Get-FlowSample $true
        if($i%6 -eq 0){Write-Host "resident samples $i/30"}
    }
    $end=$samples[-1]
    $wall=$end.elapsed_ms-$start.elapsed_ms
    if($wall -lt 300000){throw 'resident measurement shorter than five minutes'}
    $oneCore=100*($end.cpu_ms-$start.cpu_ms)/$wall
    $maxPrivate=($samples.private_working_set_B | Measure-Object -Maximum).Maximum
    $maxCommit=($samples.private_commit_B | Measure-Object -Maximum).Maximum
    $aggregate=[ordered]@{
        wall_ms=$wall; cpu_single_core_percent=[math]::Round($oneCore,5)
        cpu_system_percent=[math]::Round($oneCore/$machine.threads,5)
        max_private_working_set_B=$maxPrivate; max_private_commit_B=$maxCommit
        handles_delta=($end.handles-$start.handles); threads_delta=($end.threads-$start.threads)
    }
    @{summary=$aggregate; samples=$samples; initial_mode='shown once then closed to tray'}
}

function Measure-FlowFirstInput {
    # Measure the first discoverable focused, enabled edit in this process only.
    # No global keystroke, foreground forcing, cache flush, or diagnostic tracing.
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $creation=$app.StartTime.ToUniversalTime()
    $ready=$false
    $visibleMs=$null
    $inputDesktop="unknown"
    $focusDesktop="unknown"
    $anyForeground=$false
    $foregroundMs=$null
    $keyboardMs=$null
    $dpi=0
    $editMs=$null
    $focusMs=$null
    while($timer.Elapsed.TotalMilliseconds -lt 2500){
        if($app.HasExited){throw 'launcher exited while waiting for first input'}
        $h=[FlowSmoke]::Find($app.Id,'flowGo')
        if($h -ne 0){
            if($null -eq $visibleMs){
                $visibleMs=[math]::Round(([DateTime]::UtcNow-$creation).TotalMilliseconds,3)
                $inputDesktop=[FlowSmoke]::InputDesktop($app.Id,$h)
            }
            $current=[FlowSmoke]::GetForegroundWindow()
            if($current -ne [IntPtr]::Zero){$anyForeground=$true}
            $foreground=$current -eq $h
            if($foreground -and $null -eq $foregroundMs){$foregroundMs=[math]::Round(([DateTime]::UtcNow-$creation).TotalMilliseconds,3)}
            $dpi=[FlowSmoke]::GetDpiForWindow($h)
            $node=[System.Windows.Automation.AutomationElement]::FromHandle($h)
            $edit=$node.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$editCondition)
            if($edit -and $edit.Current.IsEnabled -and !$edit.Current.IsOffscreen){
                if($null -eq $editMs){$editMs=[math]::Round(([DateTime]::UtcNow-$creation).TotalMilliseconds,3)}
                $keyboard=$edit.Current.HasKeyboardFocus
                if($keyboard -and $null -eq $keyboardMs){$keyboardMs=[math]::Round(([DateTime]::UtcNow-$creation).TotalMilliseconds,3)}
                if($foreground -and $keyboard -and [FlowSmoke]::GetForegroundWindow() -eq $h){
                    $focusDesktop=[FlowSmoke]::InputDesktop($app.Id,$h)
                    if($inputDesktop -ne 'active' -or $focusDesktop -ne 'active'){break}
                    $focusMs=[math]::Round(([DateTime]::UtcNow-$creation).TotalMilliseconds,3)
                    $ready=$true
                    break
                }
            }
        }
        Start-Sleep -Milliseconds 3
    }
    [ordered]@{input_desktop=$inputDesktop; focus_desktop=$focusDesktop; any_foreground=$anyForeground; focused=$ready; foreground=($null -ne $foregroundMs); dpi=$dpi; visible_ms=$visibleMs
        foreground_ms=$foregroundMs; keyboard_ms=$keyboardMs; enabled_edit_ms=$editMs; focused_edit_ms=$focusMs}
}

$machine=Get-FlowHostInfo
$editCondition=[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Edit)
$count=if($Measure -eq 'Startup'){20}else{1}
$option='--show'
$rows=@()
for($iteration=1;$iteration -le $count;$iteration++){
    if($Measure -eq 'InputTrace'){
        # Read diagnostic lines directly, without file buffering. Only the
        # isolated launcher emits the trace and no window contents are saved.
        $info=[Diagnostics.ProcessStartInfo]::new($exe)
        $info.ArgumentList.Add($option)
        $info.UseShellExecute=$false
        $info.CreateNoWindow=$true
        $info.WindowStyle=[Diagnostics.ProcessWindowStyle]::Hidden
        $info.RedirectStandardError=$true
        foreach($name in $envTest.Keys){$info.Environment[$name]=$envTest[$name]}
        $info.Environment['CPUI_TRACE']='1'
        $app=[Diagnostics.Process]::Start($info)
    }else{
        $app=Start-Process -FilePath $exe -ArgumentList $option -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/measure-$iteration.err"
    }
    try{
        if($Measure -eq 'Resident'){
            $results=Measure-FlowResident
        }elseif($Measure -eq 'Display'){
            $results=Measure-FlowDisplay
        }elseif($Measure -in @('Wake','Cycles')){
            $results=Measure-FlowWake
        }elseif($Measure -in 'Input','InputProbe','InputOverlap','InputTrace'){
            $results=Measure-FlowInput
        }else{
            $row=Measure-FlowFirstInput
            $rows+=$row
            Write-Host "process $iteration/20 enabled_ms=$($row.enabled_edit_ms) focused_ms=$($row.focused_edit_ms)"
        }
        Invoke-FlowLaunch @('--settings')
        $settings=Find-FlowWindow 'flowGo 设置'
        $machine.dpi=[FlowSmoke]::GetDpiForWindow($settings)
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(4000) -or $app.ExitCode -ne 0 -or (Test-Path -LiteralPath "$root/flowGo/desktop.endpoint")){
            throw 'incomplete shutdown during measurements'
        }
    }finally{
        if(!$app.HasExited){Stop-Process -InputObject $app}
        $app.Dispose()
    }
}
if($Measure -eq 'Startup'){
    $summary=Get-FlowStartupSummary $rows
    $results=@{summary=$summary;samples=$rows}
}
if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $initialHash){throw 'test configuration changed'}
foreach($artifact in @('file-index-v1.cache','clipboard-v1')){
    if(Test-Path -LiteralPath "$root/flowGo/$artifact"){throw 'extension was unexpectedly enabled'}
}
$results.host=$machine
$results | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath "$root/$Measure.json" -Encoding utf8NoBOM
$results.summary | ConvertTo-Json -Compress -Depth 6
Write-Output "$Measure measurement finished with isolated shutdown"
