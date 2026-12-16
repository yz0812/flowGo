# Use only the isolated windows and configuration from test-desktop.ps1.
# Read only the popup of the isolated desktop. No shell icon lookup or global input.
function Assert-FlowTray([string[]]$Expected) {
    $tray=[IntPtr][long]((Get-Content -LiteralPath "$root/flowGo/desktop.endpoint" -Raw).Split(' ')[0])
    if($app.HasExited -or [FlowSmoke]::TrayLabels($app.Id,$tray)){throw 'Unexpected initial tray state'}
    if(![FlowSmoke]::PostMessage($tray,0x8032,1,0x205)){throw 'Tray callback unavailable'}
    try {
        for($i=0;$i -lt 40;$i++){
            Start-Sleep -Milliseconds 60
            $actual=[FlowSmoke]::TrayLabels($app.Id,$tray)
            if($actual){break}
        }
        if(($actual -join '|') -cne ($Expected -join '|')){throw "Unexpected tray labels $($actual -join '|')"}
        Write-Output "Native tray verified $($actual -join ' / ')"
    } finally {
        if(!$app.HasExited){[void][FlowSmoke]::PostMessage($tray,0x1f,0,0)} # WM_CANCELMODE
    }
    for($i=0;$i -lt 30;$i++){
        if(![FlowSmoke]::TrayLabels($app.Id,$tray)){return}
        Start-Sleep -Milliseconds 60
    }
    throw 'Native flowGo menu did not close'
}
function Test-LanguageDisplays {
    $seen=@()
    $i=0
    foreach($monitor in [FlowSmoke]::Monitors()){
        if($app.HasExited -or ![FlowSmoke]::MoveSettings($app.Id,$settings,$en,$monitor)){throw 'Cannot position test settings'}
        Start-Sleep -Milliseconds 500
        if(![FlowSmoke]::OnMonitor($settings,$monitor)){throw 'Settings did not reach the target display'}
        $dpi=[FlowSmoke]::GetDpiForWindow($settings)
        if($dpi -le 0){throw 'Missing settings DPI'}
        $seen+=$dpi
        Assert-FlowPreview $settings $en 'Search Settings' $true
        Assert-FlowPreview $settings $en 'Hide when unfocused' $true
        Assert-LanguageQuery '微信'
        Save-FlowWindow $settings "english-display-$i-$dpi"
        $i++
    }
    if(!$seen){throw 'No display found'}
    if(@($seen | Select-Object -Unique).Count -lt 2){Write-Output "Mixed DPI not available on this desktop (DPI $seen)"}
    else {Write-Output "Settings moved across displays at DPI $seen"}
}
function Assert-LanguageQuery([string]$expected,[string]$label='Search apps, files or commands') {
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($launcher)
    foreach($child in $node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)){
        $pattern=$null
        if($child.Current.Name -ceq $label -and $child.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$pattern) -and $pattern.Current.Value -ceq $expected){return}
    }
    throw "Missing input named $label or query changed while switching language"
}
function Stop-LanguageDesktop([string]$button) {
    Invoke-FlowButton $settings $button
    if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0 -or (Test-Path "$root/flowGo/desktop.endpoint")){throw 'incomplete shutdown'}
}
$systemEnglish=(([FlowSmoke]::GetUserDefaultUILanguage() -band 0x3ff) -eq 9)
$zh='flowGo 设置'
$en='flowGo Settings'
$zhTray=@('1=打开搜索','5=文件搜索','2=设置','3=暂停快捷键','4=彻底退出')
$enTray=@('1=Show Launcher','5=File Search','2=Settings','3=Pause hotkey','4=Quit')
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
Invoke-FlowButton $settings '收起语言选项'
Assert-FlowPreview $settings $zh '跟随系统' $false
Assert-FlowPreview $settings $zh '恢复默认' $true
Invoke-FlowButton $settings '界面语言 / Language'
Assert-FlowPreview $settings $zh '跟随系统' $true
Assert-FlowTray $zhTray
Assert-LanguageQuery '微信' '搜索应用、文件或命令'
$lock=[System.IO.File]::Open($settingsFile,'Open','Read','Read')
try {
    Invoke-FlowButton $settings 'English'
    Assert-FlowPreview $settings $zh '重试保存' $true
    Assert-FlowTray $zhTray
    Assert-FlowPreview $settings $zh '保存失败，已保留原配置 · SaveFailed · ' $true
} finally {$lock.Dispose()}
Invoke-FlowButton $settings '重试保存'
Assert-FlowPreview $settings $en 'Hide when unfocused' $true
Invoke-FlowButton $settings 'Shortcuts'
Assert-FlowPreview $settings $en 'Global hotkey' $true
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings 'Collapse language options'
Assert-FlowPreview $settings $en 'Follow system' $false
Assert-FlowPreview $settings $en 'Open guide' $true
Invoke-FlowButton $settings 'Language / 界面语言'
Assert-FlowPreview $settings $en 'Follow system' $true
Assert-FlowTray $enTray
Assert-FlowPreview $filesWindow 'flowGo File Search' 'Open File Index Settings' $true
Assert-LanguageQuery '微信'
Save-FlowWindow $settings 'english'
Save-FlowWindow $filesWindow 'files-en'
Save-FlowWindow $launcher 'launcher-en'
Test-LanguageDisplays
Invoke-FlowButton $settings 'Appearance'
Assert-FlowPreview $settings $en 'Accent color' $true
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings 'Open guide'
$guide=Find-FlowWindow 'Welcome to flowGo'
$lock=[System.IO.File]::Open($settingsFile,'Open','Read','Read')
try {
    Invoke-FlowButton $settings '简体中文'
    Assert-FlowPreview $settings $en 'Retry save' $true
    Assert-FlowTray $enTray
    Assert-FlowPreview $settings $en 'Save failed. Previous settings kept. · SaveFailed · ' $true
    Assert-FlowPreview $guide 'Welcome to flowGo' 'Change hotkey' $true
    if((Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.language -ne 'English'){throw 'failed write changed stored language'}
} finally {$lock.Dispose()}
Invoke-FlowButton $settings 'Retry save'
Assert-FlowPreview $guide 'flowGo · 首次引导' '随时唤起' $true
Assert-FlowPreview $filesWindow 'flowGo 文件搜索' '前往文件索引设置' $true
Assert-FlowTray $zhTray
Invoke-FlowButton $guide '取消'
Invoke-FlowButton $settings 'English'
Set-FlowValue $launcher 'Search apps, files or commands' 'wx'
Assert-LanguageQuery 'wx'
Assert-FlowPreview $launcher 'flowGo' '微信' $true
foreach($query in @('设置','shezhi','sz')){
    Set-FlowValue $launcher 'Search apps, files or commands' $query
    Assert-LanguageQuery $query
    # The Settings toolbar button is always present. Require the result label too.
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($launcher)
    $items=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    if(!($items | Where-Object {$_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Text -and $_.Current.Name -ceq 'Settings'})){
        throw "Missing built-in Settings result for $query"
    }
}
Set-FlowValue $launcher 'Search apps, files or commands' '?设置'
Assert-FlowPreview $launcher 'flowGo' 'Search the web · 设置' $true
Stop-LanguageDesktop 'Quit flowGo'
$app=Start-Process -FilePath $exe -ArgumentList '--settings' -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/restart.err"
$settings=Find-FlowWindow $en
Assert-FlowPreview $settings $en 'General' $true
Assert-FlowTray $enTray
# Make the first restore point explicitly Chinese, independent of Windows language.
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings 'English'
$beforeSources=(Get-FileHash -LiteralPath $settingsFile).Hash
Invoke-FlowButton $settings 'Search & Launch'
Invoke-FlowButton $settings 'Folders'
Invoke-FlowButton $settings 'Add folder'
Set-FlowValue $settings 'Target folder' "$root\Desktop"
Set-FlowValue $settings 'Name template' '{unknown}'
Assert-FlowPreview $settings $en 'Use up to 96 characters' $true
Assert-FlowPreview $settings $en '{name}, {folder} and {category}' $true
Save-FlowWindow $settings 'folder-invalid-en'
Invoke-FlowButton $settings 'Cancel'
Invoke-FlowButton $settings 'Add a program'
Set-FlowValue $settings 'Program file path' "$root\Desktop\missing.exe"
Invoke-FlowButton $settings 'Check app'
Assert-FlowPreview $settings $en 'Select an accessible EXE' $true
Set-FlowValue $settings 'Program file path' "$root\Desktop\微信.exe"
Invoke-FlowButton $settings 'Check app'
Assert-FlowPreview $settings $en 'Local file identity checked' $true
Assert-FlowPreview $settings $en '微信.exe' $true
Save-FlowWindow $settings 'single-en'
Invoke-FlowButton $settings 'Cancel'
Invoke-FlowButton $settings 'Status'
Assert-FlowPreview $settings $en 'Enabled sources' $true
Assert-FlowPreview $settings $en 'Rescan' $true
Save-FlowWindow $settings 'source-status-en'
if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $beforeSources -or (Test-Path "$root/started.txt")){throw 'Source preview changed settings or launched a program'}
Invoke-FlowButton $settings 'MCP'
$beforeMcp=(Get-FileHash -LiteralPath $settingsFile).Hash
Invoke-FlowButton $settings 'Grant access'
Assert-FlowPreview $settings $en 'New client access' $true
Assert-FlowPreview $settings $en 'Settings changes off by default' $true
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
Assert-FlowTray $zhTray
if((Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.language -ne 'SimplifiedChinese'){throw 'language not restored'}
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '跟随系统'
if((Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.language -ne 'System'){throw 'language not reset'}
Stop-LanguageDesktop $(if($systemEnglish){'Quit flowGo'}else{'彻底退出 flowGo'})
# Repeat first launch in a fresh profile with no settings file or restore point.
$root=Join-Path $root 'first-run'
New-Item -ItemType Directory -Path "$root/Desktop","$root/Microsoft/Windows/Start Menu/Programs" -Force | Out-Null
$envTest=@{LOCALAPPDATA=$root;APPDATA=$root;ProgramData=$root;PUBLIC=$root;USERPROFILE=$root;FLOWGO_FIXTURE=$root}
$settingsFile="$root/flowGo/config/settings.json"
if(Test-Path -LiteralPath $settingsFile){throw 'Unexpected first-run settings'}
$app=Start-Process -FilePath $exe -ArgumentList '--show' -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/start.err"
$guideTitle=if($systemEnglish){'Welcome to flowGo'}else{'flowGo · 首次引导'}
$guide=Find-FlowWindow $guideTitle
Assert-FlowPreview $guide $guideTitle $(if($systemEnglish){'Change hotkey'}else{'随时唤起 flowGo'}) $true
Assert-FlowTray $(if($systemEnglish){$enTray}else{$zhTray})
Invoke-FlowButton $guide $(if($systemEnglish){'Skip'}else{'跳过'})
$null=Find-FlowWindow 'flowGo'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow $initialTitle
$first=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
if(!$first.onboarded -or $first.language -ne 'System'){throw 'Unexpected first-run language'}
Stop-LanguageDesktop $(if($systemEnglish){'Quit flowGo'}else{'彻底退出 flowGo'})
Write-Output 'First run, legacy settings, native tray, language save failure, switching, guide, launcher, file window, pinyin, restart, folder rules, single app, source status, logs and restore passed'
