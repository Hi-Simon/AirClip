#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 两个内存端点运行实际同步循环。Windows 侧使用隐藏测试窗口，不连接设备，不访问真实剪贴板。
[CmdletBinding()]
param(
    [ValidateSet('Desktop','Plugin','Both')][string]$Mode='Both',
    [ValidateRange(5,180)][int]$IdleSeconds=45,
    [ValidateRange(0,1000)][int]$GapMs=250
)
. "$PSScriptRoot/env.ps1"
$env:CARGO_NET_OFFLINE='true'
if(!$env:CARGO_BUILD_JOBS){$env:CARGO_BUILD_JOBS='4'}
& "$PSScriptRoot/wifi-dependency.ps1"
$target=Join-Path $root 'target/bench094'
$rows=@(cargo test --offline --locked --lib --release --manifest-path "$root/standalone/Cargo.toml" --no-run --target-dir $target --message-format json-render-diagnostics)
Assert-NekoExit
$bins=@($rows | ForEach-Object { $_ | ConvertFrom-Json -Depth 64 } | Where-Object { $_.reason -ceq 'compiler-artifact' -and $_.target.name -ceq 'nekoclip_core' -and $_.profile.test -and $_.executable } | ForEach-Object executable)
if($bins.Count -ne 1 -or ![IO.Path]::GetFullPath($bins[0]).StartsWith($target+'\',[StringComparison]::OrdinalIgnoreCase)){throw '离线测试目标不符'}
if(!('NekoSample094' -as [type])){
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class NekoSample094 {
    [StructLayout(LayoutKind.Sequential)]
    struct Counters {
        public uint size, faults;
        public UIntPtr peakWorking, working, peakPaged, paged, peakNonpaged, nonpaged;
        public UIntPtr pagefile, peakPagefile, privateCommit, privateWorking;
        public ulong sharedCommit;
    }
    [DllImport("kernel32.dll")]
    static extern bool K32GetProcessMemoryInfo(IntPtr h,ref Counters info,uint size);
    public static long PrivateWorking(IntPtr h){
        Counters info=new Counters{size=(uint)Marshal.SizeOf<Counters>()};
        if(!K32GetProcessMemoryInfo(h,ref info,info.size))return 0;
        ulong n=info.privateWorking.ToUInt64();
        return n>info.working.ToUInt64()?0:(long)n;
    }
}
'@
}
$cases=@(
    if($Mode -ne 'Plugin'){'Desktop'}
    if($Mode -ne 'Desktop'){'Plugin'}
)
foreach($variant in $cases){
    $start=[Diagnostics.ProcessStartInfo]::new()
    $start.FileName=$bins[0]
    $start.CreateNoWindow=$true
    $start.UseShellExecute=$false
    $start.RedirectStandardOutput=$true
    $start.StandardOutputEncoding=[Text.Encoding]::UTF8
    $start.Environment['NEKOCLIP_LONG_REPLAY']='1'
    $start.Environment['NEKOCLIP_MEASURE_SECONDS']="$IdleSeconds"
    $start.Environment['NEKOCLIP_COPY_GAP']="$GapMs"
    if($variant -eq 'Desktop'){
        $start.Environment['NEKOCLIP_DESKTOP_REPLAY']='1'
    }else{ $null=$start.Environment.Remove('NEKOCLIP_DESKTOP_REPLAY') }
    foreach($arg in '--exact','--nocapture','--test-threads=1','station::duplex'){$start.ArgumentList.Add($arg)}
    $p=[Diagnostics.Process]::Start($start)
    try {
        $null=$p.Handle
        $read=$p.StandardOutput.ReadToEndAsync()
        $clock=[Diagnostics.Stopwatch]::StartNew()
        $samples=[Collections.Generic.List[object]]::new()
        while(!$p.WaitForExit(100)){
            if($clock.Elapsed.TotalSeconds -gt ($IdleSeconds+520)){throw '合成回放超时'}
            $p.Refresh()
            if($p.HasExited){break}
            $samples.Add([pscustomobject]@{
                Seconds=$clock.Elapsed.TotalSeconds
                Private=[NekoSample094]::PrivateWorking($p.Handle)
                Working=$p.WorkingSet64
                Threads=$p.Threads.Count
            })
        }
        $lines=$read.GetAwaiter().GetResult()
        if($p.ExitCode -ne 0 -or $lines -notmatch 'test result: ok. 1 passed' -or $lines -notmatch '每方向 100 次'){throw "回放异常 $lines"}
        $stats=@()
        foreach($state in 'Idle','Active'){
            # 仅取稳定空闲段或连续复制段，预热、切换与收尾时段留出余量。
            $subset=@($samples|Where-Object {
                if($state -eq 'Idle'){ $_.Seconds -gt 1 -and $_.Seconds -lt ($IdleSeconds-0.5) }
                else{ $_.Seconds -gt ($IdleSeconds+1) -and $_.Seconds -lt ($clock.Elapsed.TotalSeconds-2) }
            })
            $private=@($subset|Where-Object Private -gt 0|Sort-Object Private|ForEach-Object Private)
            $stats+=[ordered]@{
                Phase=$state
                Samples=$subset.Count
                PrivateMedianMiB=if($private.Count){[Math]::Round($private[[int][Math]::Floor(($private.Count-1)/2)]/1MB,2)}else{$null}
                PrivatePeakMiB=if($private.Count){[Math]::Round($private[-1]/1MB,2)}else{$null}
                WorkingPeakMiB=[Math]::Round(($subset|Measure-Object Working -Maximum).Maximum/1MB,2)
                PeakThreads=($subset|Measure-Object Threads -Maximum).Maximum
            }
        }
        [pscustomobject]@{
            Mode=$variant; GapMs=$GapMs; IdleSeconds=$IdleSeconds; SampleIntervalMs=100
            Profiling='CPU 按一个逻辑核，含两个内存端点。私有工作集取稳定区间采样。'
            Samples=$stats
            Results=@($lines -split '\r?\n'|Where-Object {$_ -match '单核|P50/P95|test result:'})
        }
    } finally {
        if(!$p.HasExited){$p.Kill();[void]$p.WaitForExit(3000)}
        $p.Dispose()
    }
}
