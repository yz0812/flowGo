# Dot-sourced by test-desktop.ps1 only in its isolated profile fixture.
function Open-FlowProfileList([IntPtr]$window) {
    # Use the accessible menu button on this instance only.
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne $window){throw 'unexpected test launcher'}
    Invoke-FlowButton $window '操作'
    Save-FlowWindow $window 'profile-actions'
    Move-FlowChoice $window
    Invoke-FlowEnter $window
    Start-Sleep -Milliseconds 400
    Save-FlowWindow $window 'choose-profile'
}
function Move-FlowChoice([IntPtr]$window) {
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne $window){throw 'unexpected test launcher'}
    [void][FlowSmoke]::PostMessage($window,256,40,0x01500001)
    [void][FlowSmoke]::PostMessage($window,257,40,-1051721727)
    Start-Sleep -Milliseconds 200
}
function Read-FlowPreferences {
    (Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
}
function Read-FlowProbe {
    $report=Join-Path $root 'launch-report.txt'
    for($i=0;$i -lt 40;$i++){
        if(Test-Path -LiteralPath $report){
            $lines=[IO.File]::ReadAllLines($report)
            if($lines.Length -ge 7){
                Remove-Item -LiteralPath $report
                return $lines
            }
        }
        Start-Sleep -Milliseconds 100
    }
    throw 'profile fixture was not started'
}
if($ParameterAlias){
    . "$PSScriptRoot/test-parameter-alias.ps1"
    return
}
if($EnvironmentGroups){
    . "$PSScriptRoot/test-environment-groups.ps1"
    return
}
if($DynamicArguments){
    . "$PSScriptRoot/test-dynamic-arguments.ps1"
    return
}
Invoke-FlowButton $settings '应用管理'
Invoke-FlowButton $settings '启动配置'
$before=Get-Content -LiteralPath $settingsFile -Raw
Set-FlowValue $settings '显示名称' '项目甲工作区'
Set-FlowValue $settings '触发别名' 'terma'
Set-FlowValue $settings '启动参数' '--profile="Project Alpha" "项目甲 资料" "" --reuse-tab'
Set-FlowValue $settings '工作目录' (Join-Path $root '项目甲 资料')
Invoke-FlowButton $settings '加入收藏'
Save-FlowWindow $settings 'profile-editor'
Invoke-FlowButton $settings '进程环境'
Invoke-FlowButton $settings '添加变量'
Set-FlowValue $settings '变量名 1' 'FLOWGO_SAMPLE'
Set-FlowValue $settings '变量值 1' 'child-only'
Set-FlowValue $settings 'PATH 前置目录' (Join-Path $root 'before')
Set-FlowValue $settings 'PATH 后置目录' (Join-Path $root 'after')
Save-FlowWindow $settings 'profile-environment'
Invoke-FlowButton $settings '测试启动'
$probe=Read-FlowProbe
if(($probe[0..4] -join ',') -cne 'child-only,inherited,true,true,true' -or $probe[6] -ne '4' -or $probe[7] -cne '--profile=Project Alpha|项目甲 资料||--reuse-tab'){throw "draft test failed $probe"}
if((Get-Content -LiteralPath $settingsFile -Raw) -ne $before){throw 'draft changed settings before explicit save'}
Invoke-FlowButton $settings '继承父进程环境'
Invoke-FlowButton $settings '测试启动'
$probe=Read-FlowProbe
if(($probe[0..5] -join ',') -cne 'child-only,,true,true,true,2'){throw "inheritance switch failed $probe"}
Invoke-FlowButton $settings '继承父进程环境'
Invoke-FlowButton $settings '窗口与权限'
Invoke-FlowButton $settings '最大化'
Save-FlowWindow $settings 'profile-policy'
Invoke-FlowButton $settings '以管理员身份启动'
Invoke-FlowButton $settings '保存'
if((Get-Content -LiteralPath $settingsFile -Raw) -ne $before){throw 'elevated environment override was saved'}
Invoke-FlowButton $settings '以管理员身份启动'
Invoke-FlowButton $settings '基本与参数'
Invoke-FlowButton $settings '保存'
$p=Read-FlowPreferences
$id=$p.aliases.terma[0]
if(!$id -or !$p.launch_profiles.ContainsKey($id) -or $p.favorites -notcontains $id -or $p.history.Count){throw 'saved profile mismatch'}
if($p.launch_profiles[$id].policy.state -ne 'Maximized' -or $p.launch_profiles[$id].policy.administrator){throw 'window policy mismatch'}
Invoke-FlowButton $settings '复制'
Set-FlowValue $settings '显示名称' '离线调试模式'
Set-FlowValue $settings '触发别名' 'termd,terma'
Set-FlowValue $settings '启动参数' '--debug'
Invoke-FlowButton $settings '在启动列表单独显示'
Invoke-FlowButton $settings '保存'
Save-FlowWindow $settings 'alias-conflict'
Invoke-FlowButton $settings '替换原绑定'
Invoke-FlowButton $settings '取消'
if((Read-FlowPreferences).launch_profiles.Count -ne 1){throw 'conflict cancellation leaked partial data'}
Invoke-FlowButton $settings '保存'
Invoke-FlowButton $settings '保存绑定'
for($i=0;$i -lt 40;$i++){
    $p=Read-FlowPreferences
    if($p.aliases.ContainsKey('termd')){break}
    Start-Sleep -Milliseconds 120
}
if($i -eq 40){
    Save-FlowWindow $settings 'binding-failure'
    throw 'profile and merged aliases were not committed'
}
$copy=$p.aliases.termd[0]
if($p.launch_profiles.Count -ne 2 -or $copy -eq $id -or $p.favorites -contains $copy -or $p.launch_profiles[$copy].independent){throw 'profile copy bindings leaked'}
if($p.aliases.terma.Count -ne 2 -or $p.alias_defaults.ContainsKey('terma')){throw 'merge must require a manual choice'}
Save-FlowWindow $settings 'profile-list'
Invoke-FlowLaunch @('--query','terma')
$launcher=Find-FlowWindow 'flowGo'
Save-FlowWindow $launcher 'manual-alias'
Invoke-FlowEnter $launcher
Start-Sleep -Milliseconds 410
if((Test-Path -LiteralPath "$root/launch-report.txt") -or [FlowSmoke]::Find($app.Id,'flowGo') -ne $launcher){throw 'ambiguous Enter executed a target'}
Move-FlowChoice $launcher
Open-FlowProfileList $launcher
Move-FlowChoice $launcher
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[7] -cne '--debug'){throw "menu did not launch the selected configuration $probe"}
Invoke-FlowLaunch @('--query','termd')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[0] -cne 'child-only' -or $probe[7] -cne '--debug'){throw "alias launched wrong profile $probe"}
if((Read-FlowPreferences).history[0].id -ne $copy){throw 'profile history was not independent'}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '搜索与启动'
Invoke-FlowButton $settings '别名与参数'
Invoke-FlowButton $settings '管理绑定'
Invoke-FlowButton $settings '上移' 1
Invoke-FlowButton $settings '首项优先'
Invoke-FlowButton $settings '保存绑定'
$p=Read-FlowPreferences
if($p.alias_defaults.terma -ne $copy -or $p.aliases.terma[0] -ne $copy){throw 'preferred alias order not saved'}
Invoke-FlowLaunch @('--query','terma')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[7] -cne '--debug'){throw 'preferred profile did not launch'}
Invoke-FlowLaunch @('--query','"terma -- --temporary"')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[7] -cne '--temporary' -or (Read-FlowPreferences).launch_profiles[$copy].arguments[0] -ne '--debug'){throw "temporary arguments persisted or were dropped $probe"}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '应用管理'
Invoke-FlowButton $settings '启动配置'
Invoke-FlowButton $settings '删除' 1
Invoke-FlowButton $settings '取消删除'
if((Read-FlowPreferences).launch_profiles.Count -ne 2){throw 'cancel mutated live profiles'}
Invoke-FlowButton $settings '删除' 1
Invoke-FlowButton $settings '确认删除'
$p=Read-FlowPreferences
if($p.launch_profiles.Count -ne 1 -or $p.alias_defaults.ContainsKey('terma') -or $p.aliases.terma[0] -ne $id -or $p.aliases.ContainsKey('termd') -or $p.history.id -contains $copy){throw 'profile deletion left stale bindings'}
Invoke-FlowButton $settings '删除'
Invoke-FlowButton $settings '确认删除'
$p=Read-FlowPreferences
if($p.launch_profiles.Count -or $p.favorites -contains $id -or $p.aliases.ContainsKey('terma') -or $p.history.id -contains $id){throw 'original bindings remain'}
Invoke-FlowLaunch @('--query','微信')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[0] -cne 'parent' -or $probe[1] -cne 'inherited' -or $probe[2] -ne 'false' -or $probe[6] -ne '0'){throw "parent environment changed $probe"}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
Write-Output 'profile tests passed'
