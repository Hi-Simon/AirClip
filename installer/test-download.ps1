#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 临时生成与实际映像无关的测试数据，不访问网络或设备。
[CmdletBinding()]
param()
. "$PSScriptRoot/../scripts/env.ps1"
$build=Join-Path $root 'target\setup-download-tests'
$id=[Guid]::NewGuid().ToString('N')
$lab=Join-Path $build $id
foreach($dir in @((Join-Path $root 'target'),$build,$lab)){
    [void][IO.Directory]::CreateDirectory($dir)
    if((Get-Item -LiteralPath $dir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw '测试目录异常'}
}
if(@(Get-ChildItem -LiteralPath $lab -Force).Count){throw '测试需要空目录'}
$csc="$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
$program=Join-Path $lab 'ResourceTests.exe'
& $csc /nologo /target:exe /main:ResourceTests /define:DOWNLOAD_TESTS /platform:x64 /warnaserror+ /optimize+ /codepage:65001 /reference:System.Windows.Forms.dll /reference:System.IO.Compression.dll /reference:System.Drawing.dll /reference:Microsoft.CSharp.dll "/out:$program" "$PSScriptRoot\Launcher.cs" "$PSScriptRoot\Restore.cs" "$PSScriptRoot\Download.cs" "$PSScriptRoot\Assistant.cs" "$PSScriptRoot\DownloadTests.cs"
Assert-NekoExit
$count=& $program
Assert-NekoExit
if([int]$count -lt 60){throw '资源测试不完整'}
[IO.File]::Delete($program)
[IO.Directory]::Delete($lab,$false)
[pscustomobject]@{资源准备断言=[int]$count;测试数据='仅合成字节';访问网络=$false;启动同步=$false}
