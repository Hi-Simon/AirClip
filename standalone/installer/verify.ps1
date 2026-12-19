#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 运行实际安装器的免注册模式。仅操作新建的项目测试目录，不运行 AirClip 本身。
[CmdletBinding()]
param()
$ErrorActionPreference='Stop'
. "$PSScriptRoot/../../scripts/env.ps1"
$release=& "$PSScriptRoot/build.ps1" -VerifyOnly
$base=[IO.Path]::GetFullPath((Join-Path $root 'target'))
if(!(Test-Path -LiteralPath $base -PathType Container) -or ((Get-Item -LiteralPath $base -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw '隔离目录不可用'}
$lab=[IO.Path]::GetFullPath((Join-Path $base ('airclip-setup-'+[guid]::NewGuid().ToString('N'))))
$dest=[IO.Path]::GetFullPath((Join-Path $lab '中文 空格'))
$reg='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\AirClip'
$link=Join-Path ([Environment]::GetFolderPath('Programs')) 'AirClip 独立版.lnk'
function Get-AirClipRegistration {
    $shortcut=if(Test-Path -LiteralPath $link -PathType Leaf){(Get-FileHash -LiteralPath $link).Hash}else{'无'}
    $values=if(Test-Path -LiteralPath $reg){
        Get-ItemProperty -LiteralPath $reg | Select-Object DisplayName,DisplayVersion,InstallLocation,DisplayIcon,UninstallString,EstimatedSize
    }
    $login=(Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name AirClip -ErrorAction SilentlyContinue).AirClip
    ConvertTo-Json -InputObject @($shortcut,$values,$login) -Compress
}
# 只检查是否改变，不输出当前用户的路径或启动参数。
$initial=Get-AirClipRegistration
function Assert-IsolatedDesktop {
    if((Get-AirClipRegistration) -cne $initial){throw '免注册测试更改了系统中的安装记录、快捷方式或登录项，已停止。'}
}
function Start-PackageCheck([string]$File,[string]$Arguments){
    $p=Start-Process -FilePath $File -ArgumentList $Arguments -WorkingDirectory $lab -PassThru -WindowStyle Hidden
    try{
        if(!$p.WaitForExit(45000)){throw '安装程序未按期结束'}
        return $p.ExitCode
    }finally{$p.Dispose()}
}
Assert-IsolatedDesktop
if((Test-Path -LiteralPath $lab) -or [IO.Path]::GetDirectoryName($lab) -cne $base){throw '目录冲突'}
$null=New-Item -Path $lab -ItemType Directory
try{
    $code=Start-PackageCheck $release.安装包 "/S /PORTABLE /D=$dest"
    if($code -ne 0){throw "安装验证失败 $code"}
    Assert-IsolatedDesktop
    $files=@(Get-ChildItem -LiteralPath $release.独立版 -Recurse -File)
    $items=@(Get-ChildItem -LiteralPath $dest -Recurse -File -Force)
    if($items.Count -ne ($files.Count+2) -or !(Test-Path -LiteralPath "$dest/Uninstall.exe") -or !(Test-Path -LiteralPath "$dest/AirClip.install")){throw '安装器清单不符'}
    foreach($file in $files){
        $name=[IO.Path]::GetRelativePath($release.独立版,$file.FullName)
        if((Get-FileHash -LiteralPath (Join-Path $dest $name)).Hash -cne (Get-FileHash -LiteralPath $file.FullName).Hash){throw "安装后摘要不一致 $name"}
    }
    $upd=Join-Path $dest '.airclip-update'
    $null=New-Item -Path $upd -ItemType Directory
    [IO.File]::WriteAllText("$upd/owner.ini","[AirClip]"+[Environment]::NewLine+'Update=Desktop-v1'+[Environment]::NewLine)
    foreach($name in 'apply.exe','download.part','ready.nku','failed.version','failed.nc-tmp','new-0','new-6'){
        [IO.File]::WriteAllText((Join-Path $upd $name),'模拟临时文件')
    }
    $keep=Join-Path $dest '用户保留.txt'
    [IO.File]::WriteAllText($keep,'未加入安装清单')
    $code=Start-PackageCheck $release.安装包 "/S /PORTABLE /D=$dest"
    if($code -eq 0){throw '应拒绝写入非空目录'}
    $outside=Join-Path $lab 'test-uninstall.exe'
    Copy-Item -LiteralPath "$dest/Uninstall.exe" -Destination $outside
    $code=Start-PackageCheck $outside "/S _?=$lab"
    if($code -eq 0){throw '卸载器应拒绝无标记目录'}
    $code=Start-PackageCheck $outside "/S _?=$dest"
    if($code -ne 0){throw "卸载失败 $code"}
    $left=@(Get-ChildItem -LiteralPath $dest -Force)
    if($left.Count -ne 1 -or $left[0].FullName -cne $keep -or [IO.File]::ReadAllText($keep) -cne '未加入安装清单'){throw '卸载范围异常'}
    Assert-IsolatedDesktop
    [pscustomobject]@{程序=$release.摘要;安装清单一致=$files.Count;中文空格路径=$true;拒绝非空目录=$true;拒绝无标记卸载=$true;保留外来文件=$true;原安装记录与登录项未变=$true;启动同步=$false}
}finally{
    if((Test-Path -LiteralPath $lab) -and [IO.Path]::GetDirectoryName($lab) -ceq $base -and [IO.Path]::GetFileName($lab) -cmatch '^airclip-setup-[a-f0-9]{32}$'){
        $check=@(Get-Item -LiteralPath $lab -Force)+@(Get-ChildItem -LiteralPath $lab -Force -Recurse)
        if($check|Where-Object {($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($_.FullName -cne $lab -and !$_.FullName.StartsWith("$lab\",[StringComparison]::OrdinalIgnoreCase))}){throw '测试目录被替换，停止清理'}
        Remove-Item -LiteralPath $lab -Force -Recurse
    }
}
