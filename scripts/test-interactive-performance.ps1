# Invoked from test-performance.ps1 only, against that script's disposable process.
if(!$Measure -or !$root -or !$Release -or !$envTest){throw 'use the desktop performance harness'}

function Assert-FlowOwner([IntPtr]$handle) {
    $owner=0
    if($app.HasExited -or $handle -eq 0 -or
        ![FlowSmoke]::GetWindowThreadProcessId($handle,[ref]$owner) -or $owner -ne $app.Id){
        throw 'test window no longer belongs to the isolated launcher'
    }
}

function Get-FlowQuantiles($values) {
    $sorted=@($values | Sort-Object)
    if(!$sorted.Count){throw 'missing measurements'}
    $stats=[ordered]@{n=$sorted.Count}
    foreach($p in 50,95,99){$stats["p"+$p+"_ms"]=$sorted[[math]::Ceiling($sorted.Count*$p/100)-1]}
    $stats.peak_ms=$sorted[-1]
    $stats
}

function Measure-FlowDisplay {
    $main=Find-FlowWindow 'flowGo'
    Assert-FlowOwner $main
    Start-Sleep -Seconds 3
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($main)
    $tree=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    $labels=@($tree | ForEach-Object {if(!$_.Current.IsOffscreen){$_.Current.Name}})
    $rows=@('设置','资源管理器','终端','记事本','计算器','画图','截图工具','下载','控制面板','任务管理器','系统信息','资源监视器','性能监视器','事件查看器' |
        Where-Object {$labels -contains $_})
    $size=[FlowSmoke+RECT]::new()
    if(![FlowSmoke]::GetClientRect($main,[ref]$size)){throw 'could not measure client area'}
    $dpi=[FlowSmoke]::GetDpiForWindow($main)
    Save-FlowWindow $main 'display' | Out-Host
    if($rows.Count -ne 8){throw "expected eight visible built-in results, observed $($rows.Count)"}
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $samples=@(for($i=0;$i -lt 6;$i++){
        if([FlowSmoke]::Find($app.Id,'flowGo') -ne $main){throw 'launcher hidden during display sample'}
        Get-FlowSample $false
        if($i -ne 5){Start-Sleep -Seconds 1}
    })
    $summary=[ordered]@{
        rows=$rows.Count; client_px=@($size.r,$size.b)
        logical_size=@([math]::Round($size.r*96/$dpi),[math]::Round($size.b*96/$dpi))
        max_private_working_set_B=($samples.private_working_set_B | Measure-Object -Maximum).Maximum
        max_private_commit_B=($samples.private_commit_B | Measure-Object -Maximum).Maximum
    }
    @{summary=$summary;samples=$samples}
}

function Hide-FlowMeasuredWindow([IntPtr]$main) {
    Assert-FlowOwner $main
    if(![FlowSmoke]::IsWindowVisible($main) -or ![FlowSmoke]::PostMessage($main,16,0,0)){
        throw 'cannot use the close-to-tray path'
    }
    $deadline=[Diagnostics.Stopwatch]::StartNew()
    while([FlowSmoke]::IsWindowVisible($main)){
        if($deadline.ElapsedMilliseconds -gt 2000){throw 'did not close to tray'}
        Start-Sleep -Milliseconds 1
    }
}

function Measure-FlowWake {
    $main=Find-FlowWindow 'flowGo'
    $tray=[IntPtr][long]((Get-Content -LiteralPath "$root/flowGo/desktop.endpoint" -Raw).Split(' ')[0])
    Assert-FlowOwner $tray
    if($main -eq $tray -or [FlowSmoke]::IsWindowVisible($tray)){throw 'invalid tray window'}
    $visibilityOnly=$Measure -eq 'Cycles'
    if(!$visibilityOnly){
        # Keep a single client reference for the lifetime of this HWND. Repeated
        # automation tree discovery can keep thousands of server objects alive.
        $node=[System.Windows.Automation.AutomationElement]::FromHandle($main)
        $edit=$node.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$editCondition)
        if(!$edit){throw 'missing launcher edit'}
    }
    Hide-FlowMeasuredWindow $main
    Start-Sleep -Seconds 2
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $resources=@(Get-FlowSample $true)
    $rows=@()
    $stats=@()
    $misses=@()
    $visibleCount=0
    $readyCount=0
    $unavailable=0
    for($i=0;$i -lt 1000;$i++){
        Assert-FlowOwner $main
        Assert-FlowOwner $tray
        if([FlowSmoke]::IsWindowVisible($main)){throw 'unexpected wake before sample'}
        # Target only the tray callback of this test PID. This is not a system keystroke.
        $watch=[Diagnostics.Stopwatch]::StartNew()
        if(![FlowSmoke]::PostMessage($tray,0x8032,1,0x202)){throw 'tray callback unavailable'}
        $seen=$null
        $enabled=$null
        $focus=$null
        $foreground=$false
        while($watch.ElapsedMilliseconds -lt 2000){
            if($app.HasExited){throw 'process exited during wake'}
            if([FlowSmoke]::IsWindowVisible($main)){
                if($null -eq $seen){$seen=[math]::Round($watch.Elapsed.TotalMilliseconds,3)}
                if($visibilityOnly){break}
                if($edit.Current.IsEnabled -and !$edit.Current.IsOffscreen){
                    if($null -eq $enabled){$enabled=[math]::Round($watch.Elapsed.TotalMilliseconds,3)}
                    $foreground=[FlowSmoke]::GetForegroundWindow() -eq $main
                    if($foreground -and $edit.Current.HasKeyboardFocus){
                        $focus=[math]::Round($watch.Elapsed.TotalMilliseconds,3)
                        break
                    }
                    # Report missing focus separately from a missing edit.
                    if($watch.ElapsedMilliseconds -ge 150){break}
                }
            }
            Start-Sleep -Milliseconds 1
        }
        if($null -ne $seen){$visibleCount++}
        if($null -ne $enabled){$readyCount++;$unavailable=0}else{$unavailable++}
        if(!$visibilityOnly -and $unavailable -ge 3){throw 'three consecutive wakes without an enabled edit'}
        if($visibilityOnly){
            if($null -eq $seen){throw 'no visible window during cycle'}
            # Match the observation period of an unfocused UI Automation run.
            $left=150-$watch.ElapsedMilliseconds
            if($left -gt 0){Start-Sleep -Milliseconds $left}
        }elseif($null -eq $focus){$misses+=($i+1)}
        $rows+=[ordered]@{visible_ms=$seen; enabled_ms=$enabled; focused_ms=$focus; foreground=$foreground}
        if([FlowSmoke]::IsWindowVisible($main)){Hide-FlowMeasuredWindow $main}
        Start-Sleep -Milliseconds 5
        if(($i+1)%100 -eq 0){
            $resources+=Get-FlowSample $true
            Write-Host "completed $($i+1)/1000 isolated tray wake cycles"
        }
    }
    for($r=0;$r -lt 3;$r++){
        $start=220*$r+20
        $subset=$rows[$start..($start+199)]
        $round=[ordered]@{}
        foreach($phase in 'visible_ms','enabled_ms','focused_ms'){
            $observations=@($subset | ForEach-Object {if($null -ne $_[$phase]){$_[$phase]}})
            $round[$phase]=if($observations.Count){Get-FlowQuantiles $observations}else{@{n=0}}
        }
        $stats+=$round
    }
    Start-Sleep -Seconds 10
    $last=Get-FlowSample $true
    $summary=[ordered]@{
        total=$rows.Count; visible=$visibleCount; enabled=$readyCount; focused=$rows.Count-$misses.Count
        missed_focus=$misses.Count; rounds=$stats; warmup_per_round=20
        handles_delta=$last.handles-$resources[0].handles
        threads_delta=$last.threads-$resources[0].threads
        commit_delta_B=$last.private_commit_B-$resources[0].private_commit_B
        working_delta_B=$last.private_working_set_B-$resources[0].private_working_set_B
    }
    $method='tray callback to UIA, focus observed until 150 ms once ready'
    if($visibilityOnly){
        $method='tray callback to visible window, no UI Automation'
        foreach($name in 'enabled','focused','missed_focus'){$summary.Remove($name)}
        foreach($round in $stats){$round.Remove('enabled_ms');$round.Remove('focused_ms')}
    }
    @{summary=$summary;method=$method; samples=$rows
      every_100=$resources; released_10s=$last; missed_focus=$misses}
}

# Capture the test HWND only. Keep all pixels in memory and release the DC
# before comparing result glyphs. No screen-wide capture or injected key.
function Read-FlowResultPixels([IntPtr]$main,[Drawing.Graphics]$graphics) {
    Assert-FlowOwner $main
    if(![FlowSmoke]::IsWindowVisible($main)){throw 'launcher hidden during input sample'}
    $dc=$graphics.GetHdc()
    try {
        if(![FlowSmoke]::PrintWindow($main,$dc,3)){throw 'window image unavailable'}
    }finally{
        $graphics.ReleaseHdc($dc)
    }
}

function Measure-FlowInput {
    $main=Find-FlowWindow 'flowGo'
    Assert-FlowOwner $main
    $scale=[FlowSmoke]::GetDpiForWindow($main)/96
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($main)
    $edit=$node.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$editCondition)
    $writer=$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
    $terms=@('notepad','calc')
    $labels=@('记事本','计算器')
    $captures=@()
    $brushes=@()
    $rounds=@()
    $rows=@()
    try{
        for($i=0;$i -lt 3;$i++){
            $bitmap=[Drawing.Bitmap]::new([int](220*$scale),[int](150*$scale))
            $captures+=$bitmap
            $brushes+=[Drawing.Graphics]::FromImage($bitmap)
        }
        for($i=0;$i -lt 2;$i++){
            $pilot=[Diagnostics.Stopwatch]::StartNew()
            $writer.SetValue($terms[$i])
            $setMs=$pilot.ElapsedMilliseconds
            Start-Sleep -Milliseconds 350
            Assert-FlowPreview $main 'flowGo' $labels[$i] $true
            Assert-FlowPreview $main 'flowGo' $labels[1-$i] $false
            $pilot.Restart()
            Read-FlowResultPixels $main $brushes[$i]
            Write-Host "calibration $i set_ms=$setMs print_window_ms=$($pilot.ElapsedMilliseconds)"
        }
        # Compare only pixels below the edit. Choose different positions on
        # multiple scanlines to distinguish the two rendered result titles.
        $points=@()
        for($y=[int](80*$scale);$y -lt 145*$scale;$y+=2){
            for($x=[int](62*$scale);$x -lt 188*$scale;$x+=2){
                $a=$captures[0].GetPixel($x,$y).ToArgb()
                $b=$captures[1].GetPixel($x,$y).ToArgb()
                if($a -ne $b){
                    $points+=@(@{x=$x;y=$y;colors=@($a,$b)})
                    break
                }
            }
        }
        if($points.Count -lt 8){throw 'insufficient distinct pixels in reference results'}
        for($r=1;$r -le 3;$r++){
            $values=@()
            for($i=0;$i -lt 220;$i++){
                $choice=$i%2
                $watch=[Diagnostics.Stopwatch]::StartNew()
                $writer.SetValue($terms[$choice])
                $submitted=[math]::Round($watch.Elapsed.TotalMilliseconds,3)
                $attempts=0
                do{
                    $attempts++
                    Read-FlowResultPixels $main $brushes[2]
                    if($attempts -eq 1){$first=[math]::Round($watch.Elapsed.TotalMilliseconds,3)}
                    $match=$true
                    foreach($pixel in $points){
                        if($captures[2].GetPixel($pixel.x,$pixel.y).ToArgb() -ne $pixel.colors[$choice]){
                            $match=$false
                            break
                        }
                    }
                    if(!$match){Start-Sleep -Milliseconds 1}
                }while(!$match -and ($watch.Elapsed.TotalMilliseconds-$submitted) -lt 2000)
                $ms=[math]::Round($watch.Elapsed.TotalMilliseconds,3)
                if(!$match -or $writer.Current.Value -cne $terms[$choice]){throw "result mismatch in round $r sample $i"}
                if($i -ge 20){
                    $values+=$ms
                    $rows+=@{round=$r;ms=$ms;captures=$attempts;set_ms=$submitted;first_capture_ms=$first}
                }
            }
            $round=Get-FlowQuantiles $values
            $subset=@($rows | Where-Object round -eq $r)
            $round.set_value=Get-FlowQuantiles $subset.set_ms
            $round.first_capture=Get-FlowQuantiles @($subset | ForEach-Object {[math]::Round($_.first_capture_ms-$_.set_ms,3)})
            $rounds+=$round
            Write-Host "measured 200 input samples in round $r"
        }
        $summary=[ordered]@{reference_pixels=$points.Count; rounds=$rounds; warmup_per_round=20; failures=0}
        @{summary=$summary;method='UIA value to PrintWindow result pixels, including capture';samples=$rows}
    }finally{
        foreach($item in $brushes){$item.Dispose()}
        foreach($item in $captures){$item.Dispose()}
    }
}
