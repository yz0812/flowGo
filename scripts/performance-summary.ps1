# Pure calculations shared by live measurements and offline regression fixtures.
function Get-FlowQuantiles($values) {
    $sorted=@($values | Sort-Object)
    if(!$sorted.Count){throw 'missing measurements'}
    $stats=[ordered]@{n=$sorted.Count}
    foreach($p in 50,95,99){$stats["p"+$p+"_ms"]=$sorted[[math]::Ceiling($sorted.Count*$p/100)-1]}
    $stats.peak_ms=$sorted[-1]
    $stats
}

function Add-FlowDesktopCounts($summary, $rows){
    $counts=[ordered]@{}
    foreach($state in "active","inactive","unknown"){
        $counts[$state]=@($rows | Where-Object { $_.input_desktop -eq $state }).Count
    }
    $summary.input_desktop=$counts
    $summary.any_foreground=@($rows | Where-Object { $_.any_foreground }).Count
}

# Keep phase timings for diagnosis. Report focus percentiles only for full
# batches with an active input desktop at both visibility and focus.
function Get-FlowFocusStats($rows, $field, [int]$expected) {
    if($rows.Count -ne $expected){throw "expected $expected samples, received $($rows.Count)"}
    $values=@(foreach($row in $rows){
        if($row.input_desktop -eq 'active' -and $row.focus_desktop -eq 'active' -and
            $null -ne $row.foreground_ms -and $null -ne $row.keyboard_ms -and $null -ne $row[$field] -and
            $row[$field] -ge $row.foreground_ms -and $row[$field] -ge $row.keyboard_ms){
            $row[$field]
        }
    })
    if($values.Count -eq $expected){return Get-FlowQuantiles $values}
    [ordered]@{n=$values.Count;missing=$expected-$values.Count}
}

function Get-FlowStartupSummary($rows) {
    $focus=Get-FlowFocusStats $rows 'focused_edit_ms' 20
    $summary=[ordered]@{total=$rows.Count; focused=$focus.n; failed=($rows.Count-$focus.n)}
    Add-FlowDesktopCounts $summary $rows
    foreach($phase in 'visible_ms','foreground_ms','keyboard_ms','enabled_edit_ms'){
        $observations=@($rows | ForEach-Object {if($null -ne $_[$phase]){$_[$phase]}} | Sort-Object)
        $summary[$phase]=[ordered]@{n=$observations.Count}
        if($observations.Count){$summary[$phase].p95=$observations[[math]::Ceiling($observations.Count*0.95)-1]}
    }
    if($focus.n -eq $rows.Count){
        foreach($key in 'p50_ms','p95_ms','p99_ms'){$summary[$key]=$focus[$key]}
        $summary.max_ms=$focus.peak_ms
    }
    $summary
}

function Get-FlowWakeRounds($rows) {
    if($rows.Count -ne 1000){throw 'expected 1000 wake samples'}
    $stats=@()
    for($r=0;$r -lt 3;$r++){
        $start=220*$r+20
        $subset=$rows[$start..($start+199)]
        $round=[ordered]@{}
        foreach($phase in 'visible_ms','enabled_ms','foreground_ms','keyboard_ms'){
            $observations=@($subset | ForEach-Object {if($null -ne $_[$phase]){$_[$phase]}})
            $round[$phase]=if($observations.Count){Get-FlowQuantiles $observations}else{@{n=0}}
        }
        $round.focused_ms=Get-FlowFocusStats $subset 'focused_ms' 200
        $stats+=$round
    }
    $stats
}
