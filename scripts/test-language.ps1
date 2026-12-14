# Use only the isolated windows and configuration from test-desktop.ps1.
function Assert-LanguageQuery([string]$expected) {
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($launcher)
    foreach($child in $node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)){
        $pattern=$null
        if($child.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$pattern) -and $pattern.Current.Value -ceq $expected){return}
    }
    throw 'query changed while switching language'
}
function Stop-LanguageDesktop([string]$button) {
    Invoke-FlowButton $settings $button
    if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0 -or (Test-Path "$root/flowGo/desktop.endpoint")){throw 'incomplete shutdown'}
}
$systemEnglish=(([FlowSmoke]::GetUserDefaultUILanguage() -band 0x3ff) -eq 9)
$zh='flowGo 设置'
$en='flowGo Settings'
$initialTitle=if($systemEnglish){$en}else{$zh}
$null=Find-FlowWindow 'flowGo'
Invoke-FlowLaunch @('--files')
$filesWindow=Find-FlowWindow $(if($systemEnglish){'flowGo File Search'}else{'flowGo 文件搜索'})
Invoke-FlowLaunch @('--query','微信')
$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow $initialTitle
if($systemEnglish){Invoke-FlowButton $settings '简体中文'}
Assert-FlowPreview $settings $zh '界面语言' $true
Assert-LanguageQuery '微信'
$lock=[System.IO.File]::Open($settingsFile,'Open','Read','Read')
try {
    Invoke-FlowButton $settings 'English'
    Assert-FlowPreview $settings $zh '重试保存' $true
} finally {$lock.Dispose()}
Invoke-FlowButton $settings '重试保存'
Assert-FlowPreview $settings $en 'Global hotkey' $true
Assert-FlowPreview $filesWindow 'flowGo File Search' 'Open File Index Settings' $true
Assert-LanguageQuery '微信'
Save-FlowWindow $settings 'english'
Save-FlowWindow $filesWindow 'files-en'
Save-FlowWindow $launcher 'launcher-en'
Invoke-FlowButton $settings 'Appearance'
Assert-FlowPreview $settings $en 'Accent color' $true
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings 'Open guide'
$guide=Find-FlowWindow 'Welcome to flowGo'
$lock=[System.IO.File]::Open($settingsFile,'Open','Read','Read')
try {
    Invoke-FlowButton $settings '简体中文'
    Assert-FlowPreview $settings $en 'Retry save' $true
    Assert-FlowPreview $guide 'Welcome to flowGo' 'Change hotkey' $true
    if((Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.language -ne 'English'){throw 'failed write changed stored language'}
} finally {$lock.Dispose()}
Invoke-FlowButton $settings 'Retry save'
Assert-FlowPreview $guide 'flowGo · 首次引导' '随时唤起' $true
Assert-FlowPreview $filesWindow 'flowGo 文件搜索' '前往文件索引设置' $true
Invoke-FlowButton $guide '取消'
Invoke-FlowButton $settings 'English'
Set-FlowValue $launcher 'Search apps, files or commands' 'wx'
Assert-LanguageQuery 'wx'
Assert-FlowPreview $launcher 'flowGo' '微信' $true
Stop-LanguageDesktop 'Quit flowGo'
$app=Start-Process -FilePath $exe -ArgumentList '--settings' -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/restart.err"
$settings=Find-FlowWindow $en
Assert-FlowPreview $settings $en 'General' $true
# Make the first restore point explicitly Chinese, independent of Windows language.
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings 'English'
Invoke-FlowButton $settings 'Read-only MCP'
$beforeMcp=(Get-FileHash -LiteralPath $settingsFile).Hash
Invoke-FlowButton $settings 'Grant access'
Assert-FlowPreview $settings $en 'New client access' $true
Assert-FlowPreview $settings $en 'No write access' $true
Set-FlowValue $settings 'Client name' '本机测试'
Invoke-FlowButton $settings 'Back'
Invoke-FlowButton $settings 'Diagnostics'
Assert-FlowPreview $settings $en 'No listening port or stdio forwarding' $true
Assert-FlowPreview $settings $en '<PLACEHOLDER_TOKEN>' $true
Invoke-FlowButton $settings 'Back'
if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $beforeMcp){throw 'MCP preview changed preferences'}
Invoke-FlowButton $settings 'Privacy & Diagnostics'
Invoke-FlowButton $settings 'Open logs'
Assert-FlowPreview $settings $en 'Filter local logs' $true
Invoke-FlowButton $settings 'Back'
$beforeRestore=(Get-FileHash -LiteralPath $settingsFile).Hash
Invoke-FlowButton $settings 'Restore points'
Invoke-FlowButton $settings 'Preview'
Assert-FlowPreview $settings $en 'Simplified Chinese' $true
Save-FlowWindow $settings 'restore-en'
Invoke-FlowButton $settings 'Cancel'
if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $beforeRestore){throw 'restore preview changed the file'}
Invoke-FlowButton $settings 'Preview'
Invoke-FlowButton $settings 'Confirm restore'
Assert-FlowPreview $settings $zh '已应用恢复点' $true
if((Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.language -ne 'SimplifiedChinese'){throw 'language not restored'}
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '跟随系统'
if((Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.language -ne 'System'){throw 'language not reset'}
Stop-LanguageDesktop $(if($systemEnglish){'Quit flowGo'}else{'彻底退出 flowGo'})
Write-Output 'Language save failure, switching, guide, launcher, file window, pinyin, restart, logs and restore passed'
