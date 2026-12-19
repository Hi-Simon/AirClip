#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 启动隐藏的真实发行版。只做未配对、关闭同步的生命周期测试，不读取或替换剪贴板。
[CmdletBinding()]
param([ValidateRange(1,60)][int]$Rounds=3,[ValidateRange(0,600)][int]$IdleSeconds=10)
. "$PSScriptRoot/../scripts/env.ps1"
$ErrorActionPreference='Stop'
if([Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw '请以普通用户测试'}
. "$PSScriptRoot/release.ps1"
$desktop="$release/nekoclip-desktop.exe"
$exe=(Get-Item -LiteralPath $desktop -Force).FullName
if((Get-FileHash -LiteralPath $exe).Hash -cne (Get-FileHash -LiteralPath "$release/nekoclip-desktop.exe").Hash){throw '待测程序与发行版不符'}
$data=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'NekoClip/Desktop/v1'
function Assert-NekoDesktopFresh {
    if(Test-Path -LiteralPath $data){throw '已有独立版数据，拒绝启动测试'}
    if(Get-Process -Name 'NekoClipDesktop','nekoclip-desktop' -ErrorAction SilentlyContinue){throw '已有运行中的独立版'}
}
Assert-NekoDesktopFresh
if(-not ('ClipDesktopCheck' -as [type])){
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ClipDesktopCheck {
    [DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern IntPtr FindWindow(string c,string title);
    [DllImport("user32.dll")]static extern uint GetWindowThreadProcessId(IntPtr w,out uint pid);
    [DllImport("user32.dll")]static extern IntPtr GetDlgItem(IntPtr w,int id);
    [DllImport("user32.dll")]static extern bool IsWindowEnabled(IntPtr w);
    [DllImport("user32.dll")]static extern bool PostMessageW(IntPtr w,uint m,IntPtr p,IntPtr l);
    [DllImport("kernel32.dll")]static extern bool GetProcessIoCounters(IntPtr h,out IO counters);
    [StructLayout(LayoutKind.Sequential)]struct IO{
        public ulong readOps, writeOps, otherOps,read,write,other;
    }
    public static long Written(IntPtr h){return GetProcessIoCounters(h,out IO c)?(long)c.write:-1;}
    public static IntPtr Panel(int pid){
        var w=FindWindow("NekoClip.Desktop.Panel.v1",null);
        if(w==IntPtr.Zero || GetWindowThreadProcessId(w,out uint owner)==0 || owner!=pid)return IntPtr.Zero;
        return w;
    }
    public static bool Ready(IntPtr w){
        return GetDlgItem(w,102)!=IntPtr.Zero&&!IsWindowEnabled(GetDlgItem(w,102))&&IsWindowEnabled(GetDlgItem(w,105));
    }
    public static bool Network(IntPtr w){return IsWindowEnabled(GetDlgItem(w,101));}
    public static bool Close(int pid){var w=Panel(pid);return w!=IntPtr.Zero&&PostMessageW(w,0x10,IntPtr.Zero,IntPtr.Zero);}
}
'@
}
function Get-NekoDesktopPrivate([int]$ProcessId){
    [int64](Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess = $ProcessId").WorkingSetPrivate
}
$started=@()
$maxExit=0
for($round=0;$round -lt $Rounds;$round++){
    Assert-NekoDesktopFresh
    $clock=[Diagnostics.Stopwatch]::StartNew()
    $p=Start-Process -FilePath $exe -WindowStyle Hidden -PassThru
    try{
        do{
            if($p.HasExited -or $clock.Elapsed.TotalSeconds -gt 12){throw '独立窗口未就绪或用户环境不适用'}
            Start-Sleep -Milliseconds 40
            $w=[ClipDesktopCheck]::Panel($p.Id)
        }until($w -ne [IntPtr]::Zero -and [ClipDesktopCheck]::Ready($w))
        $started+=$clock.ElapsedMilliseconds
        if($round -eq 0 -and $IdleSeconds){
            Start-Sleep -Seconds 2
            $first=Get-NekoDesktopPrivate $p.Id
            $p.Refresh()
            $threadPeak=$p.Threads.Count
            $handles=$p.HandleCount
            $ms=$p.TotalProcessorTime.TotalMilliseconds
            $writes=[ClipDesktopCheck]::Written($p.Handle)
            $clock.Restart()
            do{
                Start-Sleep -Milliseconds 500
                $p.Refresh()
                $threadPeak=[Math]::Max($threadPeak,$p.Threads.Count)
            }while($clock.Elapsed.TotalSeconds -lt $IdleSeconds)
            $last=[ClipDesktopCheck]::Written($p.Handle)
            $cpu=($p.TotalProcessorTime.TotalMilliseconds-$ms)*100/$clock.Elapsed.TotalMilliseconds
            $mem=Get-NekoDesktopPrivate $p.Id
            if($first -le 0 -or $mem -le 0 -or $writes -lt 0 -or $last -lt $writes){throw '性能计数不可用'}
            [pscustomobject]@{形态='独立版默认关闭';检测到网络=[ClipDesktopCheck]::Network($w);秒=$IdleSeconds;私有工作集起始=$first;私有工作集结束=$mem;总工作集=$p.WorkingSet64;单核CPU百分比=[Math]::Round($cpu,4);写入字节=($last-$writes);峰值线程=$threadPeak;末次线程=$p.Threads.Count;句柄变化=($p.HandleCount-$handles)}
        }
        $clock.Restart()
        if(![ClipDesktopCheck]::Close($p.Id) -or !$p.WaitForExit(6000) -or $p.ExitCode -ne 0){throw '正常关窗未成功'}
        $maxExit=[Math]::Max($clock.ElapsedMilliseconds,[long]$maxExit)
    }finally{
        if(!$p.HasExited){
            $null=[ClipDesktopCheck]::Close($p.Id)
            if(!$p.WaitForExit(3000) -and $p.Path -eq $exe){$p.Kill();$null=$p.WaitForExit(5000)}
        }
        $p.Dispose()
    }
}
Assert-NekoDesktopFresh
$sorted=@($started|Sort-Object)
[pscustomobject]@{启停次数=$Rounds;启动P50毫秒=$sorted[[Math]::Ceiling($Rounds*0.50)-1];启动P95毫秒=$sorted[[Math]::Ceiling($Rounds*0.95)-1];最长退出毫秒=$maxExit;残留=0;创建用户目录=$false;哈希=(Get-FileHash -LiteralPath $exe).Hash}
