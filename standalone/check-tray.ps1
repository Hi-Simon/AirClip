#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 只运行已构建独立版的隔离自检入口。窗口始终隐藏，不连接手机、不读取用户配置。
[CmdletBinding()]
param([ValidateRange(1,60)][int]$Rounds=50,[ValidateRange(0,3600)][int]$IdleSeconds=120)
$ErrorActionPreference='Stop'
$verified=& "$PSScriptRoot/desktop-package.ps1" -VerifyOnly
$exe=Join-Path $verified.独立版 'AirClip.exe'
function Assert-AirClipFresh {
    if([AirClipTrayCheck]::Other()){throw '已有独立版托盘自检进程'}
}
if(-not ('AirClipTrayCheck' -as [type])){
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AirClipTrayCheck {
    [DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern IntPtr FindWindow(string c,string title);
    [DllImport("user32.dll")]static extern uint GetWindowThreadProcessId(IntPtr w,out uint pid);
    [DllImport("user32.dll")]static extern IntPtr GetDlgItem(IntPtr w,int id);
    [DllImport("user32.dll")]static extern bool IsWindowEnabled(IntPtr w);
    [DllImport("user32.dll")]public static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32.dll")]static extern bool PostMessageW(IntPtr w,uint m,IntPtr p,IntPtr l);
    [DllImport("kernel32.dll")]static extern bool GetProcessIoCounters(IntPtr h,out IO counters);
    [StructLayout(LayoutKind.Sequential)]struct IO{
        public ulong readOps, writeOps, otherOps,read,write,other;
    }
    public static long Written(IntPtr h){return GetProcessIoCounters(h,out IO c)?(long)c.write:-1;}
    [StructLayout(LayoutKind.Sequential)]
    struct Info {
        public uint size, faults;
        public UIntPtr peak, total, pp, p, pn, n, page, maxPage, commit, resident;
        public ulong shared;
    }
    [DllImport("kernel32.dll", ExactSpelling = true)]
    static extern bool K32GetProcessMemoryInfo(IntPtr process, out Info counters, uint size);
    public static long Resident(IntPtr process) {
        Info info;
        if(!K32GetProcessMemoryInfo(process, out info, (uint)Marshal.SizeOf(typeof(Info)))) return -1;
        return (long)info.resident.ToUInt64();
    }
    const string WindowClass="NekoClip.Desktop.Check.v1";
    public static bool Other(){return FindWindow(WindowClass,null)!=IntPtr.Zero;}
    public static IntPtr Panel(int pid){
        var w=FindWindow(WindowClass,null);
        if(w==IntPtr.Zero || GetWindowThreadProcessId(w,out uint owner)==0 || owner!=pid)return IntPtr.Zero;
        return w;
    }
    public static bool Ready(IntPtr w){
        return GetDlgItem(w,102)!=IntPtr.Zero&&GetDlgItem(w,106)!=IntPtr.Zero&&GetDlgItem(w,107)!=IntPtr.Zero&&GetDlgItem(w,108)!=IntPtr.Zero&&!IsWindowEnabled(GetDlgItem(w,108))&&GetDlgItem(w,201)!=IntPtr.Zero&&!IsWindowEnabled(GetDlgItem(w,102))&&IsWindowEnabled(GetDlgItem(w,105))&&IsWindowEnabled(GetDlgItem(w,103));
    }
    public static bool Network(IntPtr w){return IsWindowEnabled(GetDlgItem(w,201));}
    public static bool Close(int pid){var w=Panel(pid);return w!=IntPtr.Zero&&PostMessageW(w,0x10,IntPtr.Zero,IntPtr.Zero);}
}
'@
}
$started=@()
$maxExit=0
$launch=@{FilePath=$exe;WindowStyle='Hidden';PassThru=$true}
$launch['ArgumentList']='--check-tray'
for($round=0;$round -lt $Rounds;$round++){
    Assert-AirClipFresh
    $clock=[Diagnostics.Stopwatch]::StartNew()
    $p=Start-Process @launch
    try{
        do{
            if($p.HasExited -or $clock.Elapsed.TotalSeconds -gt 12){throw '独立窗口未就绪或用户环境不适用'}
            Start-Sleep -Milliseconds 40
            $w=[AirClipTrayCheck]::Panel($p.Id)
        }until($w -ne [IntPtr]::Zero -and [AirClipTrayCheck]::Ready($w))
        $started+=$clock.ElapsedMilliseconds
        if([AirClipTrayCheck]::IsWindowVisible($w)){throw '静默启动显示了窗口'}
        if(!$round){
            $duplicate=Start-Process @launch
            try{
                if(!$duplicate.WaitForExit(4000) -or $duplicate.ExitCode -ne 0 -or [AirClipTrayCheck]::IsWindowVisible($w) -or $p.HasExited){throw '再次静默启动未能复用现有进程'}
            }finally{$duplicate.Dispose()}
        }
        if($round -eq 0 -and $IdleSeconds){
            Start-Sleep -Seconds 2
            $first=[AirClipTrayCheck]::Resident($p.Handle)
            $p.Refresh()
            $threadPeak=$p.Threads.Count
            $handles=$p.HandleCount
            $ms=$p.TotalProcessorTime.TotalMilliseconds
            $writes=[AirClipTrayCheck]::Written($p.Handle)
            $clock.Restart()
            do{
                Start-Sleep -Milliseconds 500
                $p.Refresh()
                $threadPeak=[Math]::Max($threadPeak,$p.Threads.Count)
            }while($clock.Elapsed.TotalSeconds -lt $IdleSeconds)
            $last=[AirClipTrayCheck]::Written($p.Handle)
            $cpu=($p.TotalProcessorTime.TotalMilliseconds-$ms)*100/$clock.Elapsed.TotalMilliseconds
            $mem=[AirClipTrayCheck]::Resident($p.Handle)
            if($first -le 0 -or $mem -le 0 -or $writes -lt 0 -or $last -lt $writes){throw "性能计数不可用，工作集 $first 至 $mem，写入 $writes 至 $last"}
            [pscustomobject]@{形态='独立版托盘自检，无授权与同步';检测到网络=[AirClipTrayCheck]::Network($w);秒=$IdleSeconds;私有工作集起始=$first;私有工作集结束=$mem;总工作集=$p.WorkingSet64;单核CPU百分比=[Math]::Round($cpu,4);写入字节=($last-$writes);峰值线程=$threadPeak;末次线程=$p.Threads.Count;句柄变化=($p.HandleCount-$handles)}
        }
        $clock.Restart()
        if(![AirClipTrayCheck]::Close($p.Id) -or !$p.WaitForExit(6000) -or $p.ExitCode -ne 0){throw '正常关窗未成功'}
        $maxExit=[Math]::Max($clock.ElapsedMilliseconds,[long]$maxExit)
    }finally{
        if(!$p.HasExited){
            $null=[AirClipTrayCheck]::Close($p.Id)
            if(!$p.WaitForExit(3000) -and $p.Path -eq $exe){$p.Kill();$null=$p.WaitForExit(5000)}
        }
        $p.Dispose()
    }
}
Assert-AirClipFresh
$sorted=@($started|Sort-Object)
[pscustomobject]@{启停次数=$Rounds;静默单实例=$true;启动P95毫秒=$sorted[[Math]::Ceiling($Rounds*0.95)-1];最长退出毫秒=$maxExit;残留=0;隔离模式=$true;哈希=(Get-FileHash -LiteralPath $exe).Hash}
