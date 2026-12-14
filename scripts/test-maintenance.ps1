# Only the isolated desktop and synthetic Project are in scope for this scenario.
$cache="$root/flowGo/file-index-v1.cache"
$sample="$root/Project/src/main.rs"
$checksum=(Get-FileHash -LiteralPath $sample).Hash
$archive=(Get-FileHash -LiteralPath $logFile).Hash
function Get-FlowCacheRevision {
    if(!(Test-Path -LiteralPath $cache)){return -1}
    return (Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json -AsHashtable).view.revision
}
function Wait-FlowCacheRevision([long]$after) {
    for($n=0;$n -lt 60;$n++){
        if((Get-FlowCacheRevision) -gt $after){return}
        Start-Sleep -Milliseconds 150
    }
    throw 'no new snapshot was published'
}
Wait-FlowCacheRevision 0
Invoke-FlowLaunch @('--query','微信')
Invoke-FlowButton $settings '隐私与诊断'
Invoke-FlowButton $settings '本机诊断'
Assert-FlowPreview $settings 'flowGo 设置' '本机开发者诊断' $true
Assert-FlowPreview $settings 'flowGo 设置' "PID $($app.Id)" $true
Assert-FlowPreview $settings 'flowGo 设置' '本地首批' $true
Assert-FlowPreview $settings 'flowGo 设置' '@demo' $true
Assert-FlowPreview $settings 'flowGo 设置' '1/1 就绪' $true
Assert-FlowPreview $settings 'flowGo 设置' '采样中' $false
Save-FlowWindow $settings 'overview'
Invoke-FlowButton $settings '来源详情'
Assert-FlowPreview $settings 'flowGo 设置' '不能相加' $true
Invoke-FlowButton $settings '收起来源'
$revision=Get-FlowCacheRevision
Invoke-FlowButton $settings '按卷重建'
Save-FlowWindow $settings 'rebuild-review'
Invoke-FlowButton $settings '取消'
if((Get-FlowCacheRevision) -ne $revision){throw 'rebuild before confirmation'}
Invoke-FlowButton $settings '按卷重建'
Invoke-FlowButton $settings '确认重建'
Wait-FlowCacheRevision $revision
Invoke-FlowButton $settings '暂停索引'
Assert-FlowPreview $settings 'flowGo 设置' '已暂停' $true
$hash=(Get-FileHash -LiteralPath $cache).Hash
Invoke-FlowButton $settings '清理缓存'
Save-FlowWindow $settings 'cache-review'
Invoke-FlowButton $settings '取消'
if((Get-FileHash -LiteralPath $cache).Hash -ne $hash){throw 'clear before consent'}
Invoke-FlowButton $settings '清理缓存'
Invoke-FlowButton $settings '确认清理'
Assert-FlowPreview $settings 'flowGo 设置' '已清理应用临时数据' $true
$trimmed=Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json -AsHashtable
if($trimmed.view.coverage[0].entries.Count -ne 0 -or !$trimmed.view.gap){throw 'cache not trimmed while paused'}
Invoke-FlowButton $settings '恢复索引'
Wait-FlowCacheRevision $trimmed.view.revision
Assert-FlowPreview $settings 'flowGo 设置' '1/1 就绪' $true
if((Get-FileHash -LiteralPath $sample).Hash -ne $checksum -or (Get-FileHash -LiteralPath $logFile).Hash -ne $archive){throw 'source or diagnostic log was modified'}
Invoke-FlowButton $settings '只读安全模式'
Assert-FlowPreview $settings 'flowGo 设置' '已暂停' $true
Invoke-FlowButton $settings '打开本机日志'
Assert-FlowPreview $settings 'flowGo 设置' '本机日志筛选' $true
Invoke-FlowButton $settings '返回'
Assert-FlowPreview $settings 'flowGo 设置' '本机开发者诊断' $true
Invoke-FlowButton $settings '只读安全模式'
Assert-FlowPreview $settings 'flowGo 设置' '1/1 就绪' $true
Invoke-FlowButton $settings '暂停索引'
Invoke-FlowButton $settings '只读安全模式'
Invoke-FlowButton $settings '只读安全模式'
Assert-FlowPreview $settings 'flowGo 设置' '已暂停' $true
Invoke-FlowButton $settings '返回'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
$en='flowGo Settings'
Invoke-FlowButton $settings 'Privacy & Diagnostics'
Invoke-FlowButton $settings 'Diagnostics'
Assert-FlowPreview $settings $en 'Developer diagnostics' $true
Assert-FlowPreview $settings $en "PID $($app.Id)" $true
Assert-FlowPreview $settings $en 'Paused' $true
Invoke-FlowButton $settings 'Source details'
Assert-FlowPreview $settings $en 'Times cannot be added together' $true
Invoke-FlowButton $settings 'Collapse'
$hash=(Get-FileHash -LiteralPath $cache).Hash
Invoke-FlowButton $settings 'Clear caches'
Assert-FlowPreview $settings $en 'Clear local caches?' $true
Invoke-FlowButton $settings 'Cancel'
Assert-FlowPreview $settings $en 'Clear local caches?' $false
if((Get-FileHash -LiteralPath $cache).Hash -ne $hash -or (Get-FileHash -LiteralPath $sample).Hash -ne $checksum -or (Get-FileHash -LiteralPath $logFile).Hash -ne $archive){throw 'English cancel changed cache, source or log'}
Invoke-FlowButton $settings 'Back'
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'maintenance shutdown failure'}
Write-Output 'local runtime stats, timing, authorized volume rebuild and cancel, pause, cache purge and cancel, resume, preserved source and log, safety, English diagnostics and cancellation, shutdown passed'
