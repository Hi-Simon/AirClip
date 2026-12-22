#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 使用一次性公钥和本地响应回放真实的跨进程交接。不会生成可用于正式版的更新包。
[CmdletBinding()]
param()
. "$PSScriptRoot/../../scripts/env.ps1"
$ErrorActionPreference='Stop'
$standalone=[IO.Path]::GetDirectoryName($PSScriptRoot)
$target=[IO.Path]::GetFullPath("$root/target")
$lab=Join-Path $target ('upgrade-lab-'+[guid]::NewGuid().ToString('N'))
$build=Join-Path $target 'update-fixtures'
if ((Get-Item -LiteralPath $target -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw '构建目录不能是链接。'}
# 跨进程回放只使用另一个测试实例锁和合成数据，不影响正在工作的正式版。
if (Get-Process -Name 'AirClip','apply' -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith("$target\upgrade-lab-",[StringComparison]::OrdinalIgnoreCase)
}){throw '另一个更新回放测试尚未退出。'}
$null=New-Item -ItemType Directory -Path $lab
$issuer=[Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
function Assert-UpdateFixture([bool]$Condition,[string]$Check){
    if (!$Condition) {throw "独立版更新检查未通过，$Check"}
}
function Start-UpdateFixture([string]$Mode){
    $p=Start-Process -FilePath "$app/AirClip.exe" -ArgumentList "--fixtures-$Mode" -PassThru -WindowStyle Hidden
    if (!$p.WaitForExit(20000) -or $p.ExitCode -ne 0) {throw "更新测试进程失败 $Mode $($p.ExitCode)"}
    [int][IO.File]::ReadAllText("$case/state")
}
function Test-UpdatedFixture([string]$Expectation,[string]$Dir) {
    $clock=[Diagnostics.Stopwatch]::StartNew()
    while (![IO.File]::Exists("$case/restarted") -and $clock.Elapsed.TotalSeconds -lt 20){Start-Sleep -Milliseconds 60}
    Assert-UpdateFixture ([IO.File]::Exists("$case/restarted")) "重启未完成 $Expectation"
    $actual=[IO.File]::ReadAllText("$case/restarted")
    Assert-UpdateFixture ($actual -ceq $Expectation) "重启 $actual"
    Assert-UpdateFixture ([IO.File]::ReadAllText("$case/probe") -ceq '8.1.2') '缺少新版本启动探测'
    foreach($name in $names){
        $a=(Get-FileHash -LiteralPath "$app/$name").Hash
        $b=(Get-FileHash -LiteralPath "$Dir/$name").Hash
        Assert-UpdateFixture ($a -ceq $b) "安装内容 $name"
    }
    foreach ($name in $private) {
        Assert-UpdateFixture ([IO.File]::ReadAllText("$user/$name") -ceq "synthetic-$name") '配对和设置必须逐字节保留'
    }
    Assert-UpdateFixture (![IO.File]::Exists("$app/.airclip-update/ready.nku")) '应清除已处理的包'
    Assert-UpdateFixture (![IO.File]::Exists("$app/.airclip-update/old-0")) '已完成事务不残留备份'
}
function New-UpdateFixture([string]$Id){
    $dir=Join-Path $lab $Id
    $null=New-Item -Path $dir -ItemType Directory
    [IO.File]::WriteAllText("$dir/fixture.guard",'AirClip-Update-Fixture')
    Copy-Item -LiteralPath $old -Destination "$dir/安装 目录" -Recurse
    Copy-Item -LiteralPath $sample.更新包 -Destination "$dir/fixture.nku"
    $null=New-Item -ItemType Directory -Path "$dir/user-data"
    foreach ($name in $private){[IO.File]::WriteAllText("$dir/user-data/$name","synthetic-$name")}
    $dir
}
try {
    $crate=Join-Path $lab 'fixture'
    $null=New-Item -ItemType Directory -Path "$crate/src/desktop","$crate/update"
    Copy-Item -LiteralPath "$standalone/src/desktop/update" -Destination "$crate/src/desktop/update" -Recurse
    Copy-Item -LiteralPath "$standalone/src/desktop/update.rs" -Destination "$crate/src/desktop/update.rs"
    Copy-Item -LiteralPath "$PSScriptRoot/fixture.rs" -Destination "$crate/src/main.rs"
    Copy-Item -LiteralPath "$standalone/Cargo.lock" -Destination "$crate/Cargo.lock"
    $point=$issuer.ExportParameters($false).Q
    $pub="$crate/update/publisher.pub"
    [IO.File]::WriteAllText($pub,[Convert]::ToBase64String([byte[]](@(4)+$point.X+$point.Y)))
    $toml=[IO.File]::ReadAllText("$standalone/Cargo.toml")
    $deps=([regex]::Matches($toml,'(?m)^(?:ring|flate2|sha2|base64) = "=[0-9.]+"')|ForEach-Object Value) -join [Environment]::NewLine
    $names='AirClip.exe','请先阅读.txt','LICENSE','licenses/LINKING-EXCEPTION.txt','NOTICE.txt','licenses/idevice.txt','licenses/dependencies.txt'
    $private='wireless-pair.v1','settings-v3.dpapi','settings-v2.dpapi','cache.dummy'
    $old=Join-Path $lab '8.1.1'
    $new=Join-Path $lab '8.1.2'
    foreach($v in '8.1.1','8.1.2'){
        $manifest=@"
[package]
name = "airclip-update-fixture"
edition = "2024"
version = "$v"
[dependencies]
$deps
windows-sys = { version = "=0.61.2", features = ["Win32_Foundation", "Win32_Security", "Win32_Storage_FileSystem", "Win32_System_Registry", "Win32_System_Threading"] }
"@
        [IO.File]::WriteAllText("$crate/Cargo.toml",$manifest)
        cargo build --offline --manifest-path "$crate/Cargo.toml" --target-dir $build --quiet
        Assert-NekoExit
        $null=New-Item -ItemType Directory -Path "$lab/$v/licenses" -Force
        Copy-Item -LiteralPath "$build/debug/airclip-update-fixture.exe" -Destination "$lab/$v/AirClip.exe"
        foreach($name in $names[1..6]){[IO.File]::WriteAllText("$lab/$v/$name","fixture-$v-$name")}
    }
    $sample=& "$PSScriptRoot/bundle.ps1" -Verified ([pscustomobject]@{独立版=$new;包="$lab/fixture.zip"}) -Version 8.1.2 -PublicFile $pub -Issuer $issuer
    $case=New-UpdateFixture '自动安装'
    $app="$case/安装 目录"
    $user="$case/user-data"
    Assert-UpdateFixture ((Start-UpdateFixture 'auto') -eq 5) '下载完成后保留原进程'
    [IO.File]::WriteAllText("$user/wireless-ddi.pending",'pending')
    Assert-UpdateFixture ((Start-UpdateFixture 'launch') -eq 5) '未确认或损坏的映像回执必须推迟更新'
    Assert-UpdateFixture (![IO.File]::Exists("$case/probe")) '不得提前启动'
    [IO.File]::WriteAllText("$user/wireless-ddi.pending",'fixture-confirmed-only')
    Assert-UpdateFixture ((Start-UpdateFixture 'tray') -eq 16) '自动升级交接'
    Test-UpdatedFixture '8.1.2 --after-update-tray 1' $new
    Assert-UpdateFixture ([IO.File]::ReadAllText("$user/wireless-ddi.pending") -ceq 'fixture-confirmed-only') '保留已确认映像凭据'
    $case=New-UpdateFixture '手动安装'
    $app="$case/安装 目录"
    $user="$case/user-data"
    Assert-UpdateFixture ((Start-UpdateFixture 'off') -eq 0) '停用自动检查'
    Assert-UpdateFixture (![IO.File]::Exists("$case/checked")) '停用时不能发网络请求'
    Assert-UpdateFixture ((Start-UpdateFixture 'manual') -eq 4) '关闭自动更新后仍可手动更新'
    Test-UpdatedFixture '8.1.2 --after-update 0' $new
    $case=New-UpdateFixture '自检失败'
    $app="$case/安装 目录"
    $user="$case/user-data"
    [IO.File]::WriteAllText("$case/bad-probe",'fail')
    Assert-UpdateFixture ((Start-UpdateFixture 'auto') -eq 5) '回滚样本准备'
    Assert-UpdateFixture ((Start-UpdateFixture 'launch') -eq 16) '回滚样本交接'
    Test-UpdatedFixture '8.1.1 --after-update 9' $old
    Assert-UpdateFixture ((Start-UpdateFixture 'launch') -eq 9) '失败版本不得反复自动重启'
    $case=New-UpdateFixture '篡改更新'
    $app="$case/安装 目录"
    $user="$case/user-data"
    Assert-UpdateFixture ((Start-UpdateFixture 'auto') -eq 5) '篡改样本准备'
    $file="$app/.airclip-update/ready.nku"
    $bad=[IO.File]::ReadAllBytes($file)
    $bad[-1]=$bad[-1] -bxor 1
    [IO.File]::WriteAllBytes($file,$bad)
    Assert-UpdateFixture ((Start-UpdateFixture 'launch') -eq 9) '启动时二次验签并拒绝替换'
    Assert-UpdateFixture (![IO.File]::Exists($file) -and ![IO.File]::Exists("$case/probe")) '隔离失败包'
    $leftOver=@(Get-Process -Name 'apply','AirClip' -ErrorAction SilentlyContinue | Where-Object {$_.Path -and $_.Path.StartsWith("$lab\",[StringComparison]::OrdinalIgnoreCase)})
    Assert-UpdateFixture ($leftOver.Count -eq 0) '更新进程未退出'
    [pscustomobject]@{旧版='8.1.1';新版='8.1.2';离线模拟发布=$true;自动更新=$true;手动更新=$true;托盘重启=$true;未确认回执推迟=$true;已确认回执保留=$true;篡改拒绝=$true;启动回滚=$true;保留设置=$true;残留进程=0}
} finally {
    $issuer.Dispose()
    if ([IO.Path]::GetDirectoryName($lab) -ceq $target -and [IO.Path]::GetFileName($lab) -cmatch '^upgrade-lab-[0-9a-f]{32}$' -and (Test-Path -LiteralPath $lab)){
        $items=@(Get-Item -LiteralPath $lab -Force)+@(Get-ChildItem -LiteralPath $lab -Recurse -Force)
        if ($items | Where-Object {($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($_.FullName -cne $lab -and !$_.FullName.StartsWith("$lab\",[StringComparison]::OrdinalIgnoreCase))}){throw '隔离目录出现链接或外部条目，已停止清理。'}
        Remove-Item -LiteralPath $lab -Force -Recurse
    }
}
