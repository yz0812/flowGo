# The archive is synthetic and local to our single-use app data directory.
Invoke-FlowButton $settings '隐私与诊断'
Invoke-FlowButton $settings '打开本机日志'
Assert-FlowPreview $settings 'flowGo 设置' '本机日志筛选' $true
Assert-FlowPreview $settings 'flowGo 设置' '日志写入已关闭' $true
Assert-FlowPreview $settings 'flowGo 设置' '12 条' $true
Assert-FlowPreview $settings 'flowGo 设置' '跳过 1 条' $true
Save-FlowWindow $settings 'log-filter'
Invoke-FlowButton $settings '下一页'
Assert-FlowPreview $settings 'flowGo 设置' '2/2' $true
Invoke-FlowButton $settings '上一页'
Set-FlowValue $settings '日志操作 ID' 'not-an-id'
Assert-FlowPreview $settings 'flowGo 设置' '十六进制' $true
Set-FlowValue $settings '日志操作 ID' $op.Substring(0,12)
Assert-FlowPreview $settings 'flowGo 设置' '请刷新' $true
Invoke-FlowButton $settings '刷新'
Assert-FlowPreview $settings 'flowGo 设置' 'HotkeyConflict' $true
Assert-FlowPreview $settings 'flowGo 设置' '1/1 · 1 条' $true
Invoke-FlowButton $settings '脱敏预览'
Assert-FlowPreview $settings 'flowGo 设置' '脱敏报告预览' $true
Assert-FlowPreview $settings 'flowGo 设置' 'HotkeyConflict' $true
Assert-FlowPreview $settings 'flowGo 设置' 'PrivateSampleMarker' $false
Assert-FlowPreview $settings 'flowGo 设置' '保存到本机' $true
Save-FlowWindow $settings 'log-preview'
Invoke-FlowButton $settings '取消'
if(@(Get-ChildItem -LiteralPath $root -Recurse -File -Filter '*.jsonl').Count -ne 1){throw 'unexpected report'}
Invoke-FlowButton $settings '清空'
Invoke-FlowButton $settings '取消'
if(!(Test-Path -LiteralPath $logFile)){throw 'cleared before consent'}
Invoke-FlowButton $settings '返回'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
Invoke-FlowButton $settings 'Privacy & Diagnostics'
Invoke-FlowButton $settings 'Open logs'
Assert-FlowPreview $settings 'flowGo Settings' 'Records 12' $true
Assert-FlowPreview $settings 'flowGo Settings' 'Malformed records skipped 1' $true
Set-FlowValue $settings 'Log operation ID' $op.Substring(0,12)
Invoke-FlowButton $settings 'Refresh'
Assert-FlowPreview $settings 'flowGo Settings' '1/1 · Records 1' $true
Invoke-FlowButton $settings 'Preview'
Assert-FlowPreview $settings 'flowGo Settings' 'Sanitized report preview' $true
Assert-FlowPreview $settings 'flowGo Settings' 'HotkeyConflict' $true
Assert-FlowPreview $settings 'flowGo Settings' 'PrivateSampleMarker' $false
Save-FlowWindow $settings 'log-preview-en'
Invoke-FlowButton $settings 'Cancel'
if(@(Get-ChildItem -LiteralPath $root -Recurse -File -Filter '*.jsonl').Count -ne 1){throw 'English preview wrote a report'}
Invoke-FlowButton $settings 'Back'
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '隐私与诊断'
Invoke-FlowButton $settings '打开本机日志'
Invoke-FlowButton $settings '清空'
Invoke-FlowButton $settings '确认清空日志'
Invoke-FlowButton $settings '刷新'
Save-FlowWindow $settings 'log-empty'
Assert-FlowPreview $settings 'flowGo 设置' '没有匹配记录' $true
if((Test-Path -LiteralPath $logFile) -or !(Test-Path -LiteralPath "$logFolder/other.txt")){throw 'clear went outside archive scope'}
Invoke-FlowButton $settings '返回'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'diagnostic shutdown failure'}
Write-Output 'log status, paging, operation filter, invalid input, preview redaction, cancel, archive-only clear, exit passed'
