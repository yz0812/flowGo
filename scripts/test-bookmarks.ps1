# Two synthetic profiles only. No browser launch, native file picker or clipboard writes.
function Assert-FlowBookmarkQuery([string]$query,[string[]]$expected,[string[]]$forbidden,[string]$name) {
    Invoke-FlowLaunch @('--query',('"'+$query+'"'))
    $view=Find-FlowWindow 'flowGo'
    for($i=0;$i -lt 40;$i++) {
        if([FlowSmoke]::Find($app.Id,'flowGo') -ne $view){throw 'bookmark window no longer visible'}
        $element=[System.Windows.Automation.AutomationElement]::FromHandle($view)
        $nodes=$element.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        $labels=@($nodes | ForEach-Object {$_.Current.Name})
        $missing=@($expected | Where-Object { $labels -notcontains $_ })
        if(!$missing.Count -and !($labels -like '正在*')){break}
        Start-Sleep -Milliseconds 100
    }
    if($name){Save-FlowWindow $view $name}
    if($missing.Count){throw "missing bookmark content in $name - $($missing -join ',')"}
    if($labels -match 'fixture-hidden|IgnoredFixture|private='){throw 'address or disallowed scheme exposed'}
    foreach($label in $forbidden){if($labels -contains $label){throw "unexpected content in $name - $label"}}
}
$work='DesignFixture Work'
$homeBookmark='DesignFixture Home'
$changed='DesignFixture Changed'
Assert-FlowBookmarkQuery 'bm DesignFixture' @('请在设置的功能模块中启用浏览器书签') @($work,$homeBookmark) 'bookmarks-off'
Invoke-FlowButton $settings '功能模块'
Invoke-FlowButton $settings '管理书签'
Invoke-FlowButton $settings '启用浏览器书签'
Assert-FlowPreview $settings 'flowGo 设置' '已就绪' $true
Save-FlowWindow $settings 'bookmarks-enabled'
Assert-FlowBookmarkQuery 'bm DesignFixture' @($work,$homeBookmark,'复制地址') @() 'bookmarks-only'
Assert-FlowBookmarkQuery 'DesignFixture' @($work,$homeBookmark) @() 'bookmarks-mixed'
$profile=Join-Path $root 'Work/Bookmarks'
$updated=(Get-Content -LiteralPath $profile -Raw).Replace($work,$changed)
Set-Content -LiteralPath $profile -Value $updated -Encoding utf8NoBOM
Invoke-FlowButton $settings '刷新'
Assert-FlowBookmarkQuery 'bm DesignFixture' @($changed,$homeBookmark) @($work) 'bookmarks-refreshed'
Invoke-FlowButton $settings '隐私与诊断'
Invoke-FlowButton $settings '不记录使用历史'
Assert-FlowBookmarkQuery 'bm DesignFixture' @('隐私模式下已暂停书签检索') @($changed,$homeBookmark) 'bookmarks-private'
Invoke-FlowButton $settings '不记录使用历史'
Assert-FlowBookmarkQuery 'bm DesignFixture' @($changed,$homeBookmark) @() ''
Invoke-FlowButton $settings '只读安全模式'
Assert-FlowBookmarkQuery 'bm DesignFixture' @('只读模式下已暂停书签检索') @($changed,$homeBookmark) 'bookmarks-read-only'
Invoke-FlowButton $settings '只读安全模式'
Invoke-FlowButton $settings '功能模块'
Invoke-FlowButton $settings '管理书签'
Invoke-FlowButton $settings '撤销'
Save-FlowWindow $settings 'bookmarks-confirm'
Invoke-FlowButton $settings '取消'
Assert-FlowBookmarkQuery 'bm DesignFixture' @($changed,$homeBookmark) @() ''
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
Invoke-FlowButton $settings 'Modules'
Invoke-FlowButton $settings 'Manage bookmarks'
Assert-FlowPreview $settings 'flowGo Settings' 'Authorized sources · 2 / 8' $true
Assert-FlowPreview $settings 'flowGo Settings' 'Ready ·' $true
$before=Get-Content -LiteralPath $settingsFile -Raw
Invoke-FlowButton $settings 'Revoke'
Assert-FlowPreview $settings 'flowGo Settings' 'Confirm removal' $true
Invoke-FlowButton $settings 'Cancel'
if((Get-Content -LiteralPath $settingsFile -Raw) -cne $before){throw 'English cancel changed bookmark grants'}
Assert-FlowBookmarkQuery 'bm DesignFixture' @($changed,$homeBookmark,'Bookmarks · URL parameters hidden') @() ''
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '功能模块'
Invoke-FlowButton $settings '管理书签'
Invoke-FlowButton $settings '撤销'
Invoke-FlowButton $settings '确认撤销'
Assert-FlowBookmarkQuery 'bm DesignFixture' @($homeBookmark) @($changed) 'bookmarks-revoked'
Invoke-FlowButton $settings '启用浏览器书签'
Assert-FlowBookmarkQuery 'bm DesignFixture' @('请在设置的功能模块中启用浏览器书签') @($changed,$homeBookmark) ''
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'bookmark shutdown failure'}
$config=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.bookmarks
if($config.enabled -or $config.sources.Count -ne 1 -or $config.sources[0].profile -ne 'Home' -or (Get-Content -LiteralPath $profile -Raw).Trim() -cne $updated.Trim()){throw 'unexpected bookmark source change'}
foreach($file in @(Get-ChildItem -LiteralPath "$root/flowGo" -Recurse -File | Where-Object {$_.Extension -in '.json','.previous','.log','.cache'})){
    if((Get-Content -LiteralPath $file.FullName -Raw) -match 'DesignFixture|fixture-hidden|temporary:bookmark:|docs\.example\.invalid'){throw 'bookmark content persisted'}
}
Write-Output 'bookmark scopes, profiles, refresh, privacy, read-only, cancellation, revocation, shutdown and no persistence passed'
