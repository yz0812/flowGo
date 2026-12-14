# Run via test-desktop.ps1 -Tools. No system clipboard operations or user files.
function Get-FlowToolValue([IntPtr]$window,[string]$label) {
    if([FlowSmoke]::Find($app.Id,'flowGo') -ne $window){throw 'unexpected tool window'}
    $element=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $nodes=$element.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    foreach($child in $nodes){
        $pattern=$null
        if($child.Current.Name -eq $label -and $child.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$pattern)){
            return $pattern.Current.Value
        }
    }
    return $null
}
function Assert-FlowToolValue([IntPtr]$window,[string]$label,[string]$expected) {
    for($i=0;$i -lt 35;$i++) {
        $actual=Get-FlowToolValue $window $label
        if($null -ne $actual -and $actual.Replace("`r","").Trim() -ceq $expected.Trim()){return}
        Start-Sleep -Milliseconds 100
    }
    Save-FlowWindow $window 'tool-failure'
    throw "unexpected value in $label"
}
if((Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences.history.Count){throw 'Unexpected history before the first tool request'}
Invoke-FlowButton $settings '功能模块'
Save-FlowWindow $settings 'modules'
Invoke-FlowLaunch @('--query','1700000000')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowPreview $launcher 'flowGo' '2023-11-14 22:13:20 UTC' $true
Save-FlowWindow $launcher 'local-suggestion'
Invoke-FlowButton $launcher '在本地工具中打开'
Assert-FlowToolValue $launcher '本地工具输出' '2023-11-14 22:13:20 UTC'
Invoke-FlowButton $launcher '毫秒'
Assert-FlowToolValue $launcher '本地工具输出' '1700000000000'
Invoke-FlowButton $launcher '返回主搜索'
Assert-FlowPreview $launcher 'flowGo' '在本地工具中打开' $true
Invoke-FlowLaunch @('--query',':json')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowPreview $launcher 'flowGo' 'JSON · 本地工具' $true
Invoke-FlowEnter $launcher
Assert-FlowPreview $launcher 'flowGo' '本地工具输入' $true
Set-FlowValue $launcher '本地工具输入' '{"sample":"tool-isolated-value","number":12}'
Assert-FlowToolValue $launcher '本地工具输出' "{`n  `"sample`": `"tool-isolated-value`",`n  `"number`": 12`n}"
Save-FlowWindow $launcher 'local-json'
Invoke-FlowButton $launcher '压缩'
Invoke-FlowButton $launcher '继续处理'
Assert-FlowToolValue $launcher '本地工具输入' '{"sample":"tool-isolated-value","number":12}'
Set-FlowValue $launcher '本地工具输入' '{"sample": nope}'
Assert-FlowPreview $launcher 'flowGo' 'JSON 格式错误' $true
Assert-FlowPreview $launcher 'flowGo' '本地工具输出' $false
Save-FlowWindow $launcher 'local-error'
foreach($case in @(
    @('单位换算','12 km to m','12000 m'),
    @('URL 编解码','a+b c','a%2Bb%20c'),
    @('Base64','Hello','SGVsbG8='),
    @('颜色','#0ac','#00AACC'),
    @('文本转换','flowGo','FLOWGO'),
    @('二维码','https://example.invalid/flowgo','https://example.invalid/flowgo')
)){
    Invoke-FlowButton $launcher $case[0]
    Set-FlowValue $launcher '本地工具输入' $case[1]
    Assert-FlowToolValue $launcher '本地工具输出' $case[2]
}
Save-FlowWindow $launcher 'local-qr'
Invoke-FlowButton $launcher '返回主搜索'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
Invoke-FlowLaunch @('--query','1700000000')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowPreview $launcher 'flowGo' 'Local time' $true
Invoke-FlowLaunch @('--query',':json')
Assert-FlowPreview $launcher 'flowGo' 'JSON · Local tool' $true
Invoke-FlowEnter $launcher
Set-FlowValue $launcher 'Tool input' '{"sample": nope}'
Assert-FlowPreview $launcher 'flowGo' 'Invalid JSON · Line 1, column' $true
Invoke-FlowButton $launcher 'URL'
Invoke-FlowButton $launcher 'Decode'
Set-FlowValue $launcher 'Tool input' '中%G1'
Assert-FlowPreview $launcher 'flowGo' 'Invalid percent encoding at byte 4' $true
Invoke-FlowButton $launcher 'Back to search'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo Settings'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '功能模块'
Invoke-FlowButton $settings '智能建议'
Invoke-FlowLaunch @('--query','1700000000')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowPreview $launcher 'flowGo' '在本地工具中打开' $false
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '功能模块'
Invoke-FlowButton $settings '本地工具'
Invoke-FlowLaunch @('--query',':time')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowPreview $launcher 'flowGo' '本地工具已关闭' $true
$p=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
if($p.modules.tools -or $p.modules.suggestions -or $p.history.Count){throw 'module settings or history mismatch'}
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(4000) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
foreach($file in @(Get-ChildItem -LiteralPath "$root/flowGo" -Recurse -File | Where-Object {$_.Extension -in '.json','.previous','.log','.cache'})){
    if((Get-Content -LiteralPath $file.FullName -Raw) -match 'tool-isolated-value|1700000000|example.invalid/flowgo'){throw 'local input persisted'}
}
Write-Output 'eight local tools, preview, errors, switches and no saved inputs passed'
