#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 仅将已逐文件核验的独立版封装为当前用户的安装程序。
[CmdletBinding()]
param([switch]$VerifyOnly,[string]$MakeNSIS)
. "$PSScriptRoot/../../scripts/env.ps1"
$ErrorActionPreference='Stop'
$desktop=& "$PSScriptRoot/../desktop-package.ps1" -VerifyOnly
$dist=Join-Path $root 'dist'
. "$PSScriptRoot/../release.ps1"
$out=Join-Path $dist "AirClip-$desktopVersion-Desktop-Setup-x64.exe"
$scriptPath=Join-Path $PSScriptRoot 'desktop.nsi'
$scriptHash=(Get-FileHash -LiteralPath $scriptPath).Hash
$iconPath=Join-Path $buildRoot 'art/AirClip.ico'
$iconHash=(Get-FileHash -LiteralPath $iconPath).Hash
$pin='65343C225EC88393CC4453B0963CAF63F763F42F48CB55736D51893FF2E29D4A'
if(!$VerifyOnly){
    if(!$MakeNSIS){
        $MakeNSIS=$env:AIRCLIP_NSIS
        if(!$MakeNSIS){$MakeNSIS=$env:NEKOCLIP_NSIS}
        if(!$MakeNSIS){
            $MakeNSIS=(Get-Command 'makensis.exe' -CommandType Application -ErrorAction Stop|Select-Object -First 1).Source
        }
    }
    if((Get-FileHash -LiteralPath $MakeNSIS).Hash -cne $pin){throw '需要已核对的 NSIS 3.13 官方发行版 Bin\makensis.exe'}
    $bytes=(Get-ChildItem -LiteralPath $desktop.独立版 -File -Recurse | Measure-Object -Property Length -Sum).Sum
    $kb=[Math]::Ceiling($bytes/1KB)+160
    $tmp=Join-Path $dist ('setup-'+[Guid]::NewGuid().ToString('N')+'.exe')
    try{
        & $MakeNSIS '/INPUTCHARSET' 'UTF8' '/V2' '/WX' "/DVERSION=$desktopVersion" "/DAPP_ICON=$iconPath" "/DSRC=$($desktop.独立版)" "/DDEST=$tmp" "/DSIZEKB=$kb" $scriptPath | Out-Host
        Assert-NekoExit
        if(!(Test-Path -LiteralPath $tmp -PathType Leaf)){throw '没有输出安装包'}
        $sum=(Get-FileHash -LiteralPath $tmp).Hash
        [IO.File]::Move($tmp,$out,$true)
        [IO.File]::WriteAllText("$out.sha256","$sum  $([IO.Path]::GetFileName($out))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
        [ordered]@{version=$desktopVersion;compiler=$pin;script=$scriptHash;icon=$iconHash;portable=$desktop.摘要;exe=$sum} |
            ConvertTo-Json |Set-Content -LiteralPath "$out.inputs.json" -Encoding utf8NoBOM
    }finally{
        if(Test-Path -LiteralPath $tmp -PathType Leaf){Remove-Item -LiteralPath $tmp -Force}
    }
}
$meta=Get-Content -LiteralPath "$out.inputs.json" -Raw|ConvertFrom-Json
$sum=(Get-FileHash -LiteralPath $out).Hash
if($meta.version -cne $desktopVersion -or $meta.compiler -cne $pin -or $meta.script -cne $scriptHash -or $meta.icon -cne $iconHash -or $meta.portable -cne $desktop.摘要 -or
   $meta.exe -cne $sum -or (Get-Content -LiteralPath "$out.sha256" -Raw).Trim() -cne "$sum  $([IO.Path]::GetFileName($out))"){throw '安装包或构建输入已变化'}
[pscustomobject]@{安装包=$out;字节=(Get-Item -LiteralPath $out).Length;独立版=$desktop.独立版;绑定压缩包=$desktop.摘要;摘要=$sum}
