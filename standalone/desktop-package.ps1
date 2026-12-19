#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 从同一次 Cargo 构建收集独立版文件，未授权的资料和其它目录不会被打包。
[CmdletBinding()]
param([switch]$VerifyOnly)
. "$PSScriptRoot/../scripts/env.ps1"
$ErrorActionPreference='Stop'
$version=(Get-Content -LiteralPath "$PSScriptRoot/plugin.json" -Raw |ConvertFrom-Json).version
if($version -cne '0.9.4'){throw '请先同步发行版本'}
$dist=Join-Path $root 'dist'
$dir=Join-Path $dist "NekoClip-$version-Desktop"
$out="$dir-x64.zip"
. "$PSScriptRoot/release.ps1"
$original=Join-Path $release 'nekoclip-desktop.exe'
$inputFiles=[ordered]@{
    'NekoClipDesktop.exe'=$original
    '请先阅读.txt'="$PSScriptRoot/START.txt"
    'LICENSE'="$root/LICENSE"
    'NOTICE.txt'="$PSScriptRoot/NOTICE.txt"
    'LINKING-EXCEPTION.txt'="$root/LINKING-EXCEPTION.txt"
    'licenses/idevice.txt'="$root/licenses/device/idevice.txt"
    'licenses/dependencies.txt'="$root/licenses/DEVICE_DEPENDENCIES.txt"
}
$null=& "$root/scripts/ddi-assets.ps1"
foreach($name in @('BuildManifest.plist','Image.dmg.cryptex_info','Image.dmg.root_hash','Image.dmg.trustcache','Image.dmg','AppleIncRootCertificate.cer')){
    $inputFiles["ddi/$name"]=Join-Path $workspace ".private/ddi/$name"
}
if((Get-Item -LiteralPath $original -Force).Length -gt 5000000){throw '独立版 EXE 超过 5 MB'}
if(!$VerifyOnly){$null=[IO.Directory]::CreateDirectory($dist)}
function Assert-NekoFolder([string]$Place){
    $folder=Get-Item -LiteralPath $Place -Force
    if(!$folder.PSIsContainer -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw '输出目录异常'}
}
Assert-NekoFolder $dist
foreach($sub in @('','licenses','ddi')){
    $place=if($sub){Join-Path $dir $sub}else{$dir}
    if(!$VerifyOnly){$null=[IO.Directory]::CreateDirectory($place)}
    Assert-NekoFolder $place
    foreach($item in Get-ChildItem -LiteralPath $place -Force){
        $name=[IO.Path]::GetRelativePath($dir,$item.FullName).Replace('\','/')
        if(($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($item.PSIsContainer -and $name -notin @('licenses','ddi')) -or (!$item.PSIsContainer -and !$inputFiles.Contains($name))){throw '独立版文件夹不为空且含有未知文件，停止构建'}
    }
}
$hashes=[ordered]@{}
foreach($entry in $inputFiles.GetEnumerator()){
    $src=Get-Item -LiteralPath $entry.Value -Force
    if($src.PSIsContainer -or ($src.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "不可打包 $($entry.Key)"}
    $hashes[$entry.Key]=(Get-FileHash -LiteralPath $src.FullName).Hash
    $dest=Join-Path $dir $entry.Key
    if(!$VerifyOnly){
        $tmp=Join-Path $dist ([guid]::NewGuid().ToString('N')+'.pending')
        try{
            [IO.File]::Copy($src.FullName,$tmp,$false)
            if((Get-FileHash -LiteralPath $tmp).Hash -cne $hashes[$entry.Key]){throw '独立版复制校验失败'}
            [IO.File]::Move($tmp,$dest,$true)
        }finally{if(Test-Path -LiteralPath $tmp -PathType Leaf){Remove-Item -LiteralPath $tmp -Force}}
    }
    if((Get-FileHash -LiteralPath $dest).Hash -cne $hashes[$entry.Key]){throw "独立版目录校验失败 $($entry.Key)"}
}
function Test-NekoPortable([string]$Path){
    $pkg=[IO.Compression.ZipFile]::OpenRead($Path)
    try{
        if($pkg.Entries.Count -ne $inputFiles.Count){throw '压缩包存在未知条目'}
        foreach($name in $hashes.Keys){
            $entry=$pkg.GetEntry($name)
            if(!$entry -or $entry.FullName -cne $name){throw "缺少 $name"}
            $reader=$entry.Open()
            try{$sha=(Get-FileHash -InputStream $reader).Hash}finally{$reader.Dispose()}
            if($sha -cne $hashes[$name]){throw "压缩包校验失败 $name"}
        }
    }finally{$pkg.Dispose()}
}
if(!$VerifyOnly){
    $tmp=Join-Path $dist ([guid]::NewGuid().ToString('N')+'.pending')
    try{
        $zip=[IO.Compression.ZipFile]::Open($tmp,[IO.Compression.ZipArchiveMode]::Create)
        try{
            foreach($name in $inputFiles.Keys){
                $entry=$zip.CreateEntry($name,[IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime=[DateTimeOffset]::new(2026,12,19,0,0,0,[TimeSpan]::Zero)
                $reader=[IO.File]::OpenRead((Join-Path $dir $name))
                try{
                    $writer=$entry.Open()
                    try{$reader.CopyTo($writer)}finally{$writer.Dispose()}
                }finally{$reader.Dispose()}
            }
        }finally{$zip.Dispose()}
        Test-NekoPortable $tmp
        [IO.File]::Move($tmp,$out,$true)
        [IO.File]::WriteAllText("$out.sha256","$((Get-FileHash -LiteralPath $out).Hash)  $([IO.Path]::GetFileName($out))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
    }finally{if(Test-Path -LiteralPath $tmp -PathType Leaf){Remove-Item -LiteralPath $tmp -Force}}
}
Test-NekoPortable $out
$hash=(Get-FileHash -LiteralPath $out).Hash
if((Get-Content -LiteralPath "$out.sha256" -Raw).Trim() -cne "$hash  $([IO.Path]::GetFileName($out))"){throw '独立包摘要错误'}
[pscustomobject]@{独立版=$dir;包=$out;程序字节=(Get-Item -LiteralPath $original).Length;压缩字节=(Get-Item -LiteralPath $out).Length;逐项核验=$inputFiles.Count;程序摘要=$hashes['NekoClipDesktop.exe'];摘要=$hash}
