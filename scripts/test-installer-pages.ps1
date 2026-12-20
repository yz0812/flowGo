# Dot-sourced by test-installer.ps1. Hidden fixture dialogs only, no global input.
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class FlowWizard {
    public delegate bool Handler(IntPtr h,IntPtr param);
    [DllImport("user32.dll")] static extern bool EnumWindows(Handler cb, IntPtr param);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr w, Handler cb, IntPtr p);
    [DllImport("user32.dll",CharSet=CharSet.Unicode,ExactSpelling=true)]
    static extern int GetWindowTextW(IntPtr h, StringBuilder buf, int n);
    [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr w, out int p);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr w, int msg, IntPtr a, IntPtr b);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr h,int msg, IntPtr wp, IntPtr lp, int flags, int ms, out IntPtr result);
    static bool Matches(IntPtr h, int p) {
        int pid;
        return h!=IntPtr.Zero&&GetWindowThreadProcessId(h,out pid)!=0&&p==pid;
    }
    static string Text(IntPtr h) {
        var b=new StringBuilder(1024);
        GetWindowTextW(h,b,b.Capacity);
        return b.ToString();
    }
    public static IntPtr Wizard(int pid) {
        var result=IntPtr.Zero;
        EnumWindows((h,p)=>{
            if (Matches(h,pid)&&Text(h).Contains("flowGo")) result=h;
            return true;
        },IntPtr.Zero);
        return result;
    }
    public static Dictionary<string,int> Controls(int pid, IntPtr h) {
        var labels=new Dictionary<string,int>();
        if(Matches(h,pid)) EnumChildWindows(h,(c,p)=>{
            if (Matches(c,pid)) {
                var text=Text(c);
                IntPtr state;
                if(text.Length>0&&SendMessageTimeoutW(c,0xF0,IntPtr.Zero,IntPtr.Zero,2,500,out state)!=IntPtr.Zero)
                    labels[text]=(int)state;
            }
            return true;
        }, IntPtr.Zero);
        return labels;
    }
    public static bool Cancel(int pid, IntPtr h) {
        return Matches(h,pid) && PostMessageW(h,16,IntPtr.Zero,IntPtr.Zero);
    }
    public static bool Click(int pid, IntPtr h, string label) {
        if (!Matches(h,pid)) return false;
        IntPtr found=IntPtr.Zero;
        EnumChildWindows(h,(c,p)=>{
            if (Matches(c,pid) && Text(c)==label) found=c;
            return true;
        },IntPtr.Zero);
        return Matches(found,pid) && PostMessageW(found,0xF5,IntPtr.Zero,IntPtr.Zero);
    }
}
"@
function Assert-FixturePage([string]$stage,[switch]$Complete,[switch]$Custom){
    $options=@{FilePath="$folder/setup-a.exe";WorkingDirectory=$folder;WindowStyle='Hidden';PassThru=$true}
    switch($stage){
        '安装' {}
        '覆盖安装' {$options.FilePath="$folder/setup-local.exe"}
        '升级' {$options.FilePath="$folder/setup-b.exe"}
        {$_ -in '回退','卸载'} {
            $options.FilePath=Join-Path $folder ("dialog-"+[guid]::NewGuid().ToString('N')+'.exe')
            Copy-Item -LiteralPath "$live/Uninstall.exe" -Destination $options.FilePath
            $options.ArgumentList=if($stage -eq '回退'){"/ROLLBACK _?=$live"}else{"_?=$live"}
        }
        default {throw 'unknown wizard'}
    }
    $process=Start-Process @options
    try{
        $title="$stage flowGo"
        $button=if($stage -eq '回退'){'确认回退'}elseif($stage -eq '安装'){'立即安装'}else{$stage}
        $required=@($title,$button)
        if($stage -eq '安装'){$required+=@('浏览…','创建桌面快捷方式','在开始菜单创建快捷方式','开机自动启动','管理员模式（首次引导完成后请求授权）')}
        if($stage -eq '卸载'){$required+=@('清除可重建的文件索引缓存','删除设置、收藏和历史')}
        for($i=0;$i -lt 120;$i++){
            if($process.HasExited){throw "premature exit $stage $($process.ExitCode)"}
            $window=[FlowWizard]::Wizard($process.Id)
            $labels=[FlowWizard]::Controls($process.Id,$window)
            # The header is set before nsDialogs has created the checkboxes and button.
            $missing=@($required | Where-Object {!$labels.ContainsKey($_)})
            if(!$missing.Count){break}
            Start-Sleep -Milliseconds 100
        }
        if($missing.Count){throw "missing controls for $title ($($missing -join ', '))"}
        if($stage -eq '安装' -and ($labels['在开始菜单创建快捷方式'] -ne 1 -or
            $labels['创建桌面快捷方式'] -ne 1 -or $labels['管理员模式（首次引导完成后请求授权）'] -ne 1 -or $labels['开机自动启动'] -ne 0)){throw 'unexpected setup defaults'}
        if($stage -eq '卸载' -and ($labels['清除可重建的文件索引缓存'] -ne 0 -or
            $labels['删除设置、收藏和历史'] -ne 0)){throw 'unexpected uninstall defaults'}
        if($Complete){
            if($stage -eq '安装' -and !$Custom -and
                ![FlowWizard]::Click($process.Id,$window,'管理员模式（首次引导完成后请求授权）')){throw 'Could not disable admin mode'}
            if($Custom -and (![FlowWizard]::Click($process.Id,$window,'浏览…') -or
                ![FlowWizard]::Click($process.Id,$window,'开机自动启动'))){throw 'Could not select custom options'}
            if($stage -notin '安装','覆盖安装' -or ![FlowWizard]::Click($process.Id,$window,$button)){throw 'Cannot start fixture install'}
            for($i=0;$i -lt 450;$i++){
                if($process.HasExited){throw "Missing finish page: $($process.ExitCode)"}
                $labels=[FlowWizard]::Controls($process.Id,$window)
                if($labels.ContainsKey("flowGo ${stage}成功") -and $labels.ContainsKey('立即体验') -and $labels.ContainsKey('稍后启动')){break}
                Start-Sleep -Milliseconds 100
            }
            if($i -eq 450){throw "Incomplete finish page: $($labels.Keys -join ', ')"}
            $finish=if($Custom){'立即体验'}else{'稍后启动'}
            if(![FlowWizard]::Click($process.Id,$window,$finish) -or !$process.WaitForExit(8000) -or $process.ExitCode -ne 0){
                throw "Finish action failed: $finish"
            }
            Write-Output "Interactive install and finish page passed: $finish"
            return
        }
        if(![FlowWizard]::Cancel($process.Id,$window) -or !$process.WaitForExit(8000) -or $process.ExitCode -ne 1){
            throw "cancel failed for $title"
        }
        Write-Output "$title controls and cancel passed"
    }finally{
        if(!$process.HasExited){Stop-Process -InputObject $process}
    }
}
