#Requires -Version 7.4
# Synthetic measurements only. Does not launch the desktop program.
$ErrorActionPreference='Stop'
. "$PSScriptRoot/performance-summary.ps1"

$rows=@(foreach($i in 1..1000){
    [ordered]@{
        input_desktop='active'; focus_desktop='active'; any_foreground=$true
        visible_ms=0; foreground_ms=0; keyboard_ms=1; enabled_edit_ms=1; enabled_ms=1
        focused_edit_ms=$i; focused_ms=$i
    }
})
$startup=Get-FlowStartupSummary $rows[0..19]
if($startup.p95_ms -ne 19 -or $startup.max_ms -ne 20 -or $startup.failed){throw 'complete startup'}
foreach($case in @(
    @{input_desktop='inactive'}, @{focus_desktop='inactive'}, @{focus_desktop='unknown'},
    @{focus_desktop=$null}, @{keyboard_ms=$null}, @{foreground_ms=$null}, @{focused_edit_ms=$null},
    @{keyboard_ms=21}
)){
    $old=$rows[19]
    $rows[19]=$old + @{}
    foreach($key in $case.Keys){$rows[19][$key]=$case[$key]}
    $startup=Get-FlowStartupSummary $rows[0..19]
    if($startup.focused -ne 19 -or $startup.failed -ne 1 -or $startup.Contains('p95_ms') -or
       $startup.enabled_edit_ms.n -ne 20){throw "partial startup $($case.Keys)"}
    $rows[19]=$old
}
# Misses in warmup and post-measurement cycles must not affect the three timed rounds.
foreach($i in 0,19,220,239,440,459,660,999){$rows[$i].focused_ms=$null}
$rounds=@(Get-FlowWakeRounds $rows)
if($rounds.Count -ne 3 -or ($rounds.focused_ms.p95_ms -join ',') -ne '210,430,650'){throw 'wake boundaries'}
$rows[240].focus_desktop='inactive'
$rows[439].focused_ms=$null
$rounds=@(Get-FlowWakeRounds $rows)
if($rounds[1].focused_ms.n -ne 198 -or $rounds[1].focused_ms.missing -ne 2 -or
    $rounds[1].focused_ms.Contains('p95_ms') -or $rounds[1].visible_ms.n -ne 200 -or
    $rounds[2].focused_ms.p95_ms -ne 650){throw 'partial wake'}
foreach($sample in $rows){$sample.input_desktop='unknown'}
$rounds=@(Get-FlowWakeRounds $rows)
if($rounds[0].focused_ms.n -ne 0 -or $rounds[0].focused_ms.Contains('p50_ms')){throw 'unknown desktop'}
try{Get-FlowWakeRounds $rows[0..998]; throw 'truncated samples accepted'}
catch{if($_.Exception.Message -ne 'expected 1000 wake samples'){throw}}
Write-Output 'Startup and wake measurement summaries passed'
