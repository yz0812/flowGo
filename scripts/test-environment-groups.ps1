# Only dot-sourced by the isolated test-desktop profile scenario. No credential lookup.
function Get-FlowGroupControls {
    if([FlowSmoke]::Find($app.Id,'flowGo 设置') -ne $settings){throw 'unexpected settings window'}
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($settings)
    $node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
}
function Assert-FlowGroupProbe([string]$sample,[string]$base) {
    $probe=Read-FlowProbe
    if(($probe[0..4] -join ',') -cne "$sample,$base,true,true,true" -or $probe[6] -ne '2' -or $probe[7] -cne "$sample|$base"){
        throw 'unexpected child environment, working directory, PATH or dynamic arguments'
    }
}
Invoke-FlowButton $settings '应用管理'
Invoke-FlowButton $settings '启动配置'
Set-FlowValue $settings '显示名称' '共享环境样例'
Set-FlowValue $settings '触发别名' 'envx'
Set-FlowValue $settings '启动参数' '{env:FLOWGO_SAMPLE} {env:FLOWGO_BASE}'
Set-FlowValue $settings '工作目录' (Join-Path $root '项目甲 资料')
Invoke-FlowButton $settings '启用动态参数'
Invoke-FlowButton $settings '进程环境'
Invoke-FlowButton $settings '管理环境组'
Set-FlowValue $settings '组名' '项目开发'
Invoke-FlowButton $settings '添加变量'
Set-FlowValue $settings '变量名 1' 'FLOWGO_SAMPLE'
Set-FlowValue $settings '变量值 1' 'shared'
Invoke-FlowButton $settings '添加变量'
Set-FlowValue $settings '变量名 2' 'FLOWGO_BASE'
Set-FlowValue $settings '变量值 2' 'group-base'
Set-FlowValue $settings 'PATH 前置目录' (Join-Path $root 'before')
Set-FlowValue $settings 'PATH 后置目录' (Join-Path $root 'after')
Save-FlowWindow $settings 'group-editor'
Invoke-FlowButton $settings '保存环境组'
$p=Read-FlowPreferences
$key=@($p.environment_groups.Keys)[0]
if(!$key -or $p.environment_groups[$key].name -ne '项目开发' -or $p.launch_profiles.Count -or $p.aliases.envx){throw 'independent group save failed'}
Invoke-FlowButton $settings '测试启动'
Assert-FlowGroupProbe 'shared' 'group-base'
Invoke-FlowButton $settings '添加变量'
Set-FlowValue $settings '变量名 1' 'flowgo_sample'
Set-FlowValue $settings '变量值 1' 'override'
Invoke-FlowButton $settings '测试启动'
Assert-FlowGroupProbe 'override' 'group-base'

# Validate only. Never test-launch a draft with a credential reference.
$before=Get-Content -LiteralPath $settingsFile -Raw
Invoke-FlowButton $settings '添加凭据引用'
Set-FlowValue $settings '凭据变量名 1' 'FLOWGO_SAMPLE'
Set-FlowValue $settings '凭据引用名 1' 'fixture-placeholder'
Invoke-FlowButton $settings '保存'
if((Get-Content -LiteralPath $settingsFile -Raw) -cne $before){throw 'duplicate variable was accepted'}
Set-FlowValue $settings '凭据变量名 1' 'flowgo_base'
Save-FlowWindow $settings 'group-reference'
Invoke-FlowButton $settings '保存'
if((Get-Content -LiteralPath $settingsFile -Raw) -cne $before -or (Test-Path -LiteralPath "$root/launch-report.txt")){throw 'credential reference reached arguments'}
Invoke-FlowButton $settings '删除凭据引用 1'
Invoke-FlowButton $settings '保存'
$p=Read-FlowPreferences
$id=$p.aliases.envx[0]
if(!$id -or $p.launch_profiles[$id].environment.group -ne $key -or $p.launch_profiles[$id].environment.credentials.Count -or $p.history.Count){throw 'saved profile lost its group or retained a credential'}
Invoke-FlowButton $settings '复制'
Set-FlowValue $settings '显示名称' '另一个配置'
Set-FlowValue $settings '触发别名' 'envy'
Invoke-FlowButton $settings '保存'
$p=Read-FlowPreferences
$copy=$p.aliases.envy[0]
if(!$copy -or $copy -eq $id -or $p.launch_profiles[$copy].environment.group -ne $key){throw 'shared group was not reused'}
Invoke-FlowButton $settings '进程环境'
Invoke-FlowButton $settings '管理环境组'
$buttons=@(Get-FlowGroupControls | Where-Object { $_.Current.Name -eq '删除' })
if(!$buttons.Count -or $buttons[0].Current.IsEnabled){throw 'used group deletion enabled'}
Set-FlowValue $settings '组名' '共享开发'
Set-FlowValue $settings '变量值 2' 'renamed'
Invoke-FlowButton $settings '保存环境组'
$p=Read-FlowPreferences
if($p.environment_groups[$key].name -ne '共享开发'){throw 'renaming changed group identity'}
Invoke-FlowButton $settings '管理环境组'
Invoke-FlowButton $settings '新建环境组'
Set-FlowValue $settings '组名' '共享开发'
Invoke-FlowButton $settings '保存环境组'
if((Read-FlowPreferences).environment_groups.Count -ne 1){throw 'duplicate group accepted'}
Set-FlowValue $settings '组名' '未使用的组'
Invoke-FlowButton $settings '保存环境组'
Invoke-FlowButton $settings '管理环境组'
Invoke-FlowButton $settings '删除' 1
Save-FlowWindow $settings 'group-confirm'
Invoke-FlowButton $settings '取消删除'
if((Read-FlowPreferences).environment_groups.Count -ne 2){throw 'cancel removed the group'}
Invoke-FlowButton $settings '删除' 1
Invoke-FlowButton $settings '确认删除'
Invoke-FlowButton $settings '返回启动配置'
$p=Read-FlowPreferences
if($p.environment_groups.Count -ne 1 -or !$p.environment_groups.ContainsKey($key)){throw 'wrong group deleted'}
foreach($alias in @('envx','envy')){
    Invoke-FlowLaunch @('--query',$alias)
    $launcher=Find-FlowWindow 'flowGo'
    Invoke-FlowEnter $launcher
    Assert-FlowGroupProbe 'override' 'renamed'
}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
Invoke-FlowButton $settings 'App Manager'
Invoke-FlowButton $settings 'Launch profiles'
Invoke-FlowButton $settings 'Environment'
Invoke-FlowButton $settings 'Manage groups'
Assert-FlowPreview $settings 'flowGo Settings' '共享开发' $true
$before=Get-Content -LiteralPath $settingsFile -Raw
Invoke-FlowButton $settings 'New group'
Set-FlowValue $settings 'Group name' '共享开发'
Invoke-FlowButton $settings 'Save group'
Assert-FlowPreview $settings 'flowGo Settings' 'Group name already in use' $true
Invoke-FlowButton $settings 'Back to profile'
if((Get-Content -LiteralPath $settingsFile -Raw) -cne $before){throw 'duplicate group changed saved profiles in English'}
Invoke-FlowButton $settings 'Cancel'
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
Write-Output 'environment groups, preserved launch draft, overrides, PATH, protected arguments, reuse, rename, deletion and English duplicate validation passed'
