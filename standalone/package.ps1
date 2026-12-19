#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 私人包只在本机生成。固定清单，不打包工作目录、个人身份、测试数据或第三方应用。
[CmdletBinding()]
param([switch]$VerifyOnly)
. "$PSScriptRoot/../scripts/env.ps1"
$env:CARGO_TARGET_DIR=Join-Path $root 'transport/target'
$env:CARGO_NET_OFFLINE='true'
$env:CARGO_BUILD_JOBS=4
$mf=Join-Path $PSScriptRoot 'Cargo.toml'
$plugin=Get-Content -LiteralPath "$PSScriptRoot/plugin.json" -Raw|ConvertFrom-Json
if($plugin.id -cne 'local.simon.nekoclip' -or $plugin.api -ne 3 -or $plugin.version -cne '0.9.4' -or $plugin.entry.program -cne 'nekoclip.exe' -or $plugin.settings.Count -ne 2 -or $plugin.settings[1].key -cne 'sync_files' -or $plugin.settings[1].default -ne $false -or $plugin.settings[0].key -cne 'paired_content' -or $plugin.settings[0].default -ne $false -or ($plugin.firewall -join ',') -cne 'tcp:51746,udp:5353' -or ($plugin.permissions -join ',') -cne 'lan,internet,network-events,clipboard-read,clipboard,ui-bar'){throw '清单边界发生变化'}
& "$root/scripts/wifi-dependency.ps1"
& "$root/scripts/ddi-assets.ps1"
$assets=Join-Path $workspace '.private/ddi'
$dist=Join-Path $root 'dist'
$out=Join-Path $dist 'NekoClip-0.9.4.nekoplugin'
$helperOut=Join-Path $dist 'NekoClipFiles-0.9.4.exe'
. "$PSScriptRoot/release.ps1"
$exe=Join-Path $release 'nekoclip.exe'
if(!$VerifyOnly){
    Build-NekoClipRelease
    & "$PSScriptRoot/helper/build.ps1"
}
if((Get-Item -LiteralPath $exe).Length -gt 5000000){throw '插件 EXE 超过 5 MB，需先检查体积'}
$licenses=Get-Content -LiteralPath "$root/licenses/DEVICE_DEPENDENCIES.txt"
$tree=@(cargo tree --manifest-path $mf --locked --offline --target x86_64-pc-windows-msvc --edges normal --prefix none --format '{p}' |Sort-Object -Unique)
Assert-NekoExit
$covered=[Collections.Generic.HashSet[string]]::new()
foreach($line in $licenses){
    if($line -match '^(\S+) (\S+) \| '){[void]$covered.Add("$($Matches[1]) $($Matches[2])")}
}
foreach($line in $tree){
    if($line -notmatch '^(\S+) v(\S+)'){throw '依赖格式未知'}
    $label="$($Matches[1]) $($Matches[2])"
    if($label -notlike 'nekoclip-standalone *' -and !$covered.Contains($label)){throw "依赖声明缺少 $label"}
}
$include=[ordered]@{
    'plugin.json'="$PSScriptRoot/plugin.json"
    'nekoclip.exe'=$exe
    'LICENSE'="$root/LICENSE"
    'NOTICE.txt'="$PSScriptRoot/NOTICE.txt"
    'LINKING-EXCEPTION.txt'="$root/LINKING-EXCEPTION.txt"
    'licenses/idevice.txt'="$root/licenses/device/idevice.txt"
    'licenses/dependencies.txt'="$root/licenses/DEVICE_DEPENDENCIES.txt"
}
foreach($name in @('BuildManifest.plist','Image.dmg.cryptex_info','Image.dmg.root_hash','Image.dmg.trustcache','Image.dmg','AppleIncRootCertificate.cer')){
    $include["ddi/$name"]=Join-Path $assets $name
}
function Test-NekoClipPackage([string]$Archive) {
    $zip=[IO.Compression.ZipFile]::OpenRead($Archive)
    try{
        if($zip.Entries.Count -ne $include.Count){throw '包内出现遗漏或非清单条目'}
        foreach($name in $include.Keys){
            $entry=$zip.GetEntry($name)
            if(!$entry -or $entry.FullName -cne $name){throw "包内缺少 $name"}
            $stream=$entry.Open()
            try{$hash=(Get-FileHash -InputStream $stream -Algorithm SHA256).Hash}finally{$stream.Dispose()}
            if($hash -cne (Get-FileHash -LiteralPath $include[$name]).Hash){throw "$name 摘要不一致"}
        }
    }finally{$zip.Dispose()}
}
if(!$VerifyOnly){
    $null=[IO.Directory]::CreateDirectory($dist)
    $helperBuild=Join-Path $root 'target/files-094/files.exe'
    $pending=Join-Path $dist ("files-"+[guid]::NewGuid().ToString('N')+'.tmp')
    try{
        [IO.File]::Copy($helperBuild,$pending,$false)
        if((Get-FileHash -LiteralPath $pending).Hash -cne (Get-FileHash -LiteralPath $helperBuild).Hash){throw '助手复制不完整'}
        [IO.File]::Move($pending,$helperOut,$true)
        [IO.File]::WriteAllText("$helperOut.sha256","$((Get-FileHash -LiteralPath $helperOut).Hash)  $([IO.Path]::GetFileName($helperOut))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
    }finally{if(Test-Path -LiteralPath $pending -PathType Leaf){Remove-Item -LiteralPath $pending -Force}}
    $tmp=Join-Path $dist ('nekoclip-'+[guid]::NewGuid().ToString('N')+'.tmp')
    try{
        $zip=[IO.Compression.ZipFile]::Open($tmp,[IO.Compression.ZipArchiveMode]::Create)
        try{
            foreach($name in $include.Keys){
                $file=Get-Item -LiteralPath $include[$name] -Force
                if($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "无效条目 $name"}
                $entry=$zip.CreateEntry($name,[IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime=[DateTimeOffset]::new(2026,12,19,0,0,0,[TimeSpan]::Zero)
                $source=$file.OpenRead()
                try{
                    $destination=$entry.Open()
                    try{$source.CopyTo($destination)}finally{$destination.Dispose()}
                }finally{$source.Dispose()}
            }
        }finally{$zip.Dispose()}
        Test-NekoClipPackage $tmp
        [IO.File]::Move($tmp,$out,$true)
        [IO.File]::WriteAllText("$out.sha256","$((Get-FileHash -LiteralPath $out).Hash)  $([IO.Path]::GetFileName($out))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
    }finally{if(Test-Path -LiteralPath $tmp -PathType Leaf){Remove-Item -LiteralPath $tmp -Force}}
}
Test-NekoClipPackage $out
$expected=(Get-Content -LiteralPath "$out.sha256" -Raw).Trim()
$sha=(Get-FileHash -LiteralPath $out).Hash
if($expected -cne "$sha  $([IO.Path]::GetFileName($out))"){throw '安装包 SHA256 不符'}
$helperSha=(Get-FileHash -LiteralPath $helperOut).Hash
if((Get-Content -LiteralPath "$helperOut.sha256" -Raw).Trim() -cne "$helperSha  $([IO.Path]::GetFileName($helperOut))"){throw '文件助手 SHA256 不符'}
# 辅助程序只接受同一构建的插件。核对嵌入的 32 字节二进制摘要。
$pin=[Convert]::ToHexString([IO.File]::ReadAllBytes($helperOut))
if(!$pin.Contains((Get-FileHash -LiteralPath $exe).Hash)){throw '文件助手与插件不匹配'}
[pscustomobject]@{文件助手=$helperOut;助手字节=(Get-Item -LiteralPath $helperOut).Length;助手摘要=$helperSha;安装包=$out;压缩字节=(Get-Item -LiteralPath $out).Length;程序字节=(Get-Item -LiteralPath $exe).Length;逐项核对=$include.Count;摘要=$sha}

& "$PSScriptRoot/desktop-package.ps1" -VerifyOnly:$VerifyOnly
