#Requires -Version 7.4
# Run from the project root on an interactive Windows desktop after cargo build --bin flowgo.
# Never send input to the global desktop or change the actual Windows startup settings.
param([switch]$Files,[switch]$Mcp,[switch]$Release,[switch]$MeasureMcp)
if($MeasureMcp){$Mcp=$true}
if($Mcp){$Files=$true}
$ErrorActionPreference="Stop"
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class FlowSmoke {
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpi);
    public delegate bool Handler(IntPtr h,IntPtr unused);
    [DllImport("user32.dll")] public static extern bool EnumWindows(Handler cb,IntPtr arg);
    [DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h,out int p);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h,StringBuilder s,int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out RECT r);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out RECT r);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,int m,IntPtr w,IntPtr l);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,int flags);
    public struct RECT {public int l,t,r,b;}
    public static IntPtr Find(int pid,string name) {
        IntPtr match=IntPtr.Zero;
        EnumWindows((h,x)=>{int p;GetWindowThreadProcessId(h,out p);
            if(p==pid && IsWindowVisible(h)){
                var s=new StringBuilder(256);GetWindowText(h,s,s.Capacity);
                if(s.ToString()==name)match=h;
            }
            return true;},IntPtr.Zero);
        return match;
    }
}
"@
[void][FlowSmoke]::SetThreadDpiAwarenessContext(-4)
$profileDir=if($Release){'release'}else{'debug'}
$exe=(Resolve-Path "target/$profileDir/flowgo.exe").Path
if($Files){
    $root=cargo run -q --locked -p flowgo-files --example file_fixture
    if($LASTEXITCODE -ne 0 -or !$root){throw 'file fixture build failed'}
}else{
    $root=Join-Path (Resolve-Path 'target').Path ('smoke-'+[guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $root | Out-Null
}
Write-Output $root
New-Item -ItemType Directory -Path "$root/Desktop" | Out-Null
New-Item -ItemType Directory -Path "$root/Microsoft/Windows/Start Menu/Programs" | Out-Null
rustc --crate-name flowgo_fixture scripts/fixture.rs -o "$root/Desktop/微信.exe"
if($LASTEXITCODE -ne 0){throw 'fixture build failed'}
$envTest=@{LOCALAPPDATA=$root;APPDATA=$root;ProgramData=$root;PUBLIC=$root;USERPROFILE=$root;CPUI_TRACE='1';FLOWGO_FIXTURE=$root}
Add-Type -AssemblyName UIAutomationClient
function Invoke-FlowButton([IntPtr]$window,[string]$label) {
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    foreach($child in $children){
        if ($child.Current.Name -eq $label){
            $invoke=$null
            if($child.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)){
                $invoke.Invoke()
                Start-Sleep -Milliseconds 600
                return
            }
        }
    }
    if(!$Mcp){Write-Output ($children | ForEach-Object { $_.Current.Name } | Select-Object -First 18)}
    throw "missing $label"
}
function Find-FlowWindow([string]$title) {
    for($i=0;$i -lt 40;$i++){
        Start-Sleep -Milliseconds 120
        if ($app.HasExited){throw "premature exit $($app.ExitCode)"}
        $h=[FlowSmoke]::Find($app.Id,$title)
        if($h -ne 0){Start-Sleep -Milliseconds 450;return $h}
    }
    throw "window missing $title"
}
function Save-FlowWindow([IntPtr]$window,[string]$name) {
    $c=[FlowSmoke+RECT]::new()
    [void][FlowSmoke]::GetClientRect($window,[ref]$c)
    $r=[FlowSmoke+RECT]::new()
    [void][FlowSmoke]::GetWindowRect($window,[ref]$r)
    Write-Output "$name width=$($c.r) height=$($c.b) offset=$($r.l),$($r.t) dpi=$([FlowSmoke]::GetDpiForWindow($window)) foreground=$([FlowSmoke]::GetForegroundWindow() -eq $window)"
    $bmp=[System.Drawing.Bitmap]::new($c.r,$c.b)
    $gfx=[System.Drawing.Graphics]::FromImage($bmp)
    $dc=$gfx.GetHdc()
    [void][FlowSmoke]::PrintWindow($window,$dc,3)
    $gfx.ReleaseHdc($dc)
    $bmp.Save("$root/$name.png",[System.Drawing.Imaging.ImageFormat]::Png)
    $gfx.Dispose();$bmp.Dispose()
}
function Invoke-FlowEnter([IntPtr]$window) {
    if ([FlowSmoke]::Find($app.Id,'flowGo') -ne $window) { throw 'unexpected target' }
    [void][FlowSmoke]::PostMessage($window,256,13,0x001C0001)
    [void][FlowSmoke]::PostMessage($window,257,13,-1071906815)
}
function Invoke-FlowLaunch([string[]]$cli) {
    $other=Start-Process -FilePath $exe -ArgumentList $cli -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/secondary.err"
    if(!$other.WaitForExit(5000) -or $other.ExitCode -ne 0){throw "secondary failed $($other.ExitCode)"}
}
if($Mcp){
    $envTest.Remove('CPUI_TRACE')
    . "$PSScriptRoot/test-mcp.ps1"
}
$initial=if($Files){'--files'}else{'--show'}
$app=Start-Process -FilePath $exe -ArgumentList $initial -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/start.err"
try{
    if($Files){
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Save-FlowWindow $view 'off'
        $cache="$root/flowGo/file-index-v1.cache"
        if(Test-Path -LiteralPath $cache){throw 'indexed while disabled'}
        Invoke-FlowButton $view '前往文件索引设置'
        $settings=Find-FlowWindow 'flowGo 设置'
        Invoke-FlowButton $settings '启用本机索引'
        for($i=0;$i -lt 50 -and !(Test-Path -LiteralPath $cache);$i++){Start-Sleep -Milliseconds 120}
        $index=(Get-Content -Raw -LiteralPath $cache | ConvertFrom-Json -AsHashtable).view.coverage[0]
        if($index.entries.Count -ne 4 -or !$index.entries.ContainsKey('src\main.rs') -or $index.entries.ContainsKey('target\main.rs')){
            throw 'index scope mismatch'
        }
        if($Mcp){
            Test-FlowMcp $settings
            return
        }
        Invoke-FlowLaunch @('--query','"f @demo ext:rs"')
        $launcher=Find-FlowWindow 'flowGo'
        Save-FlowWindow $launcher 'quick'
        Invoke-FlowLaunch @('--files','"@demo ext:rs"')
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Invoke-FlowButton $view '读取文本预览'
        Save-FlowWindow $view 'preview'
        Invoke-FlowButton $view '保存搜索'
        $config=(Get-Content -Raw -LiteralPath "$root/flowGo/config/settings.json"|ConvertFrom-Json).preferences
        if($config.saved_searches.Count -ne 1 -or $config.saved_searches[0].input -ne '@demo ext:rs'){throw 'saved query mismatch'}
        Invoke-FlowLaunch @('--files','"@demo ext:rs content:main"')
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Save-FlowWindow $view 'content-confirm'
        Invoke-FlowButton $view '手动开始读取'
        Save-FlowWindow $view 'content-result'
        Invoke-FlowButton $view '清除结果'
        Save-FlowWindow $view 'content-clear'
        foreach($file in @($cache,"$root/flowGo/config/settings.json")){
            if((Get-Content -Raw -LiteralPath $file).Contains('flowgo fixture preview')){throw 'preview leaked to disk'}
        }
        Invoke-FlowButton $settings '暂停索引'
        Invoke-FlowButton $settings '继续索引'
        Invoke-FlowButton $settings '撤销授权'
        Invoke-FlowButton $settings '确认撤销授权'
        for($i=0;$i -lt 50 -and (Test-Path -LiteralPath $cache);$i++){Start-Sleep -Milliseconds 120}
        if((Test-Path -LiteralPath $cache) -or !(Test-Path -LiteralPath "$root/Project/src/main.rs")){throw 'revoke failure'}
        Save-FlowWindow $view 'revoked'
        Invoke-FlowButton $settings '常规'
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0 -or (Test-Path -LiteralPath "$root/flowGo/desktop.endpoint")){throw 'shutdown failure'}
        Write-Output 'file index scope, query, preview button, saving, pause, resume, revocation and shutdown passed'
        return
    }
    $guide=Find-FlowWindow 'flowGo · 首次引导'
    Save-FlowWindow $guide 'guide'
    Invoke-FlowButton $guide '跳过'
    if([FlowSmoke]::IsWindowVisible($guide)){Save-FlowWindow $guide 'after'}
    $launcher=Find-FlowWindow 'flowGo'
    Save-FlowWindow $launcher 'home'
    Invoke-FlowLaunch @('--query','jsb')
    $launcher=Find-FlowWindow 'flowGo'
    Save-FlowWindow $launcher 'query'
    Invoke-FlowLaunch @('--query','wx')
    $launcher=Find-FlowWindow 'flowGo'
    Save-FlowWindow $launcher 'fixture'
    if(Test-Path "$root/started.txt"){throw 'prefill executed'}
    Invoke-FlowEnter $launcher
    for($i=0;$i -lt 30 -and !(Test-Path "$root/started.txt");$i++){Start-Sleep -Milliseconds 100}
    if(!(Test-Path "$root/started.txt")){throw 'fixture did not launch'}
    $settingsFile="$root/flowGo/config/settings.json"
    # The fixture may finish before its parent has committed history and hidden.
    for($i=0;$i -lt 60 -and [FlowSmoke]::IsWindowVisible($launcher);$i++){
        Start-Sleep -Milliseconds 50
    }
    $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
    if(!$state.onboarded -or $state.autostart -or $state.history.Count -ne 1){throw 'unexpected saved state'}
    if([FlowSmoke]::IsWindowVisible($launcher)){throw 'not hidden after success'}
    Invoke-FlowLaunch @('--show')
    $launcher=Find-FlowWindow 'flowGo'
    Save-FlowWindow $launcher 'history'
    Invoke-FlowLaunch @('--settings')
    $settings=Find-FlowWindow 'flowGo 设置'
    Save-FlowWindow $settings 'settings'
    if([FlowSmoke]::IsWindowVisible($launcher)){throw "launcher remains after blur"}
    Invoke-FlowButton $settings '应用管理'
    Invoke-FlowButton $settings '手动刷新'
    Save-FlowWindow $settings 'manager'
    Invoke-FlowButton $settings '隐藏'
    $saved=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
    if($saved.hidden_apps.Count -ne 1 -or $saved.hidden_apps[0] -ne $state.history[0].id){throw 'wrong hidden application'}
    Write-Output 'application refresh, verified target and hide passed'
    Invoke-FlowButton $settings '常规'
    Invoke-FlowButton $settings '彻底退出 flowGo'
    if(!$app.WaitForExit(2200)){throw "did not quit"}
    if($app.ExitCode -ne 0 -or (Test-Path "$root/flowGo/desktop.endpoint")){throw 'incomplete shutdown'}
    Write-Output "shutdown exit=$($app.ExitCode) endpoint=$(Test-Path $root/flowGo/desktop.endpoint)"
}finally{
    if(!$app.HasExited){Stop-Process -InputObject $app}
    if(!$Mcp){Get-Content "$root/start.err" -ErrorAction Ignore | Select-Object -Last 6}
}
