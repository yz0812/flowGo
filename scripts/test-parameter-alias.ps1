# Only runs inside the profile fixture. Do not activate a web result.
function Assert-FlowParameterInput([string]$label,[string]$text){
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne $launcher){throw 'unexpected launcher'}
    $tag=if($label -eq '搜索 GitHub'){113}elseif($label -eq '输入临时参数'){128}else{44}
    if(![FlowSmoke]::HeaderIsClient($app.Id,$launcher,[int[]]@($tag,651,687))){throw 'launcher header is outside the client area'}
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($launcher)
    $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    if($label -eq '搜索 GitHub' -and !($children | Where-Object { $_.Current.Name -ceq 'https://github.com/search?q=rust%20cpui' })){
        throw 'encoded GitHub address not displayed'
    }
    foreach($child in $children){
        $pattern=$null
        if($child.Current.Name -eq $label -and $child.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$pattern)){
            if($pattern.Current.Value -cne $text){throw "unexpected editable text in $label"}
            return
        }
    }
    throw "missing parameter input $label"
}
function Open-FlowParameterSettings {
    Invoke-FlowButton $settings '搜索与启动'
    Invoke-FlowButton $settings '别名与参数'
    Invoke-FlowButton $settings '管理绑定'
}
Invoke-FlowButton $settings '应用管理'
Invoke-FlowButton $settings '启动配置'
Set-FlowValue $settings '显示名称' '空格传参测试'
Set-FlowValue $settings '触发别名' 'vm'
Invoke-FlowButton $settings '保存'
$p=Read-FlowPreferences
$id=$p.aliases.vm[0]
if(!$id -or $p.parameter_aliases.Count){throw 'unexpected initial parameter binding'}
Open-FlowParameterSettings
Invoke-FlowButton $settings '延迟执行'
Invoke-FlowButton $settings '允许此别名自动执行当前目标'
Invoke-FlowButton $settings '空格后输入临时参数'
Save-FlowWindow $settings 'parameter-settings'
Invoke-FlowButton $settings '保存绑定'
$p=Read-FlowPreferences
if($p.parameter_aliases.vm -ne $id -or $p.quick_aliases.Count){throw 'space and quick modes must be exclusive'}

Invoke-FlowLaunch @('--query','"gh rust cpui"')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowParameterInput '搜索 GitHub' 'rust cpui'
Save-FlowWindow $launcher 'github-tag'
Invoke-FlowButton $launcher '退出参数模式'
Assert-FlowParameterInput '搜索应用、文件或命令' 'gh'
Set-FlowValue $launcher '搜索应用、文件或命令' 'vm '
Assert-FlowParameterInput '输入临时参数' ''
Invoke-FlowEnter $launcher
Start-Sleep -Milliseconds 500
if((Test-Path -LiteralPath "$root/launch-report.txt") -or (Read-FlowPreferences).history.Count){throw 'empty input ran a program'}
Set-FlowValue $launcher '输入临时参数' '--project "Demo App" -- {date}'
Save-FlowWindow $launcher 'argument-tag'
Assert-FlowParameterInput '输入临时参数' '--project "Demo App" -- {date}'
if((Test-Path -LiteralPath "$root/launch-report.txt") -or (Read-FlowPreferences).history.Count){throw 'typed arguments reached automatic execution'}
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[6] -ne '4' -or $probe[7] -cne '--project|Demo App|--|{date}'){throw 'literal arguments were split or substituted'}
Invoke-FlowLaunch @('--query','"vm -- --other"')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowEnter $launcher
$probe=Read-FlowProbe
if($probe[6] -ne '1' -or $probe[7] -cne '--other'){throw 'explicit separator was not preserved'}
# The child can write its report before the parent finishes its atomic history write.
for($attempt=0;$attempt -lt 40;$attempt++){
    $p=Read-FlowPreferences
    if($p.history.Count -and $p.history[0].count -eq 2){break}
    Start-Sleep -Milliseconds 100
}
if($p.history[0].id -ne $id -or $p.history[0].count -ne 2 -or $p.launch_profiles[$id].arguments.Count){throw 'temporary mode changed saved profile'}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Open-FlowParameterSettings
Invoke-FlowButton $settings '空格后输入临时参数'
Invoke-FlowButton $settings '保存绑定'
if((Read-FlowPreferences).parameter_aliases.Count){throw 'parameter mode not revoked'}
foreach($file in @($settingsFile,"$root/flowGo/config/settings.previous")){
    if((Get-Content -LiteralPath $file -Raw) -match 'Demo App|--other|parameter_aliases'){throw 'temporary arguments or revoked binding persisted'}
}
Invoke-FlowLaunch @('--query','"vm regular words"')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowParameterInput '搜索应用、文件或命令' 'vm regular words'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
Write-Output 'parameter alias consent, exclusive mode, GitHub label, empty input, literal arguments, separator, privacy and revocation passed'
