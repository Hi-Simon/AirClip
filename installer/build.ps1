#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 独立公开安装器只包含自有程序、说明和许可。目标清单不包含 ddi 或手机配对。
[CmdletBinding()]
param([Parameter(Mandatory)][string]$MakeNSIS)
. "$PSScriptRoot/../scripts/env.ps1"
. "$PSScriptRoot/../standalone/release.ps1"
. "$PSScriptRoot/icon.ps1"
$ErrorActionPreference='Stop'
if(!$IsWindows -or ![Environment]::Is64BitProcess){throw '需要 Windows x64 与 PowerShell 7.4 或更新版本'}
$compiler=Get-Item -LiteralPath $MakeNSIS
if($compiler.Name -ine 'makensis.exe' -or $compiler.Directory.Name -ine 'Bin'){throw '请指定 NSIS 3.13 的 Bin\makensis.exe'}
$nsis=$compiler.Directory.Parent.FullName
$version=(Get-Content -Raw -LiteralPath "$root/standalone/plugin.json"|ConvertFrom-Json).version
if($version -cne '0.9.4'){throw '请先同步适用版本、开发资源和许可清单'}
$toolsVersion=& $compiler.FullName /VERSION
Assert-NekoExit
if($toolsVersion -notmatch '^v?3\.13$'){throw '本版使用 NSIS 3.13'}
$env:CARGO_NET_OFFLINE='true'
if(!$env:CARGO_BUILD_JOBS){$env:CARGO_BUILD_JOBS='4'}
& "$root/scripts/wifi-dependency.ps1"
Build-NekoClipRelease
$inputExe=Join-Path $release 'nekoclip-desktop.exe'
$dist=Join-Path $root 'dist'
$work=Join-Path $root 'target\setup-094'
$payload=Join-Path $work 'payload'
foreach($dir in $dist,$work,$payload,"$payload/app","$payload/licenses"){
    [void][IO.Directory]::CreateDirectory($dir)
    if((Get-Item -LiteralPath $dir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw '构建不使用目录链接'}
}
New-NekoClipIcon "$work\NekoClip.ico"
$notices=[IO.File]::ReadAllText((Join-Path $nsis 'COPYING'))
$zlibAt=$notices.IndexOf('BZIP2 LICENSE',[StringComparison]::Ordinal)
if($zlibAt -lt 900){throw 'NSIS 许可文本无效'}
[IO.File]::WriteAllText("$work/nsis.txt","NSIS 3.13   https://nsis.sourceforge.io/License"+[Environment]::NewLine+$notices.Substring(0,$zlibAt).TrimEnd()+[Environment]::NewLine)
$members=[ordered]@{
    'app\NekoClipDesktop.exe'=$inputExe
    'LICENSE'="$root/LICENSE"
    'LINKING-EXCEPTION.txt'="$root/LINKING-EXCEPTION.txt"
    'NOTICE.txt'="$root/standalone/NOTICE.txt"
    'START.txt'="$PSScriptRoot/START.txt"
    'licenses\idevice.txt'="$root/licenses/device/idevice.txt"
    'licenses\dependencies.txt'="$root/licenses/DEVICE_DEPENDENCIES.txt"
    'licenses\nsis.txt'="$work/nsis.txt"
}
$code=[Collections.Generic.List[string]]::new()
$code.Add('using System.Collections.Generic;')
$code.Add('[assembly:System.Reflection.AssemblyTitle("NekoClip 独立版")]')
$code.Add('[assembly:System.Reflection.AssemblyVersion("'+$version+'.2")]')
$code.Add('static class Product { internal const string Version="'+$version+'";')
$code.Add('internal static readonly Dictionary<string,string> Files=new Dictionary<string,string> {')
foreach($item in $members.GetEnumerator()){
    $file=Get-Item -LiteralPath $item.Value -Force
    if($file.PSIsContainer -or $file.Length -gt 5MB -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "不打包 $($item.Key)"}
    $dest=Join-Path $payload $item.Key
    if((Test-Path -LiteralPath $dest) -and ((Get-Item -LiteralPath $dest -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw '构建不使用文件链接'}
    [IO.File]::Copy($file.FullName,$dest,$true)
    $hash=(Get-FileHash -LiteralPath $file.FullName).Hash
    if((Get-FileHash -LiteralPath $dest).Hash -cne $hash){throw '构建文件不一致'}
    $code.Add('{ @"'+$item.Key+'","'+$hash+'" },')
}
$code.Add('}; internal static readonly ResourceFile[] Resources={')
# 从同一份本地校验规则生成固定摘要，不读取或打包 Apple 的资源文件。
$pins=[IO.File]::ReadAllText("$root/scripts/ddi-assets.ps1")
$found=[regex]::Matches($pins,"'([A-Za-z._]+)'=@\((\d+),'([A-F0-9]{96})','([a-f0-9]{40})'")
$cert=[regex]::Match($pins,"rootHash='([A-F0-9]{64})'")
if($found.Count -ne 5 -or !$cert.Success){throw '匹配规则不完整'}
foreach($m in $found){
    $code.Add('new ResourceFile("'+$m.Groups[1].Value+'",'+$m.Groups[2].Value+',"'+$m.Groups[3].Value+'","'+$m.Groups[4].Value+'"),')
}
$code.Add('new ResourceFile("AppleIncRootCertificate.cer",1215,"'+$cert.Groups[1].Value+'","") }; }')
[IO.File]::WriteAllLines("$work\Product.cs",$code,[Text.UTF8Encoding]::new($true))
$csc="$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /target:winexe /platform:x64 /warnaserror+ /optimize+ /codepage:65001 /reference:System.Windows.Forms.dll /reference:System.IO.Compression.dll /reference:System.Drawing.dll /reference:Microsoft.CSharp.dll "/win32icon:$work\NekoClip.ico" "/win32manifest:$PSScriptRoot\app.manifest" "/out:$payload\NekoClip.exe" "$PSScriptRoot\Launcher.cs" "$PSScriptRoot\Restore.cs" "$PSScriptRoot\Download.cs" "$PSScriptRoot\Assistant.cs" "$work\Product.cs"
Assert-NekoExit
$file=Join-Path $dist "NekoClip-$version-desktop.2-Setup-x64.exe"
& $compiler.FullName /NOCONFIG /INPUTCHARSET UTF8 /V2 "/DVERSION=$version" "/DOUTFILE=$file" "/DWORK=$work" "$PSScriptRoot\Setup.nsi"
Assert-NekoExit
$hash=(Get-FileHash -LiteralPath $file).Hash
[IO.File]::WriteAllText("$file.sha256","$hash  $([IO.Path]::GetFileName($file))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
[pscustomobject]@{安装包=$file;字节=(Get-Item -LiteralPath $file).Length;摘要=$hash;独立程序字节=(Get-Item -LiteralPath $inputExe).Length}
