# Run only with the profile fixture in this instance's temporary directory.
function Assert-FlowDraftIdle {
    Start-Sleep -Milliseconds 350
    if((Test-Path -LiteralPath "$root/launch-report.txt") -or (Get-Content -LiteralPath $settingsFile -Raw) -cne $before){
        throw 'dynamic draft launched or changed settings unexpectedly'
    }
}
Invoke-FlowButton $settings '应用管理'
Invoke-FlowButton $settings '启动配置'
$before=Get-Content -LiteralPath $settingsFile -Raw
Set-FlowValue $settings '显示名称' '动态参数样例'
Set-FlowValue $settings '触发别名' 'dynx'
Set-FlowValue $settings '启动参数' '{query} "{env:FLOWGO_SAMPLE}"'
Invoke-FlowButton $settings '测试启动'
$probe=Read-FlowProbe
if($probe[6] -ne '2' -or $probe[7] -cne '{query}|{env:FLOWGO_SAMPLE}'){throw 'disabled dynamic mode changed literals'}
Invoke-FlowButton $settings '启用动态参数'
Invoke-FlowButton $settings '测试启动'
Assert-FlowDraftIdle
Set-FlowValue $settings '启动参数' '{missing}'
Invoke-FlowButton $settings '保存'
Assert-FlowDraftIdle
Set-FlowValue $settings '启动参数' '--project'
Invoke-FlowButton $settings '插入'
Invoke-FlowButton $settings '测试启动'
$probe=Read-FlowProbe
if($probe[6] -ne '2' -or $probe[7] -notin @("--project|$root\Desktop","--project|$root\Tools")){throw 'inserted program directory not passed as one argument'}
Set-FlowValue $settings '启动参数' '{filename} "{env:FLOWGO_SAMPLE}" {{date}} {date} {time}'
Invoke-FlowButton $settings '测试启动'
$probe=Read-FlowProbe
if($probe[6] -ne '5' -or $probe[7] -cnotmatch '^微信\.exe\|alpha beta \{query\}\|\{date\}\|\d{4}-\d\d-\d\d\|\d\d:\d\d:\d\d$'){throw 'draft substitution or single-pass expansion failed'}
Assert-FlowDraftIdle
Set-FlowValue $settings '启动参数' '--text="{query}" --tag={env:FLOWGO_SAMPLE} {filename}'
Save-FlowWindow $settings 'dynamic-arguments'
Invoke-FlowButton $settings '保存'
$p=Read-FlowPreferences
$id=$p.aliases.dynx[0]
if(!$id -or !$p.launch_profiles[$id].dynamic -or $p.history.Count){throw 'template or history mismatch'}
Invoke-FlowLaunch @('--query','dynx')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[6] -ne '3' -or $probe[7] -cne '--text=dynx|--tag=alpha beta {query}|微信.exe'){throw 'saved profile did not resolve at launch'}
Invoke-FlowLaunch @('--query','"dynx -- {date}"')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[6] -ne '1' -or $probe[7] -cne '{date}'){throw 'temporary input was interpreted as a template'}
$p=Read-FlowPreferences
if($p.history[0].id -ne $id -or $p.history[0].count -ne 2 -or $p.launch_profiles[$id].arguments[0] -cne '--text={query}'){throw 'history or original arguments changed'}
foreach($file in @($settingsFile,"$root/flowGo/config/settings.previous")){
    if((Get-Content -LiteralPath $file -Raw).Contains('alpha beta')){throw 'runtime value persisted'}
}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
$en='flowGo Settings'
Invoke-FlowButton $settings 'App Manager'
Invoke-FlowButton $settings 'Launch profiles'
Assert-FlowPreview $settings $en '动态参数样例' $true
$before=Get-Content -LiteralPath $settingsFile -Raw
Set-FlowValue $settings 'Arguments' '{query'
Invoke-FlowButton $settings 'Save'
Assert-FlowPreview $settings $en '{name}' $true
Assert-FlowPreview $settings $en '{{ or }}' $true
Assert-FlowDraftIdle
Set-FlowValue $settings 'Arguments' '{missing}'
Invoke-FlowButton $settings 'Save'
Assert-FlowPreview $settings $en 'Unknown variable' $true
Assert-FlowDraftIdle
Invoke-FlowButton $settings 'Cancel'
$p=Read-FlowPreferences
if($p.aliases.dynx[0] -cne $id -or $p.launch_profiles[$id].arguments[0] -cne '--text={query}'){throw 'language change or cancelled draft changed the template'}
Invoke-FlowLaunch @('--query','dynx')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[6] -ne '3' -or $probe[7] -cne '--text=dynx|--tag=alpha beta {query}|微信.exe'){throw 'English UI changed saved argument expansion'}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow $en
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
Write-Output 'dynamic arguments, literal fallback, missing value, draft, single-pass expansion, saved launch, temporary override, history and English validation passed'
