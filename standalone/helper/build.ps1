#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 使用同批插件二进制生成摘要。正式版和隔离验证版相互拒绝。
[CmdletBinding()]
param([switch]$BuildObjectTests)
. "$PSScriptRoot/../../scripts/env.ps1"
$ErrorActionPreference='Stop'
$version=(Get-Content -LiteralPath "$PSScriptRoot/../plugin.json" -Raw |ConvertFrom-Json).version
if($version -cne '0.9.4'){throw '请先同步文件助手版本'}
$folder='files-094'
$work=Join-Path "$root/target" $folder
$null=[IO.Directory]::CreateDirectory($work)
if((Get-Item -LiteralPath $work -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw '构建目录异常'}
. "$PSScriptRoot/../release.ps1"
$bin="$release/nekoclip.exe"
$pluginId='local.simon.nekoclip'
$name='nekoclip.exe'
$len=(Get-Item -LiteralPath $bin).Length
if($len -gt 5000000 -or $len -lt 4096){throw '待绑定程序大小异常'}
$hash=(Get-FileHash -LiteralPath $bin).Hash
$pin=($hash -split '(?<=\G.{2})' |Where-Object {$_}|ForEach-Object {"0x$_"}) -join ','
if($pin.Length -ne 159){throw '绑定摘要无效'}
@"
#pragma once
constexpr wchar_t pluginId[]=L"$pluginId";
constexpr wchar_t pluginName[]=L"$name";
constexpr std::array<BYTE,32> programSha={$pin};
constexpr DWORD programLength=$len;
"@ | Set-Content -LiteralPath "$work/pin.h" -Encoding utf8
if(!(Get-Command cl.exe -ErrorAction SilentlyContinue)){
    $vs=$env:NC_VSDEV
    if(!$vs -or !(Test-Path -LiteralPath $vs -PathType Leaf)){throw '请使用 x64 的 Developer PowerShell 终端，或将 NC_VSDEV 指向 Launch-VsDevShell.ps1'}
    & $vs -SkipAutomaticLocation -Arch amd64 -HostArch amd64 |Out-Null
}
Push-Location -LiteralPath $work
try{
    cl.exe /nologo /std:c++20 /utf-8 /W4 /WX /O1 /MT /EHsc /permissive- /guard:cf /GS "/I$work" /Fo:files.obj /Fe:files.exe "$PSScriptRoot/main.cpp" /link /INCREMENTAL:NO /SUBSYSTEM:WINDOWS /DYNAMICBASE /NXCOMPAT /GUARD:CF /HIGHENTROPYVA /CETCOMPAT /OPT:REF /OPT:ICF Ole32.lib Shell32.lib Userenv.lib Bcrypt.lib User32.lib Wtsapi32.lib Advapi32.lib Uuid.lib
    Assert-NekoExit
    if($BuildObjectTests){
        foreach($case in 'object_tests','embedded_tests'){
            $define=@(if($case -ceq 'embedded_tests'){'/DNC_EMBEDDED=1'})
            cl.exe /nologo /std:c++20 /utf-8 /W4 /WX /O1 /MT /EHsc /permissive- /guard:cf /GS "/I$work" @define "/Fo:$case.obj" "/Fe:$case.exe" "$PSScriptRoot/object_tests.cpp" /link /INCREMENTAL:NO /DYNAMICBASE /NXCOMPAT /GUARD:CF /HIGHENTROPYVA /CETCOMPAT Ole32.lib Shell32.lib Userenv.lib Bcrypt.lib User32.lib Advapi32.lib Uuid.lib
            Assert-NekoExit
        }
    }
    $exe=Get-Item -LiteralPath "$work/files.exe"
    if($exe.Length -gt 786432){throw '文件助手体积异常'}
    [pscustomobject]@{程序=$exe.FullName;字节=$exe.Length;摘要=(Get-FileHash -LiteralPath $exe.FullName).Hash;绑定=$hash}
}finally{Pop-Location}
