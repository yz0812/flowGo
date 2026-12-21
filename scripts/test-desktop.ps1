#Requires -Version 7.4
# Run from the project root on an interactive Windows desktop after cargo build --bin flowgo.
# Never send input to the global desktop or change the actual Windows startup settings.
param([string]$InstalledFixture,[string]$TravelFixture,[switch]$Files,[switch]$Mcp,[switch]$Release,[switch]$MeasureMcp,[switch]$McpLoad,[switch]$Apps,[switch]$Portable,[switch]$Review,[switch]$Grouping,[switch]$SingleSource,[switch]$AutoVersions,[switch]$Rules,[switch]$Smart,[switch]$Manual,[switch]$LaunchProfiles,[switch]$DynamicArguments,[switch]$EnvironmentGroups,[switch]$ParameterAlias,[switch]$QuickAlias,[switch]$WindowPicker,[switch]$ExpectFocusDenied,[switch]$Mixed,[switch]$Tools,[switch]$Bookmarks,[switch]$Clips,[switch]$Favorites,[switch]$Diagnostics,[switch]$Maintenance,[switch]$Recovery,[switch]$Appearance,[switch]$Language,[ValidateSet("Resident","Startup","Display","Wake","Cycles","Input","InputProbe","InputOverlap","InputTrace")][string]$Measure,
    [ValidateSet('size-fat','size-z')][string]$SizeProfile)
if($SizeProfile -and (!$Release -or !$Measure -or $PSBoundParameters.Count -ne 3)){
    throw 'Use -SizeProfile with -Release -Measure only'
}
if($Appearance -and @($PSBoundParameters.Keys | Where-Object {$_ -notin 'Release','Appearance'}).Count){throw 'Run appearance as an isolated scenario'}
if($Language -and @($PSBoundParameters.Keys | Where-Object {$_ -notin 'Release','Language'}).Count){throw 'Run language as an isolated scenario'}
if($Maintenance){$Diagnostics=$true}
if($Mixed){$WindowPicker=$true}
if($ExpectFocusDenied -and !$WindowPicker){throw 'Use -ExpectFocusDenied only with -WindowPicker on a non-foreground desktop'}
if($McpLoad){
    if(!$Release -or $PSBoundParameters.Count -ne 2){throw 'Use -McpLoad with -Release only'}
    $MeasureMcp=$true
}
if($MeasureMcp){$Mcp=$true}
if(([int]$DynamicArguments.IsPresent + [int]$EnvironmentGroups.IsPresent + [int]$ParameterAlias.IsPresent) -gt 1){throw 'Run profile scenarios separately'}
if($DynamicArguments -or $EnvironmentGroups -or $ParameterAlias){$LaunchProfiles=$true}
if($Mcp -or $Portable){$Files=$true}
if($Portable -and $Mcp){throw 'Run portable and MCP tests separately'}
$ErrorActionPreference="Stop"
if(([int]$Review.IsPresent+[int]$Grouping.IsPresent+[int]$SingleSource.IsPresent+[int]$AutoVersions.IsPresent+[int]$Rules.IsPresent+[int]$Smart.IsPresent+[int]$Manual.IsPresent+[int]$LaunchProfiles.IsPresent+[int]$QuickAlias.IsPresent+[int]$WindowPicker.IsPresent+[int]$Tools.IsPresent+[int]$Bookmarks.IsPresent+[int]$Clips.IsPresent+[int]$Favorites.IsPresent+[int]$Diagnostics.IsPresent) -gt 1){throw 'Run app scenarios separately'}
if($Review -or $Grouping -or $SingleSource -or $AutoVersions -or $Rules -or $Smart -or $Manual -or $LaunchProfiles -or $QuickAlias -or $WindowPicker -or $Tools -or $Bookmarks -or $Clips -or $Favorites -or $Diagnostics){$Apps=$true}
if($Measure -and (!$Release -or $Apps -or $Files -or $Recovery)){throw 'measure a Release build separately'}
if($Recovery -and ($Apps -or $Files)){throw 'Run recovery as an isolated scenario'}
if($Apps -and $Files){throw 'Run the isolated app and file scenarios separately'}
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class FlowSmoke {
    [DllImport("kernel32.dll")] public static extern ushort GetUserDefaultUILanguage();
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpi);
    public delegate bool Handler(IntPtr h,IntPtr unused);
    [DllImport("user32.dll")] public static extern bool EnumWindows(Handler cb,IntPtr arg);
    [DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h,out int p);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h,StringBuilder s,int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr h, int msg, IntPtr wp, IntPtr lp, int flags, int ms, out IntPtr result);
    public static bool HeaderIsClient(int pid,IntPtr h) {
        return HeaderIsClient(pid,h,new int[]{44,590,658});
    }
    public static bool HeaderIsClient(int pid,IntPtr h,int[] positions) {
        if (Find(pid, "flowGo") != h || h == IntPtr.Zero) return false;
        RECT outer, client;
        if (!GetWindowRect(h, out outer) || !GetClientRect(h, out client) ||
            client.r != outer.r - outer.l || client.b != outer.b - outer.t) return false;
        // Probe the top of each button via WM_NCHITTEST, no mouse or keyboard events.
        foreach (int x in positions) {
            int dpi=GetDpiForWindow(h);
            int pt=((outer.l + x*dpi/96) & 65535) | ((outer.t + 18*dpi/96)<<16);
            IntPtr hit;
            if (SendMessageTimeout(h, 0x84, IntPtr.Zero, (IntPtr)pt, 2, 1000, out hit)==IntPtr.Zero || hit.ToInt32()!=1) return false;
        }
        return true;
    }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out RECT r);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out RECT r);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,int m,IntPtr w,IntPtr l);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(uint threadId);
    [DllImport("user32.dll",ExactSpelling=true)] static extern bool GetUserObjectInformationW(
        IntPtr obj, int index, out int value, uint bytes, out uint needed);
    // Query the borrowed desktop only. No switching desktops or reading window titles.
    public static string InputDesktop(int pid, IntPtr window) {
        int owner;
        int thread=GetWindowThreadProcessId(window,out owner);
        if(thread==0 || owner!=pid) return "unknown";
        IntPtr desktop=GetThreadDesktop((uint)thread);
        int receiving;
        uint needed;
        const int UOI_IO=6;
        if(desktop==IntPtr.Zero || !GetUserObjectInformationW(desktop,UOI_IO,out receiving,4,out needed))
            return "unknown";
        return receiving!=0 ? "active" : "inactive";
    }
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,int flags);
    public struct RECT {public int l,t,r,b;}
    [StructLayout(LayoutKind.Sequential)] struct MonitorInfo {
        public int size;
        public RECT screen, work;
        public uint flags;
    }
    [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr window,uint flags);
    [DllImport("user32.dll")] static extern bool GetMonitorInfoW(IntPtr monitor,ref MonitorInfo info);
    delegate bool MonitorHandler(IntPtr monitor, IntPtr dc, IntPtr rect, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumDisplayMonitors(IntPtr dc,IntPtr rect,MonitorHandler handler,IntPtr data);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h,IntPtr after,int x,int y,int width,int height,uint flags);
    public static IntPtr[] Monitors() {
        var list=new System.Collections.Generic.List<IntPtr>();
        if(!EnumDisplayMonitors(IntPtr.Zero,IntPtr.Zero,(monitor,dc,rect,data)=>{
            list.Add(monitor);
            return true;
        },IntPtr.Zero)) throw new InvalidOperationException("Cannot enumerate displays");
        return list.ToArray();
    }
    public static bool MoveSettings(int pid,IntPtr h,string title,IntPtr monitor) {
        var info=new MonitorInfo{size=Marshal.SizeOf(typeof(MonitorInfo))};
        if(h==IntPtr.Zero || Find(pid,title)!=h || !GetMonitorInfoW(monitor,ref info)) return false;
        // Preserve size, Z order and activation. Only the isolated settings window moves.
        return SetWindowPos(h,IntPtr.Zero,info.work.l+8,info.work.t+8,0,0,0x15);
    }
    public static bool OnMonitor(IntPtr h,IntPtr monitor) {
        return MonitorFromWindow(h,0)==monitor;
    }
    public static bool Anchored(int pid, IntPtr h, bool preview) {
        if (h==IntPtr.Zero || Find(pid,"flowGo")!=h) return false;
        var info=new MonitorInfo{size=Marshal.SizeOf(typeof(MonitorInfo))};
        int dpi=GetDpiForWindow(h);
        RECT box;
        if(dpi==0 || !GetWindowRect(h,out box) ||
           !GetMonitorInfoW(MonitorFromWindow(h,2),ref info)) return false;
        var work=info.work;
        int width=work.r-work.l, height=work.b-work.t;
        int basic=560*dpi/96;
        int expanded=960*dpi/96;
        int size=preview && width>=expanded ? expanded : Math.Min(width,basic);
        int x=work.l+Math.Max(0,Math.Min((width-basic)/2,width-size));
        int y=work.t+Math.Min((height*22+50)/100,Math.Max(0,height-(152*dpi+48)/96));
        return Math.Abs(box.t-y)<=2 && Math.Abs(box.l-x)<=2 && Math.Abs(box.r-box.l-size)<=2 &&
            box.l>=work.l-1 && box.t>=work.t-1 && box.r<=work.r+1 && box.b<=work.b+1;
    }
    [StructLayout(LayoutKind.Sequential)] struct MenuBar {
        public int size;
        public RECT rect;
        public IntPtr menu,window;
        public uint flags;
    }
    [DllImport("user32.dll")] static extern bool GetMenuBarInfo(IntPtr h,int obj,int item,ref MenuBar bar);
    [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetMenuItemID(IntPtr h,int i);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetMenuString(IntPtr h,uint i,StringBuilder label,int cap,uint flags);
    public static string[] TrayLabels(int pid,IntPtr tray) {
        int owner;
        int thread=GetWindowThreadProcessId(tray,out owner);
        if(thread==0 || owner!=pid || IsWindowVisible(tray)) throw new InvalidOperationException("Unexpected tray owner");
        string[] labels=null;
        EnumWindows((h,x)=>{
            int p;
            if(GetWindowThreadProcessId(h,out p)!=thread || p!=pid || !IsWindowVisible(h)) return true;
            var bar=new MenuBar{size=Marshal.SizeOf(typeof(MenuBar))};
            if(!GetMenuBarInfo(h,-4,0,ref bar) || bar.menu==IntPtr.Zero) return true; // OBJID_CLIENT
            int count=GetMenuItemCount(bar.menu);
            if(count<1 || count>32) return true;
            labels=new string[count];
            for(int i=0;i<count;i++){
                var name=new StringBuilder(128);
                GetMenuString(bar.menu,(uint)i,name,name.Capacity,0x400); // MF_BYPOSITION
                labels[i]=GetMenuItemID(bar.menu,i)+"="+name.ToString();
            }
            return false;
        },IntPtr.Zero);
        return labels;
    }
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
$profileDir=if($SizeProfile){$SizeProfile}elseif($Release){'release'}else{'debug'}
$exe=(Resolve-Path "target/$profileDir/flowgo.exe").Path
if($Mcp){
    # Test with one granted project. A regular build refreshes all fixed drives on enable.
    $buildArgs=@('build','--locked','-p','flowgo-app','--bin','flowgo','--features','mcp-fixture','--target-dir','target/mcp-fixture')
    if($Release){$buildArgs+='--release'}
    cargo @buildArgs
    if($LASTEXITCODE -ne 0){throw 'MCP fixture build failed'}
    $exe=(Resolve-Path "target/mcp-fixture/$profileDir/flowgo.exe").Path
}
if($TravelFixture){
    if(!$Release -or $PSBoundParameters.Count -ne 2){throw 'use TravelFixture with Release only'}
    $sandbox=(Resolve-Path -LiteralPath $TravelFixture).Path
    if((Split-Path $sandbox -Parent) -ne (Resolve-Path target).Path -or (Split-Path $sandbox -Leaf) -cnotmatch '^travel-[0-9a-f]{32}$'){
        throw 'invalid portable test sandbox'
    }
    $root=Join-Path $sandbox 'Local'
    $medium=Join-Path $sandbox '便携 样本'
    $portableExe=Join-Path $medium 'flowgo-portable.exe'
    if((Get-FileHash $portableExe).Hash -ne (Get-FileHash $exe).Hash){throw 'portable executable mismatch'}
    $exe=$portableExe
}elseif($InstalledFixture){
    if(!$Release -or $PSBoundParameters.Count -ne 2){throw 'use InstalledFixture with Release only'}
    $sandbox=(Resolve-Path -LiteralPath $InstalledFixture).Path
    $id=Get-Content -LiteralPath "$sandbox/fixture.id" -Raw
    if($id -cnotmatch '^[a-f0-9]{32}$' -or $sandbox -cne (Join-Path (Resolve-Path target).Path "deploy-$id")){
        throw 'not an isolated installer build'
    }
    $root=Join-Path $sandbox 'Local'
    $installed=Join-Path $root 'Programs/flowGo/flowgo.exe'
    if((Get-FileHash $installed).Hash -ne (Get-FileHash $exe).Hash){throw 'installed executable mismatch'}
    $exe=$installed
    $migrating=Test-Path -LiteralPath "$sandbox/prior.exe" -PathType Leaf
}elseif($Clips){
    $root=cargo run -q --locked -p flowgo-storage --example clipboard_fixture
    if($LASTEXITCODE -ne 0 -or !$root){throw 'clipboard fixture creation failed'}
}elseif($Bookmarks){
    $root=cargo run -q --locked -p flowgo-providers --example bookmark_fixture
    if($LASTEXITCODE -ne 0 -or !$root){throw 'bookmark fixture build failed'}
}elseif($Files -or $Mixed -or $Maintenance){
    $root=cargo run -q --locked -p flowgo-files --example file_fixture
    if($LASTEXITCODE -ne 0 -or !$root){throw 'file fixture build failed'}
    if($McpLoad){
        # All extra entries live in the new synthetic profile created above.
        $dataset=Join-Path $root 'Project/规模样本'
        New-Item -ItemType Directory -Path $dataset | Out-Null
        for($n=0;$n -lt 10000;$n++){
            $name=if($n%4 -eq 0){"报告-$n.flowbench"}else{"sample-$n.flowbench"}
            [IO.File]::Open((Join-Path $dataset $name),[IO.FileMode]::CreateNew).Dispose()
        }
        [IO.File]::Open((Join-Path $root 'Project/target/excluded.flowbench'),[IO.FileMode]::CreateNew).Dispose()
    }
}else{
    $root=Join-Path (Resolve-Path 'target').Path ('smoke-'+[guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $root | Out-Null
}
Write-Output $root
New-Item -ItemType Directory -Path "$root/Desktop" | Out-Null
New-Item -ItemType Directory -Path "$root/Microsoft/Windows/Start Menu/Programs" | Out-Null
$fixture=if($LaunchProfiles){'scripts/profile-fixture.rs'}else{'scripts/fixture.rs'}
rustc --crate-name flowgo_fixture $fixture -o "$root/Desktop/微信.exe"
if($LASTEXITCODE -ne 0){throw 'fixture build failed'}
$envTest=@{LOCALAPPDATA=$root;APPDATA=$root;ProgramData=$root;PUBLIC=$root;USERPROFILE=$root;CPUI_TRACE='1';FLOWGO_FIXTURE=$root}
if($InstalledFixture -or $TravelFixture){
    $envTest.ProgramFiles=$root
    $envTest['ProgramFiles(x86)']=$root
    $envTest.PATH=$root
}
if($Appearance -or $Language){
    $settingsFile="$root/flowGo/config/settings.json"
    New-Item -ItemType Directory -Path "$root/flowGo/config" | Out-Null
    '{"version":1,"preferences":{"onboarded":true,"appearance":"Light","hide_on_blur":false}}' | Set-Content -LiteralPath $settingsFile -Encoding utf8NoBOM
}
if($Recovery){
    $settingsFile="$root/flowGo/config/settings.json"
    $previous="$root/flowGo/config/settings.previous"
    New-Item -ItemType Directory -Path "$root/flowGo/config" | Out-Null
    # Legacy checkpoint deliberately includes values that may never be re-authorized.
    $seed=@{version=1;preferences=@{
        onboarded=$true;home='List';favorites=@('settings','notepad')
        aliases=@{demo=@('notepad')};private=$false;autostart=$true
        history=@(@{id='private-history';last=120;count=2})
        folders=@("$root/Desktop");arguments=@{notepad=@('private-argument')}
        clipboard=@{history=$true;paused=$true}
    }}
    $seed | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $previous -Encoding utf8NoBOM
    Set-Content -LiteralPath $settingsFile -Value '{"version":1,"preferences":' -Encoding utf8NoBOM
    $original=(Get-FileHash -LiteralPath $settingsFile).Hash
}
if($Portable){
    $settingsFile="$root/flowGo/config/settings.json"
    $seed=Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable
    $seed.preferences.discovery='Smart'
    $seed.preferences.indexed_apps=$true
    $seed | ConvertTo-Json -Depth 15 | Set-Content -LiteralPath $settingsFile -Encoding utf8NoBOM
    New-Item -ItemType Directory -Path "$root/Project/PortableFixture" | Out-Null
    Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$root/Project/PortableFixture/PortableFixture.exe"
    Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$root/Project/target/ExcludedFixture.exe"
}
if($Apps){
    # Only the temporary desktop, temporary installation roots and a legacy folder are granted.
    $settingsFile="$root/flowGo/config/settings.json"
    $custom=Join-Path $root 'Tools'
    $pinned=Join-Path $root 'Microsoft/Internet Explorer/Quick Launch/User Pinned/TaskBar'
    foreach($folder in @($custom,$pinned,"$root/flowGo/config","$root/Programs")){
        New-Item -ItemType Directory -Path $folder -Force | Out-Null
    }
    New-Item -ItemType HardLink -Path "$custom/微信.exe" -Target "$root/Desktop/微信.exe" | Out-Null
    $seed=@{version=1;preferences=@{onboarded=$true;folders=@($custom);source_options=@{
        system=$true;path=$false;program_files=$false;user_programs=$true;pinned=$true
    }}}
    if($Bookmarks){
        $seed.preferences.bookmarks=Get-Content -LiteralPath "$root/grants.json" -Raw | ConvertFrom-Json -AsHashtable
    }
    if($Clips){
        $seed.preferences.clipboard=@{history=$true;paused=$true;suggestions=$false}
    }
    if($Maintenance){
        $scope=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences.files
        $scope.enabled=$true
        $scope.history=$true
        $seed.preferences.files=$scope
    }
    if($Diagnostics){
        $seed.preferences.language='SimplifiedChinese'
        $seed.preferences.errors=$false
        $stamp=[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $day=[Math]::Floor($stamp/86400)
        $logFolder=New-Item -ItemType Directory -Path "$root/flowGo/logs" -Force
        $logFile=Join-Path $logFolder "flowgo-$day-0.jsonl"
        $op=[guid]::NewGuid().ToString('N')
        @(
            foreach($i in 0..11){
                $id=if($i -eq 0){$op}else{[guid]::NewGuid().ToString('N')}
                @{utc_s=$stamp;version='0.1.0';module='Desktop';level='Error';event='HotkeyConflict';operation=$id;stage='Register';elapsed_ms=$i;result='failure';os_error=1409;unlisted='PrivateSampleMarker'} | ConvertTo-Json -Compress
            }
            'badlog'
        ) | Set-Content -LiteralPath $logFile -Encoding utf8NoBOM
        Set-Content -LiteralPath "$logFolder/other.txt" -Value 'keep'
    }
    if($Favorites){
        $seed.preferences.favorites=@('settings','old-fixture')
        $seed.preferences.collection=@{groups=@('工作');labels=@{
            settings=@{category='工作';name='配置工具'}
            'old-fixture'=@{category='工作';name='旧版工具'}
        }}
    }
    if($QuickAlias -or $Tools -or $Bookmarks -or $Clips -or $Favorites -or $Diagnostics){
        $seed.preferences.hide_on_blur=$false
        $seed.preferences.shortcuts=$false
        $seed.preferences.source_options=@{system=$false}
        $seed.preferences.folders=@("$root/Desktop")
    }
    if($WindowPicker){
        $seed.preferences.hide_on_blur=$false
        $seed.preferences.shortcuts=$false
        $seed.preferences.source_options=@{system=$false}
        $compiler=Join-Path $env:WINDIR 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
        if($Mixed){
            $isolated=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences.files
            $isolated.enabled=$true
            $seed.preferences.files=$isolated
            $custom=Join-Path $root 'Project'
            $seed.preferences.folders=@($custom)
            Set-Content -LiteralPath "$custom/FlowWindowFixture.txt" -Value 'sample'
        }
        $windowFixture=Join-Path $custom 'FlowWindowFixture.exe'
        New-Item -ItemType File -Path "$root/window-test.flag" | Out-Null
        & $compiler /nologo /target:winexe /reference:System.Windows.Forms.dll "/out:$windowFixture" (Join-Path $PSScriptRoot 'window-fixture.cs')
        if($LASTEXITCODE -ne 0){throw 'window fixture build failed'}
    }
    if($LaunchProfiles){
        $envTest.FLOWGO_SAMPLE='parent'
        $envTest.FLOWGO_BASE='inherited'
        if($DynamicArguments){$envTest.FLOWGO_SAMPLE='alpha beta {query}'}
        New-Item -ItemType File -Path "$root/profile-test.flag" | Out-Null
        foreach($dir in @('项目甲 资料','before','after')){
            New-Item -ItemType Directory -Path (Join-Path $root $dir) | Out-Null
        }
    }
    if($Manual){
        $manualTarget=Join-Path $custom 'DemoToolCrashReporter.exe'
        Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination $manualTarget
        Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$custom/Sibling.exe"
        $seed.preferences.folders=@()
        $seed.preferences.shortcuts=$false
        $seed.preferences.source_options=@{system=$false}
        $seed.preferences.discovery='Review'
    }
    if($Smart){
        $smartRoot=Join-Path $custom 'DemoTool'
        New-Item -ItemType Directory -Path $smartRoot | Out-Null
        foreach($name in @('DemoTool','DemoToolHelper','DemoToolCrashReporter')){
            Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$smartRoot/$name.exe"
        }
        $seed.preferences.folders=@($smartRoot)
        $seed.preferences.shortcuts=$false
        $seed.preferences.source_options=@{system=$false}
        $seed.preferences.discovery='Smart'
    }
    if($Rules){
        Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$custom/DemoA.exe"
        $seed.preferences.display_rules=@(@{
            name='展示程序';enabled=$true;action='Show';condition=@{Wildcard='*.exe'};expires=$null
        })
    }
    if($Review){
        $seed.preferences.discovery='Review'
        foreach($name in @('DemoA','DemoB')){
            Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$custom/$name.exe"
        }
    }
    if($SingleSource){
        $second=Join-Path $root 'Second'
        New-Item -ItemType Directory -Path $second | Out-Null
        $seed.preferences.folders=@($custom,$second)
        $seed.preferences.folder_rules=@{
            $custom=@{name='Scope A';track=$false}
            $second=@{name='Scope B';track=$false}
        }
        $seed.preferences.shortcuts=$false
        $seed.preferences.source_options=@{system=$false}
    }
    if($AutoVersions){
        $seed.preferences.folders=@()
        $seed.preferences.shortcuts=$false
        $seed.preferences.auto_versions=$true
        $seed.preferences.source_options=@{system=$false;user_programs=$true}
    }
    if($Grouping -or $AutoVersions){
        # Synthetic version resources. The targets should never be launched by the editor.
        $compiler=Join-Path $env:WINDIR 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
        foreach($n in 1,2){
            @"
using System;
using System.IO;
using System.Reflection;
[assembly: AssemblyCompany("Fixture Labs")]
[assembly: AssemblyProduct("Fixture Term")]
[assembly: AssemblyFileVersion("$n.0.0.0")]
[assembly: AssemblyInformationalVersion("$n.0.0")]
class Fixture {
    public static void Main() {
        string root = Environment.GetEnvironmentVariable("FLOWGO_FIXTURE");
        if (!String.IsNullOrEmpty(root)) File.WriteAllText(Path.Combine(root, "started.txt"), "unexpected launch");
    }
}
"@ | Set-Content -LiteralPath "$root/fixture.cs" -Encoding utf8NoBOM
            $fixturePath="$custom\Version$n.exe"
            if($AutoVersions){
                $versionDir=Join-Path $root "Programs\FixtureTerm\$n.0.0"
                New-Item -ItemType Directory -Path $versionDir -Force | Out-Null
                $fixturePath=Join-Path $versionDir 'FixtureTerm.exe'
            }
            & $compiler /nologo /target:winexe "/out:$fixturePath" "$root\fixture.cs"
            if($LASTEXITCODE -ne 0){throw 'version fixture build failed'}
        }
    }
    $seed | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $settingsFile -Encoding utf8NoBOM
}
Add-Type -AssemblyName UIAutomationClient
function Invoke-FlowButton([IntPtr]$window,[string]$label,[int]$skip=0) {
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    foreach($child in $children){
        if ($child.Current.Name -eq $label){
            if($skip -gt 0){$skip--;continue}
            $invoke=$null
            if(($Files -or $Review -or $Rules -or $LaunchProfiles -or $QuickAlias -or $Mixed -or $Tools -or $Bookmarks -or $Clips -or $Favorites -or $Diagnostics) -and $child.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$invoke)){
                $invoke.Toggle()
                Start-Sleep -Milliseconds 450
                return
            }
            if(($SingleSource -or $LaunchProfiles -or $QuickAlias -or $Tools -or $Appearance -or $Language -or $Diagnostics -or $Favorites -or $Clips -or $Bookmarks) -and $child.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$invoke)){
                $invoke.Select()
                Start-Sleep -Milliseconds 450
                return
            }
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
function Assert-FlowPreview([IntPtr]$window,[string]$title,[string]$content,[bool]$visible) {
    for($i=0;$i -lt 25;$i++){
        if([FlowSmoke]::Find($app.Id,$title) -ne $window){throw 'preview window is no longer visible'}
        $node=[System.Windows.Automation.AutomationElement]::FromHandle($window)
        $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        $labels=@($children | ForEach-Object {$_.Current.Name})
        if(($labels.Where({$null -ne $_ -and $_.Contains($content)}).Count -gt 0) -eq $visible){return}
        Start-Sleep -Milliseconds 100
    }
    throw "unexpected preview visibility for $title (expected $visible)"
}
function Set-FlowValue([IntPtr]$window,[string]$label,[string]$value) {
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    foreach($child in $children){
        $pattern=$null
        if($child.Current.Name -eq $label -and $child.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$pattern)){
            $pattern.SetValue($value)
            Start-Sleep -Milliseconds 400
            return
        }
    }
    throw "missing editable control $label"
}
function Assert-FlowPortable([IntPtr]$window,[bool]$expected) {
    Invoke-FlowButton $window '应用管理'
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    for($i=0;$i -lt 30;$i++){
        $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        $names=@($children | ForEach-Object { $_.Current.Name })
        $present=$names -contains '来源与版本详情'
        if($present -eq $expected){break}
        Start-Sleep -Milliseconds 120
    }
    if($present -ne $expected){throw "portable source expected=$expected present=$present"}
    if($expected){
        Invoke-FlowButton $window '来源与版本详情'
        $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        $detail=($children | ForEach-Object { $_.Current.Name }) -join ' '
        if(!$detail.Contains('PortableFixture') -or !$detail.Contains('已授权索引目录')){throw 'unverified portable entry'}
        Invoke-FlowButton $window '返回应用管理'
    }
    Invoke-FlowButton $window '文件索引'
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
function Invoke-FlowEnterFolder([IntPtr]$window) {
    # Folder rows have no enter button; Alt+→ enters the selected folder.
    [void][FlowSmoke]::PostMessage($window,260,0x27,0x214D0001)
    [void][FlowSmoke]::PostMessage($window,261,0x27,-1052966911)
    Start-Sleep -Milliseconds 600
}
function Invoke-FlowLaunch([string[]]$cli) {
    $other=Start-Process -FilePath $exe -ArgumentList $cli -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/secondary.err"
    if(!$other.WaitForExit(5000) -or $other.ExitCode -ne 0){throw "secondary failed $($other.ExitCode)"}
}
if($Measure){
    . "$PSScriptRoot/test-performance.ps1"
    return
}
if($Mcp){
    $envTest.Remove('CPUI_TRACE')
    $envTest['CODEX_HOME']=Join-Path $root '.codex'
    $envTest['CLAUDE_CONFIG_DIR']=$root
    . "$PSScriptRoot/test-mcp.ps1"
}
$initial=if($Files){'--files'}elseif($Tools -or ($InstalledFixture -and $migrating)){'--settings'}else{'--show'}
$app=Start-Process -FilePath $exe -ArgumentList $initial -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/start.err"
try{
    if($Language){
        . "$PSScriptRoot/test-language.ps1"
        return
    }
    if($Appearance){
        . "$PSScriptRoot/test-appearance.ps1"
        return
    }
    if($Recovery){
        . "$PSScriptRoot/test-recovery.ps1"
        return
    }
    if($Files){
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Save-FlowWindow $view 'off'
        $cache="$root/flowGo/file-index-v1.cache"
        if(Test-Path -LiteralPath $cache){throw 'indexed while disabled'}
        Invoke-FlowButton $view '前往文件索引设置'
        $settings=Find-FlowWindow 'flowGo 设置'
        if($Portable){Assert-FlowPortable $settings $false}
        Invoke-FlowButton $settings '启用本机索引'
        for($i=0;$i -lt 50 -and !(Test-Path -LiteralPath $cache);$i++){Start-Sleep -Milliseconds 120}
        $manifest=Get-Content -Raw -LiteralPath $cache | ConvertFrom-Json -AsHashtable
        if($Mcp -and $manifest.version -eq 2){
            $index=$manifest.coverage[0]
            $expectedEntries=if($McpLoad){10005}else{4}
            $segment=Join-Path "$root/flowGo/file-index-v2" $index.segment
            if($index.phase -ne 'Ready' -or $index.visited -ne $expectedEntries -or
                !(Test-Path -LiteralPath $segment) -or $manifest.scope.excluded -notcontains (Join-Path $root 'Project/target')){
                throw 'MCP index scope mismatch'
            }
            Test-FlowMcp $settings
            return
        }
        $index=$manifest.view.coverage[0]
        if($Portable){
            if($index.entries.Count -ne 6 -or !$index.entries.ContainsKey('PortableFixture\PortableFixture.exe') -or $index.entries.ContainsKey('target\ExcludedFixture.exe')){throw 'portable index boundaries'}
            Assert-FlowPortable $settings $true
            Invoke-FlowButton $settings '暂停索引'
            Assert-FlowPortable $settings $false
            Invoke-FlowButton $settings '继续索引'
            Assert-FlowPortable $settings $true
            Invoke-FlowButton $settings '撤销授权'
            Invoke-FlowButton $settings '确认撤销授权'
            Assert-FlowPortable $settings $false
            $regular=Get-Content -Raw -LiteralPath "$root/flowGo/applications-v1.cache"
            if($regular.Contains('PortableFixture') -or (Test-Path "$root/started.txt") -or (Test-Path $cache)){throw 'portable cache or launch leak'}
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'authorized portable discovery, pause, resume and revocation passed'
            return
        }
        $expectedEntries=if($McpLoad){10005}else{4}
        if($index.entries.Count -ne $expectedEntries -or !$index.entries.ContainsKey('src\main.rs') -or $index.entries.ContainsKey('target\main.rs')){
            throw 'index scope mismatch'
        }
        if($Mcp){
            Test-FlowMcp $settings
            return
        }
        function Assert-FlowDirectory([string]$query,[string]$expected,[string[]]$forbidden,[string]$capture){
            Invoke-FlowLaunch @('--query',('"'+$query+'"'))
            $handle=Find-FlowWindow 'flowGo'
            for($i=0;$i -lt 25;$i++){
                if([FlowSmoke]::Find($app.Id,'flowGo') -ne $handle){throw 'directory launcher is no longer visible'}
                $node=[System.Windows.Automation.AutomationElement]::FromHandle($handle)
                $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
                $labels=@($children | ForEach-Object {$_.Current.Name})
                if($labels -contains $expected){break}
                Start-Sleep -Milliseconds 100
            }
            Save-FlowWindow $handle $capture
            if($labels -notcontains $expected){throw "missing directory result $expected"}
            foreach($item in $forbidden){
                if($labels -contains $item){throw "out-of-scope result $item"}
            }
        }
        Assert-FlowDirectory '@demo' '打开目录' @('main.rs','main.toml','readme.txt') 'scope-root'
        $launcher=Find-FlowWindow 'flowGo'
        if(![FlowSmoke]::Anchored($app.Id,$launcher,$false)){throw 'unexpected launcher work area or DPI anchor'}
        Invoke-FlowButton $launcher '预览'
        Assert-FlowPreview $launcher 'flowGo' '部分子项' $true
        Assert-FlowPreview $launcher 'flowGo' 'readme.txt' $true
        Assert-FlowPreview $launcher 'flowGo' 'main.rs' $false
        Save-FlowWindow $launcher 'quick-folder-preview'
        if(![FlowSmoke]::Anchored($app.Id,$launcher,$true)){throw 'preview moved the input or exceeded the work area'}
        Invoke-FlowButton $launcher '关闭预览'
        if(![FlowSmoke]::Anchored($app.Id,$launcher,$false)){throw 'input did not return to its initial anchor'}
        Write-Output 'work area, DPI anchor and preview bounds passed'
        Invoke-FlowEnterFolder $launcher
        Assert-FlowPreview $launcher 'flowGo' 'src' $true
        Assert-FlowPreview $launcher 'flowGo' 'readme.txt' $true
        Assert-FlowPreview $launcher 'flowGo' 'main.rs' $false
        Save-FlowWindow $launcher 'browse-root'
        Invoke-FlowEnterFolder $launcher
        Assert-FlowPreview $launcher 'flowGo' 'main.rs' $true
        Assert-FlowPreview $launcher 'flowGo' 'readme.txt' $false
        Save-FlowWindow $launcher 'browse-src'
        Invoke-FlowButton $launcher '上一级'
        Assert-FlowPreview $launcher 'flowGo' 'src' $true
        Invoke-FlowEnterFolder $launcher
        Invoke-FlowButton $launcher '查看全部'
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Assert-FlowPreview $view 'flowGo 文件搜索' 'main.rs' $true
        Assert-FlowPreview $view 'flowGo 文件搜索' 'readme.txt' $false
        Invoke-FlowButton $view '保存搜索'
        $saved=(Get-Content -Raw -LiteralPath "$root/flowGo/config/settings.json"|ConvertFrom-Json).preferences.saved_searches
        if($saved.Count -ne 1 -or $saved[0].folder.relative -ne 'src' -or !$saved[0].folder.identity -or !$saved[0].root -or $saved[0].offset -ne 0){throw 'saved folder scope mismatch'}
        Save-FlowWindow $view 'browse-full'
        Invoke-FlowButton $view '取消保存'
        Invoke-FlowButton $view '上一级'
        Assert-FlowPreview $view 'flowGo 文件搜索' '进入 src' $true
        Invoke-FlowButton $view '进入 src'
        Assert-FlowPreview $view 'flowGo 文件搜索' 'main.toml' $true
        Invoke-FlowButton $view '返回搜索'
        Assert-FlowPreview $view 'flowGo 文件搜索' '仅当前层' $false
        Write-Output 'direct children, navigation, handoff and saved folder identity passed'
        Assert-FlowDirectory '@DEMO ext:rs' 'main.rs' @('main.toml','readme.txt','打开目录') 'scope-query'
        Assert-FlowDirectory '@missing' '文件索引设置' @('打开目录','main.rs','main.toml','readme.txt') 'scope-error'
        Invoke-FlowLaunch @('--query','"f @demo ext:rs"')
        $launcher=Find-FlowWindow 'flowGo'
        Save-FlowWindow $launcher 'quick'
        Assert-FlowPreview $launcher 'flowGo' 'flowgo fixture preview' $false
        $anchor=[FlowSmoke+RECT]::new()
        [void][FlowSmoke]::GetWindowRect($launcher,[ref]$anchor)
        Invoke-FlowButton $launcher '预览'
        Assert-FlowPreview $launcher 'flowGo' 'flowgo fixture preview' $true
        Save-FlowWindow $launcher 'quick-preview'
        $expanded=[FlowSmoke+RECT]::new()
        [void][FlowSmoke]::GetWindowRect($launcher,[ref]$expanded)
        if([Math]::Abs($expanded.t-$anchor.t) -gt 1){throw 'preview moved the vertical anchor'}
        Invoke-FlowButton $launcher '关闭预览'
        Assert-FlowPreview $launcher 'flowGo' 'flowgo fixture preview' $false
        Invoke-FlowLaunch @('--files','"@demo ext:rs"')
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Assert-FlowPreview $view 'flowGo 文件搜索' 'flowgo fixture preview' $false
        Invoke-FlowButton $view '只读预览'
        Assert-FlowPreview $view 'flowGo 文件搜索' 'flowgo fixture preview' $true
        Save-FlowWindow $view 'preview'
        Invoke-FlowButton $view '隐藏预览'
        Assert-FlowPreview $view 'flowGo 文件搜索' 'flowgo fixture preview' $false
        Invoke-FlowButton $view '保存搜索'
        $config=(Get-Content -Raw -LiteralPath "$root/flowGo/config/settings.json"|ConvertFrom-Json).preferences
        if($config.saved_searches.Count -ne 1 -or $config.saved_searches[0].input -ne '@demo ext:rs'){throw 'saved query mismatch'}
        $sample=[System.Drawing.Bitmap]::new(333,166)
        try {
            $sample.SetPixel(33,33,[System.Drawing.Color]::Green)
            $sample.Save("$root/Project/fixture.png",[System.Drawing.Imaging.ImageFormat]::Png)
        } finally { $sample.Dispose() }
        Invoke-FlowLaunch @('--files','"@demo ext:png"')
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Assert-FlowPreview $view 'flowGo 文件搜索' 'fixture.png' $true
        Invoke-FlowButton $view '只读预览'
        Assert-FlowPreview $view 'flowGo 文件搜索' '333 × 166' $true
        Assert-FlowPreview $view 'flowGo 文件搜索' '本地图片缩略图' $true
        Save-FlowWindow $view 'image-preview'
        Invoke-FlowLaunch @('--files','"@demo ext:rs content:main"')
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Save-FlowWindow $view 'content-confirm'
        Invoke-FlowButton $view '手动开始读取'
        Save-FlowWindow $view 'content-result'
        Invoke-FlowButton $view '清除结果'
        Save-FlowWindow $view 'content-clear'
        # Only the two locally compiled marker programs are in this result set.
        foreach($name in @('BatchOne','BatchTwo')){
            Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$root/Project/$name.exe"
        }
        Invoke-FlowLaunch @('--files','"@demo Batch ext:exe"')
        $view=Find-FlowWindow 'flowGo 文件搜索'
        Assert-FlowPreview $view 'flowGo 文件搜索' 'BatchTwo.exe' $true
        Invoke-FlowButton $view '选择 BatchOne.exe'
        Invoke-FlowButton $view '选择 BatchTwo.exe'
        Assert-FlowPreview $view 'flowGo 文件搜索' '已选 2 项' $true
        Save-FlowWindow $view 'batch-select'
        Invoke-FlowButton $view '打开'
        Assert-FlowPreview $view 'flowGo 文件搜索' '即将打开 2 项' $true
        Invoke-FlowButton $view '取消'
        if((Test-Path "$root/BatchOne.started") -or (Test-Path "$root/BatchTwo.started")){throw 'unconfirmed batch ran'}
        Invoke-FlowButton $view '打开'
        Assert-FlowPreview $view 'flowGo 文件搜索' '即将打开 2 项' $true
        Save-FlowWindow $view 'batch-confirm'
        Rename-Item -LiteralPath "$root/Project/BatchTwo.exe" -NewName 'MovedFixture.exe'
        Invoke-FlowButton $view '确认打开'
        Assert-FlowPreview $view 'flowGo 文件搜索' '成功 1 项 · 跳过 1 项' $true
        Save-FlowWindow $view 'batch-report'
        if(!(Test-Path "$root/BatchOne.started") -or (Test-Path "$root/BatchTwo.started") -or !(Test-Path "$root/Project/MovedFixture.exe")){throw 'batch affected the wrong item'}
        Invoke-FlowButton $view '返回结果'
        Write-Output 'multi-select review, cancellation, live identity and partial result passed'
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
        Assert-FlowDirectory '@demo' '文件索引设置' @('打开目录','main.rs','readme.txt') 'scope-revoked'
        Invoke-FlowButton $settings '常规'
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0 -or (Test-Path -LiteralPath "$root/flowGo/desktop.endpoint")){throw 'shutdown failure'}
        Write-Output 'file index scope, directory aliases, query, preview button, saving, pause, resume, revocation and shutdown passed'
        return
    }
    if($Apps){
        $cache="$root/flowGo/applications-v1.cache"
        # The tools scenario opens its launcher only when a query is ready.
        if(!$Tools){
            $launcher=Find-FlowWindow 'flowGo'
            Invoke-FlowLaunch @('--settings')
        }
        $settings=Find-FlowWindow 'flowGo 设置'
        if($Maintenance){
            . "$PSScriptRoot/test-maintenance.ps1"
            return
        }
        if($Diagnostics){
            . "$PSScriptRoot/test-diagnostics.ps1"
            return
        }
        if($Favorites){
            . "$PSScriptRoot/test-favorites.ps1"
            return
        }
        if($Clips){
            . "$PSScriptRoot/test-clipboard.ps1"
            return
        }
        if($Bookmarks){
            . "$PSScriptRoot/test-bookmarks.ps1"
            return
        }
        if($Tools){
            . "$PSScriptRoot/test-tools.ps1"
            return
        }
        if($QuickAlias){
            . "$PSScriptRoot/test-quick-alias.ps1"
            return
        }
        if($WindowPicker){
            . "$PSScriptRoot/test-window-picker.ps1"
            return
        }
        if($LaunchProfiles){
            . "$PSScriptRoot/test-launch-profiles.ps1"
            return
        }
        if($Manual){
            Invoke-FlowButton $settings '搜索与启动'
            Invoke-FlowButton $settings '管理目录规则'
            Invoke-FlowButton $settings '添加单个程序'
            Set-FlowValue $settings '程序文件路径' $manualTarget
            Invoke-FlowButton $settings '核对程序'
            Save-FlowWindow $settings 'single-app'
            $before=(Get-Content -LiteralPath $settingsFile -Raw)
            Rename-Item -LiteralPath $manualTarget -NewName 'verified.tmp'
            Copy-Item -LiteralPath "$custom/Sibling.exe" -Destination $manualTarget
            Invoke-FlowButton $settings '确认添加'
            if((Get-Content -LiteralPath $settingsFile -Raw) -ne $before){throw 'replaced program was accepted'}
            Remove-Item -LiteralPath $manualTarget
            Rename-Item -LiteralPath "$custom/verified.tmp" -NewName 'DemoToolCrashReporter.exe'
            Invoke-FlowButton $settings '核对程序'
            Invoke-FlowButton $settings '确认添加'
            $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
            if($state.manual_apps.Count -ne 1 -or $state.folders.Count -or $state.approved_apps.Count -or $state.files.enabled){throw 'single target granted unintended access'}
            for($i=0;$i -lt 40;$i++){
                $items=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
                if($items.Count -eq 1){break}
                Start-Sleep -Milliseconds 120
            }
            if($items.Count -ne 1 -or $items[0].sources.Count -ne 1 -or $items[0].sources[0].kind -ne 'Manual' -or $state.manual_apps[$items[0].id] -ne $manualTarget){throw 'unexpected same-directory source'}
            Invoke-FlowButton $settings '应用管理'
            $node=[System.Windows.Automation.AutomationElement]::FromHandle($settings)
            $controls=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
            if(!($controls | Where-Object { $_.Current.Name -match '^待确认\s+1$' })){throw 'manual addition bypassed review'}
            Invoke-FlowButton $settings '搜索与启动'
            Invoke-FlowButton $settings '移除单项'
            $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
            if($state.manual_apps.Count -or !(Test-Path -LiteralPath $manualTarget) -or (Test-Path "$root/started.txt") -or (Test-Path "$root/flowGo/file-index-v1.cache")){throw 'unexpected removal or launch'}
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'single program replacement rejected, forced review retained, no sibling or launch, removal passed'
            return
        }
        if($Smart){
            Invoke-FlowButton $settings '应用管理'
            $node=[System.Windows.Automation.AutomationElement]::FromHandle($settings)
            for($i=0;$i -lt 40;$i++){
                $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
                $names=@($children | ForEach-Object { $_.Current.Name })
                if(($names -match '^全部\s+2$') -and ($names -match '^已收录\s+1$') -and ($names -match '^待确认\s+1$')){break}
                Start-Sleep -Milliseconds 100
            }
            if($i -eq 40 -or 'DemoTool' -notin $names){throw 'unexpected smart application groups'}
            $items=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
            if($items.Count -ne 2 -or 'DemoToolCrashReporter' -in $items.name){throw 'low confidence executable stored in app repair cache'}
            Invoke-FlowButton $settings '批量审核'
            Save-FlowWindow $settings 'smart-review'
            $children=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
            $names=@($children | ForEach-Object { $_.Current.Name })
            if('DemoToolHelper' -notin $names -or 'DemoToolCrashReporter' -in $names){throw 'incorrect smart review candidates'}
            if(!(Test-Path "$smartRoot/DemoToolCrashReporter.exe") -or (Test-Path "$root/started.txt") -or (Test-Path "$root/flowGo/file-index-v1.cache")){throw 'unexpected effect on files'}
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'smart discovery included main, queued helper and left reporter as a file only'
            return
        }
        if($Rules){
            Invoke-FlowButton $settings '应用管理'
            Invoke-FlowButton $settings '展示规则'
            Invoke-FlowButton $settings '新建规则'
            Set-FlowValue $settings '规则名称' '隐藏样本工具'
            Set-FlowValue $settings '匹配表达式' 'Demo*.exe'
            Save-FlowWindow $settings 'filter-preview'
            Invoke-FlowButton $settings '保存'
            $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
            if($state.display_rules.Count -ne 2 -or $state.display_rules[1].condition.Wildcard -ne 'Demo*.exe'){throw 'rule creation failed'}
            Invoke-FlowButton $settings '上移' 1
            $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
            if($state.display_rules[0].name -ne '隐藏样本工具'){throw 'priority did not change'}
            Invoke-FlowButton $settings '返回应用管理'
            $node=[System.Windows.Automation.AutomationElement]::FromHandle($settings)
            $controls=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
            if(!($controls | Where-Object { $_.Current.Name -match '^已隐藏\s+1$' })){throw 'hidden tab did not reflect rule'}
            Invoke-FlowButton $settings '展示规则'
            Invoke-FlowButton $settings '启用规则 隐藏样本工具'
            Invoke-FlowButton $settings '编辑'
            Set-FlowValue $settings '规则名称' '暂时停用'
            Invoke-FlowButton $settings '保存'
            $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
            if($state.display_rules[0].enabled -or $state.display_rules[0].name -ne '暂时停用'){throw 'edit changed enablement'}
            Invoke-FlowButton $settings '删除'
            Invoke-FlowButton $settings '确认删除'
            $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
            if($state.display_rules.Count -ne 1 -or $state.display_rules[0].action -ne 'Show'){throw 'wrong rule deleted'}
            Invoke-FlowButton $settings '重置规则'
            Invoke-FlowButton $settings '确认重置'
            $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
            if($state.display_rules.Count -or $state.approved_apps.Count -or $state.hidden_apps.Count -or $state.files.enabled -or (Test-Path "$root/started.txt")){throw 'unexpected display rule effects'}
            if(!(Test-Path -LiteralPath "$custom/DemoA.exe")){throw 'fixture removed'}
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'display rule preview, create, priority, visibility, toggle, edit, delete and reset passed'
            return
        }
        if($SingleSource){
            Invoke-FlowButton $settings '搜索与启动'
            Invoke-FlowButton $settings '来源状态'
            $items=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
            if($items.Count -ne 1 -or $items[0].sources.Count -ne 1){throw 'unexpected starting sources'}
            Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$custom/AddedA.exe"
            Copy-Item -LiteralPath "$root/Desktop/微信.exe" -Destination "$second/AddedB.exe"
            Invoke-FlowButton $settings '重新扫描'
            for($i=0;$i -lt 40;$i++){
                $items=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
                if($items.Count -ge 2){break}
                Start-Sleep -Milliseconds 100
            }
            Save-FlowWindow $settings 'source-status'
            if($items.Count -ne 2 -or 'AddedA' -notin $items.name -or 'AddedB' -in $items.name){throw 'refresh escaped source'}
            Invoke-FlowButton $settings '刷新来源'
            $items=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
            if($items.Count -ne 3 -or 'AddedB' -notin $items.name){throw 'full source refresh did not recover second scope'}
            if((Test-Path "$root/started.txt") -or (Test-Path "$root/flowGo/file-index-v1.cache")){throw 'unexpected app launch or file indexing'}
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'two untracked roots, independent rescan and full refresh passed'
            return
        }
        if($AutoVersions){
            $items=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
            $latest=($items | Where-Object program -like '*\2.0.0\FixtureTerm.exe').id
            if(!$latest -or $items.Count -ne 2){throw 'missing installed version fixture'}
            Invoke-FlowButton $settings '应用管理'
            Invoke-FlowButton $settings '版本分组'
            Save-FlowWindow $settings 'auto-versions'
            Invoke-FlowButton $settings '固定为首选'
            Invoke-FlowButton $settings '保存'
            $p=(Get-Content -LiteralPath $settingsFile -Raw|ConvertFrom-Json -AsHashtable).preferences
            if($p.version_groups[$latest].Count -ne 2){throw 'did not pin latest stable version'}
            Invoke-FlowButton $settings '版本分组'
            Invoke-FlowButton $settings '全部拆分'
            Invoke-FlowButton $settings '保存'
            Invoke-FlowButton $settings '手动刷新'
            $p=(Get-Content -LiteralPath $settingsFile -Raw|ConvertFrom-Json -AsHashtable).preferences
            if($p.version_groups.Count -or $p.separate_versions.Count -ne 2){throw 'split was not persisted'}
            Invoke-FlowButton $settings '版本分组'
            Invoke-FlowButton $settings '恢复自动'
            Invoke-FlowButton $settings '保存'
            $p=(Get-Content -LiteralPath $settingsFile -Raw|ConvertFrom-Json -AsHashtable).preferences
            if(!$p.auto_versions -or $p.version_groups.Count -or $p.separate_versions.Count -or (Test-Path "$root/started.txt")){throw 'restore automatic failed or program launched'}
            Invoke-FlowButton $settings '版本分组'
            Invoke-FlowButton $settings '固定为首选'
            Invoke-FlowButton $settings '取消'
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'automatic installed versions, pin, persistent split, refresh and restore passed'
            return
        }
        if($Grouping){
            $items=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
            $one=($items | Where-Object name -eq 'Version1').id
            $two=($items | Where-Object name -eq 'Version2').id
            if(!$one -or !$two -or $one -eq $two -or $items.Count -ne 3){throw 'invalid version fixture identities'}
            Invoke-FlowButton $settings '应用管理'
            Invoke-FlowButton $settings '版本分组'
            Invoke-FlowButton $settings '设为首选'
            Save-FlowWindow $settings 'versions'
            Invoke-FlowButton $settings '取消'
            $p=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
            if($p.version_groups.Count){throw 'cancelled version draft persisted'}
            Invoke-FlowButton $settings '版本分组'
            Invoke-FlowButton $settings '设为首选'
            Invoke-FlowButton $settings '保存'
            $p=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
            $members=$p.version_groups[$two]
            if($p.version_groups.Count -ne 1 -or $members.Count -ne 2 -or $one -notin $members -or $two -notin $members){throw 'wrong version group'}
            Invoke-FlowButton $settings '手动刷新'
            Invoke-FlowButton $settings '版本分组'
            Invoke-FlowButton $settings '全部拆分'
            Invoke-FlowButton $settings '保存'
            $p=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
            if($p.version_groups.Count -or (Test-Path "$root/started.txt")){throw 'group not removed or unexpected launch'}
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'version grouping, cancel, preferred identity, refresh and split passed'
            return
        }
        if($Review){
            Invoke-FlowButton $settings '应用管理'
            Invoke-FlowButton $settings '批量审核'
            Invoke-FlowButton $settings 'DemoA'
            Invoke-FlowButton $settings 'DemoB'
            Save-FlowWindow $settings 'selected-review'
            Invoke-FlowButton $settings '批量收录'
            $state=(Get-Content -LiteralPath $settingsFile -Raw|ConvertFrom-Json).preferences
            if($state.approved_apps.Count -ne 2 -or $state.hidden_apps.Count){throw 'invalid approval batch'}
            Invoke-FlowButton $settings '批量审核'
            Invoke-FlowButton $settings '微信'
            Invoke-FlowButton $settings '批量隐藏'
            $state=(Get-Content -LiteralPath $settingsFile -Raw|ConvertFrom-Json).preferences
            if($state.hidden_apps.Count -ne 1 -or $state.approved_apps.Count -ne 2 -or (Test-Path "$root/started.txt")){throw 'unexpected batch results'}
            Invoke-FlowButton $settings '常规'
            Invoke-FlowButton $settings '彻底退出 flowGo'
            if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
            Write-Output 'review batch approved two, hid one and did not launch any candidate'
            return
        }
        Invoke-FlowButton $settings '搜索与启动'
        Invoke-FlowButton $settings '刷新来源'
        Save-FlowWindow $settings 'sources'
        $appsFound=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
        if($appsFound.Count -ne 1 -or $appsFound[0].sources.Count -ne 2){throw 'unexpected app source count'}
        Invoke-FlowButton $settings '应用管理'
        Invoke-FlowButton $settings '使用与占用'
        Invoke-FlowButton $settings '统计目录'
        $usageNode=[System.Windows.Automation.AutomationElement]::FromHandle($settings)
        for($i=0;$i -lt 40;$i++){
            $controls=$usageNode.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
            $names=@($controls | ForEach-Object { $_.Current.Name })
            if($names -contains '重新统计' -and ($names -like '统计完成*')){break}
            Start-Sleep -Milliseconds 120
        }
        if($i -eq 40 -or !($names -contains '打开系统应用管理')){throw 'directory measurement failed'}
        Save-FlowWindow $settings 'app-usage'
        Invoke-FlowButton $settings '返回应用管理'
        Invoke-FlowButton $settings '来源与版本详情'
        Invoke-FlowButton $settings '设为主要来源' 1
        $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
        if($state.primary_sources[$appsFound[0].id] -notmatch '^[a-f0-9]{64}$'){throw 'primary preference missing'}
        Save-FlowWindow $settings 'preferred'
        # Retire only the hard link created above, leaving the original fixture intact.
        Remove-Item -LiteralPath "$custom/微信.exe"
        for($i=0;$i -lt 50;$i++){
            $items=(Get-Content -LiteralPath $cache -Raw|ConvertFrom-Json).items
            if($items.Count -eq 1 -and $items[0].sources.Count -eq 1){break}
            Start-Sleep -Milliseconds 100
        }
        if($items[0].sources.Count -ne 1){throw 'removed primary still present'}
        Start-Sleep -Milliseconds 300
        Save-FlowWindow $settings 'preferred-missing'
        $node=[System.Windows.Automation.AutomationElement]::FromHandle($settings)
        $nodes=$node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        if(!($nodes | Where-Object { $_.Current.Name -like '主要来源不可用*' })){throw 'missing source did not suspend the entry'}
        Invoke-FlowButton $settings '恢复自动选择'
        $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
        if($state.primary_sources.Count){throw 'primary preference retained'}
        New-Item -ItemType HardLink -Path "$custom/微信.exe" -Target "$root/Desktop/微信.exe" | Out-Null
        Invoke-FlowButton $settings '返回应用管理'
        Invoke-FlowButton $settings '搜索与启动'
        Invoke-FlowButton $settings '管理目录规则'
        Invoke-FlowButton $settings '添加目录'
        Invoke-FlowButton $settings '取消'
        Invoke-FlowButton $settings '编辑规则'
        Save-FlowWindow $settings 'rule'
        Set-FlowValue $settings '应用分类' '样本工具'
        Set-FlowValue $settings '显示名模板' '{name} · {folder}'
        Invoke-FlowButton $settings '保存'
        $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
        if($state.folder_rules[$custom].category -ne '样本工具' -or $state.folder_rules[$custom].template -ne '{name} · {folder}'){throw 'folder presentation was not committed'}
        if($state.folder_rules[$custom].depth -ne 4 -or $state.files.enabled){throw 'legacy depth changed or index enabled'}
        Invoke-FlowButton $settings '移除'
        for($i=0;$i -lt 40;$i++){
            $appsFound=(Get-Content -LiteralPath $cache -Raw | ConvertFrom-Json).items
            if($appsFound.Count -eq 1 -and $appsFound[0].sources.Count -eq 1){break}
            Start-Sleep -Milliseconds 100
        }
        if($appsFound[0].sources.Count -ne 1 -or $appsFound[0].sources[0].kind -ne 'Shortcuts'){throw 'revoked source retained'}
        Invoke-FlowButton $settings '应用管理'
        Invoke-FlowButton $settings '来源与版本详情'
        Save-FlowWindow $settings 'evidence'
        Invoke-FlowButton $settings '加入白名单'
        $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
        if($state.approved_apps.Count -ne 1 -or $state.approved_apps[0] -ne $appsFound[0].id){throw 'approval id mismatch'}
        Invoke-FlowButton $settings '恢复自动识别'
        Invoke-FlowButton $settings '隐藏'
        Invoke-FlowButton $settings '返回应用管理'
        $state=(Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).preferences
        if($state.approved_apps.Count -or $state.folders.Count -or $state.hidden_apps[0] -ne $appsFound[0].id){throw 'source or decision mismatch'}
        if((Test-Path "$root/started.txt") -or (Test-Path "$root/flowGo/file-index-v1.cache")){throw 'app executed or file index created'}
        Invoke-FlowButton $settings '常规'
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'shutdown failure'}
        Write-Output 'application sources, primary selection, suspension, reset, folder draft, legacy depth, revocation, approval and hide passed'
        return
    }
    if($InstalledFixture -and $migrating){
        $profile="$root/flowGo/config/settings.json"
        $legacy=Get-Content -LiteralPath $profile -Raw | ConvertFrom-Json
        if(!$legacy.preferences.onboarded){
            $guide=Find-FlowWindow 'flowGo · 首次引导'
            Invoke-FlowButton $guide '跳过'
            Write-Output 'skipped first run on a legacy profile without an onboarding flag'
        }
        $settings=Find-FlowWindow 'flowGo 设置'
        $legacy=Get-Content -LiteralPath $profile -Raw | ConvertFrom-Json
        if($legacy.version -notin 0,1 -or $legacy.preferences.home -ne 'Minimal' -or !$legacy.preferences.onboarded){
            throw 'Expected the existing profile on startup'
        }
        # Another isolated process may own the default hotkey. The header then
        # offers Retry, but the existing profile must still survive a save.
        $tree=[System.Windows.Automation.AutomationElement]::FromHandle($settings)
        $names=@($tree.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) |
            ForEach-Object { $_.Current.Name })
        if($names -contains '重试保存' -and ($names -match '已被其他软件占用')){
            Invoke-FlowButton $settings '重试保存'
        }else{
            Invoke-FlowButton $settings '保存更改'
        }
        if($names -notcontains '彻底退出 flowGo'){
            Invoke-FlowButton $settings '常规'
        }
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0 -or (Test-Path "$root/flowGo/desktop.endpoint")){
            throw 'Migration shutdown incomplete'
        }
        Write-Output 'opened installed settings and saved the existing profile'
        return
    }
    $guide=Find-FlowWindow 'flowGo · 首次引导'
    Save-FlowWindow $guide 'guide'
    if($TravelFixture){
        . "$PSScriptRoot/test-portable-display.ps1"
        return
    }
    if($InstalledFixture){
        $busy=Start-Process -FilePath "$sandbox/setup-b.exe" -ArgumentList '/S' -WorkingDirectory $sandbox -PassThru -WindowStyle Hidden
        if(!$busy.WaitForExit(30000) -or $busy.ExitCode -ne 10){throw 'running desktop did not block the update'}
        Invoke-FlowButton $guide '跳过'
        Invoke-FlowLaunch @('--settings')
        $settings=Find-FlowWindow 'flowGo 设置'
        # The same-version fixture must wait for the desktop lock, then reject
        # the version. It must never install anything or bypass the lock.
        $handoff=Start-Process -FilePath "$sandbox/setup-a.exe" -ArgumentList '/S /FROMFLOWGO' -WorkingDirectory $sandbox -PassThru -WindowStyle Hidden
        if($handoff.WaitForExit(1200)){throw "handoff returned while desktop was running ($($handoff.ExitCode))"}
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0 -or (Test-Path "$root/flowGo/desktop.endpoint")){throw 'shutdown incomplete'}
        if(!$handoff.WaitForExit(30000) -or $handoff.ExitCode -ne 0){throw "handoff failed ($($handoff.ExitCode))"}
        $saved=(Get-Content "$root/flowGo/config/settings.json" -Raw|ConvertFrom-Json).preferences
        if(!$saved.onboarded -or $saved.autostart -or $saved.files.enabled -or $saved.clipboard.history -or $saved.history.Count){
            throw 'unexpected installed defaults'
        }
        Write-Output 'installed first launch, busy upgrade rejection, lock handoff, private defaults and shutdown passed'
        return
    }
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
