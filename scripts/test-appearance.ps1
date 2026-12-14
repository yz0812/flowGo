# Dot-sourced by test-desktop.ps1 using its disposable profile and only its own windows.
function Assert-AccentPixels([IntPtr]$window,[string]$name,[int]$rgb) {
    Save-FlowWindow $window $name
    $bitmap=[System.Drawing.Bitmap]::new("$root/$name.png")
    try {
        $count=0
        for($y=0;$y -lt $bitmap.Height;$y+=3){
            for($x=0;$x -lt $bitmap.Width;$x+=3){
                if(($bitmap.GetPixel($x,$y).ToArgb() -band 0xffffff) -eq $rgb){$count++}
            }
        }
        if($count -lt 4){throw "missing accent in $name, matched $count sampled pixels"}
    } finally { $bitmap.Dispose() }
}
function Stop-AppearanceDesktop {
    Invoke-FlowButton $settings '常规'
    Invoke-FlowButton $settings '彻底退出 flowGo'
    if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0 -or (Test-Path "$root/flowGo/desktop.endpoint")){throw 'incomplete shutdown'}
}

$launcher=Find-FlowWindow 'flowGo'
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '外观'
$original=(Get-FileHash -LiteralPath $settingsFile).Hash
Invoke-FlowButton $settings '靛蓝'
Assert-AccentPixels $launcher 'preview-launcher' 0x3857c8
Invoke-FlowLaunch @('--files')
$filesWindow=Find-FlowWindow 'flowGo 文件搜索'
Assert-AccentPixels $filesWindow 'preview-files' 0x3857c8
Invoke-FlowLaunch @('--query','wx')
$launcher=Find-FlowWindow 'flowGo'
Assert-AccentPixels $launcher 'preview-wake' 0x3857c8
Invoke-FlowButton $settings '取消'
Assert-AccentPixels $filesWindow 'cancel-files' 0x00652c
Invoke-FlowButton $settings '深色'
Invoke-FlowButton $settings '靛蓝'
Assert-AccentPixels $launcher 'preview-dark' 0x9fb5ff
Invoke-FlowButton $settings '仅重置颜色'
Assert-AccentPixels $filesWindow 'reset-dark' 0x79db8d
Invoke-FlowButton $settings '常规'
Assert-AccentPixels $launcher 'leave' 0x00652c
Invoke-FlowButton $settings '外观'
Invoke-FlowButton $settings 'Windows 强调色'
Save-FlowWindow $settings 'system'
Invoke-FlowButton $settings '靛蓝'
if([FlowSmoke]::Find($app.Id,'flowGo 设置') -ne $settings){throw 'unexpected settings window'}
[void][FlowSmoke]::PostMessage($settings,0x0010,0,0)
Start-Sleep -Milliseconds 600
if([FlowSmoke]::Find($app.Id,'flowGo 设置') -ne 0){throw 'settings did not close'}
Assert-AccentPixels $filesWindow 'closed' 0x00652c
Invoke-FlowLaunch @('--settings')
$settings=Find-FlowWindow 'flowGo 设置'
Invoke-FlowButton $settings '外观'
Set-FlowValue $settings '自定义主题色' '#GG11'
Assert-FlowPreview $settings 'flowGo 设置' '六位十六进制' $true
Save-FlowWindow $settings 'invalid'
Set-FlowValue $settings '自定义主题色' '#3857C8'
Assert-AccentPixels $filesWindow 'custom' 0x3857c8
if((Get-FileHash -LiteralPath $settingsFile).Hash -ne $original){throw 'preview changed preferences'}
# Withhold delete sharing on the synthetic file to force the atomic replacement to fail.
$lock=[System.IO.File]::Open($settingsFile,'Open','Read','Read')
try {
    Invoke-FlowButton $settings '保存'
    Assert-FlowPreview $settings 'flowGo 设置' '重试保存' $true
    Assert-AccentPixels $filesWindow 'failed' 0x00652c
} finally { $lock.Dispose() }
Invoke-FlowButton $settings '重试保存'
Assert-FlowPreview $settings 'flowGo 设置' '已保存' $true
$state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
if(($state.accent.Custom -join ',') -ne '56,87,200' -or $state.appearance -ne 'Light'){throw 'wrong persisted appearance'}
Stop-AppearanceDesktop
$app=Start-Process -FilePath $exe -ArgumentList '--settings' -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/restart.err"
$settings=Find-FlowWindow 'flowGo 设置'
Assert-AccentPixels $settings 'restart' 0x3857c8
Stop-AppearanceDesktop
Write-Output 'appearance preview, cancel, reset, validation, failure, retry and restart passed'
