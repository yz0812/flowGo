# All records come from an encrypted test fixture. Keep history paused,
# do not interact with any system clipboard, foreground application or file dialog.
function Assert-FlowClipCount([int]$expected){
    for($i=0;$i -lt 40;$i++){
        $actual=@(Get-ChildItem -LiteralPath "$root/flowGo/clipboard-v1" -Filter '*.clip' -File).Count
        if($actual -eq $expected){return}
        Start-Sleep -Milliseconds 100
    }
    throw "unexpected archive count $actual"
}
function Get-FlowClipQuery([string]$term){
    Invoke-FlowLaunch @('--query',('"clip '+$term+'"'))
    $view=Find-FlowWindow 'flowGo'
    Assert-FlowPreview $view 'flowGo' '剪贴板设置' $true
    return $view
}
Invoke-FlowButton $settings '功能模块'
Invoke-FlowButton $settings '管理剪贴板'
Assert-FlowPreview $settings 'flowGo 设置' '未监听' $true
Assert-FlowPreview $settings 'flowGo 设置' '继续监听' $true
Assert-FlowPreview $settings 'flowGo 设置' '本机历史 · 4 条' $true
Save-FlowWindow $settings 'clip-settings'
$view=Get-FlowClipQuery ''
foreach($value in @('FirstClipFixture','SecondClipFixture','SampleRef.txt','剪贴板图片','已暂停监听')){
    Assert-FlowPreview $view 'flowGo' $value $true
}
Save-FlowWindow $view 'clip-history'
$view=Get-FlowClipQuery 'First'
Assert-FlowPreview $view 'flowGo' 'FirstClipFixture' $true
Assert-FlowPreview $view 'flowGo' 'SecondClipFixture' $false
Invoke-FlowButton $view '纯文本'
Assert-FlowPreview $view 'flowGo' '请手动复制' $true
Invoke-FlowButton $view '收藏'
Assert-FlowPreview $view 'flowGo' '已收藏' $true
Assert-FlowClipCount 4
Invoke-FlowButton $view '取消收藏'
Assert-FlowPreview $view 'flowGo' '已收藏' $false
Invoke-FlowButton $view '删除'
Assert-FlowClipCount 3
Assert-FlowPreview $view 'flowGo' 'FirstClipFixture' $false
Invoke-FlowButton $settings '隐私与诊断'
Invoke-FlowButton $settings '不记录使用历史'
$view=Get-FlowClipQuery 'Second'
Assert-FlowPreview $view 'flowGo' '隐私模式下已暂停剪贴板历史' $true
Assert-FlowPreview $view 'flowGo' 'SecondClipFixture' $false
Invoke-FlowButton $settings '不记录使用历史'
$view=Get-FlowClipQuery 'Second'
Assert-FlowPreview $view 'flowGo' 'SecondClipFixture' $true
Invoke-FlowButton $view '清空'
$settings=Find-FlowWindow 'flowGo 设置'
Assert-FlowPreview $settings 'flowGo 设置' '确认清空历史' $true
Save-FlowWindow $settings 'clip-confirm'
Invoke-FlowButton $settings '取消'
Assert-FlowClipCount 3
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
Invoke-FlowButton $settings 'Modules'
Invoke-FlowButton $settings 'Clipboard settings'
Assert-FlowPreview $settings 'flowGo Settings' 'History · 3 items' $true
Invoke-FlowLaunch @('--query','"clip "')
$view=Find-FlowWindow 'flowGo'
foreach($value in @('Clipboard image','1 file','characters','SampleRef.txt','SecondClipFixture')){
    Assert-FlowPreview $view 'flowGo' $value $true
}
Assert-FlowPreview $view 'flowGo' '剪贴板图片' $false
Invoke-FlowLaunch @('--query','"clip Second"')
$view=Find-FlowWindow 'flowGo'
Invoke-FlowButton $view 'Favorite'
Assert-FlowPreview $view 'flowGo' 'Unfavorite' $true
Invoke-FlowButton $view 'Unfavorite'
Assert-FlowPreview $view 'flowGo' 'Unfavorite' $false
Assert-FlowClipCount 3
Invoke-FlowButton $settings 'Clear history'
Assert-FlowPreview $settings 'flowGo Settings' 'Clear all local history, including favorites?' $true
Invoke-FlowButton $settings 'Cancel'
Assert-FlowPreview $settings 'flowGo Settings' 'History · 3 items' $true
Assert-FlowClipCount 3
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '功能模块'
Invoke-FlowButton $settings '管理剪贴板'
Invoke-FlowButton $settings '清空历史'
Invoke-FlowButton $settings '确认清空历史'
Assert-FlowClipCount 0
Assert-FlowPreview $settings 'flowGo 设置' '本机历史 · 0 条' $true
Invoke-FlowButton $settings '剪贴板历史'
$view=Get-FlowClipQuery 'Second'
Assert-FlowPreview $view 'flowGo' '请在设置的功能模块中启用剪贴板历史' $true
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'clip shutdown failure'}
foreach($file in @(Get-ChildItem -LiteralPath "$root/flowGo" -Recurse -File | Where-Object {$_.Extension -in '.json','.previous','.log','.cache'})){
    if((Get-Content -LiteralPath $file.FullName -Raw) -match 'ClipFixture|SampleRef|temporary:clip:'){throw 'clipboard entry in ordinary app data'}
}
if(!(Test-Path -LiteralPath "$root/SampleRef.txt")){throw 'reference was removed'}
Write-Output 'paused encrypted synthetic history, filter, no target, favorite, delete, privacy, clear, disable and shutdown passed'
