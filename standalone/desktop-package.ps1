#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 从同一次 Cargo 构建收集独立版文件，未授权的资料和其它目录不会被打包。
[CmdletBinding()]
param([switch]$VerifyOnly)
. "$PSScriptRoot/../scripts/env.ps1"
$ErrorActionPreference='Stop'
. "$PSScriptRoot/release.ps1"
$version=$desktopVersion
$dist=Join-Path $root 'dist'
$dir=Join-Path $dist "NekoClip-$version-Desktop-Auto"
$out=Join-Path $dist "NekoClip-$version-Desktop-x64.zip"
$original=Join-Path $release 'nekoclip-desktop.exe'
$inputFiles=[ordered]@{
    'NekoClipDesktop.exe'=$original
    '请先阅读.txt'="$PSScriptRoot/START.txt"
    'LICENSE'="$root/LICENSE"
    'licenses/LINKING-EXCEPTION.txt'="$root/LINKING-EXCEPTION.txt"
    'NOTICE.txt'="$PSScriptRoot/NOTICE.txt"
    'licenses/idevice.txt'="$root/licenses/device/idevice.txt"
    'licenses/dependencies.txt'="$root/licenses/DESKTOP_DEPENDENCIES.txt"
}
# 构建及复核时精确比对当前 Windows 目标的直接和传递依赖，防止遗漏新增编解码库。
$manifest=Join-Path $PSScriptRoot 'Cargo.toml'
$tree=cargo tree --manifest-path $manifest --locked --offline --target $triple --edges normal --prefix none --format '{p}'
Assert-NekoExit
$covered=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
foreach($line in [IO.File]::ReadLines($inputFiles['licenses/dependencies.txt'])){
    if($line -match '^([^ ]+) ([^ ]+) \| .+ \| https://crates\.io/crates/'){
        if(!$covered.Add("$($Matches[1]) $($Matches[2])")){throw '依赖声明有重复项'}
    }
}
$expected=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
foreach($pkg in $tree) {
    if($pkg -match '^nekoclip-standalone '){continue}
    if($pkg -notmatch '^([^ ]+) v([^ ]+)'){throw '依赖标识异常'}
    $null=$expected.Add("$($Matches[1]) $($Matches[2])")
}
if(!$expected.Count -or !$covered.SetEquals($expected)){throw '桌面版依赖声明过期，请按开发说明重新生成'}
if((Get-Item -LiteralPath $original -Force).Length -gt 5000000){throw '独立版 EXE 超过 5 MB'}
if(!$VerifyOnly){$null=[IO.Directory]::CreateDirectory($dist)}
function Assert-NekoFolder([string]$Place){
    $folder=Get-Item -LiteralPath $Place -Force
    if(!$folder.PSIsContainer -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw '输出目录异常'}
}
Assert-NekoFolder $dist
foreach($sub in @('','licenses')){
    $place=if($sub){Join-Path $dir $sub}else{$dir}
    if(!$VerifyOnly){$null=[IO.Directory]::CreateDirectory($place)}
    Assert-NekoFolder $place
    foreach($item in Get-ChildItem -LiteralPath $place -Force){
        $name=[IO.Path]::GetRelativePath($dir,$item.FullName).Replace('\','/')
        if(($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($item.PSIsContainer -and $name -notin @('licenses')) -or (!$item.PSIsContainer -and !$inputFiles.Contains($name))){throw '独立版文件夹不为空且含有未知文件，停止构建'}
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
