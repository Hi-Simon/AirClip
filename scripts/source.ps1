#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 公开发布时随 Windows x64 安装器提供完整的本项目代码、构建脚本及锁定的依赖源码包。
[CmdletBinding()]
param()
. "$PSScriptRoot/../scripts/env.ps1"
$dist=Join-Path $root 'dist'
[void][IO.Directory]::CreateDirectory($dist)
$env:CARGO_NET_OFFLINE='true'
& "$root/scripts/wifi-dependency.ps1"
if(@(git -C $root status --porcelain --untracked-files=normal).Count){throw '请先核对并提交全部源码变更'}
Assert-NekoExit
$commit=git -C $root rev-parse HEAD
Assert-NekoExit
$tree=git -C $root -c core.quotepath=false ls-tree -r --name-only HEAD
Assert-NekoExit
if(@($tree|Where-Object {$_ -match '(?i)(?:\.(?:exe|dll|cer|dmg|plist|pfx|p12|dpapi|v1|v2|pending|key|zip|nekoplugin|p8|pem|snk|nku|crate|log|csv|sqlite|db|pdb)$|(?:^|/)(?:target|dist|\.private|\.tools|\.git|Downloads|reports|Recovery|ReleaseSigning|\.airclip-update|\.nekoclip-update)/)'}).Count){throw 'Git 跟踪文件可能含有私人或编译产物'}
$manifest=Join-Path $root 'standalone/Cargo.toml'
$lock=[IO.File]::ReadAllText((Join-Path $root 'standalone/Cargo.lock')).Replace([string][char]13,'')
$hashes=@{}
$pattern='(?m)^name = "([^"]+)"\nversion = "([^"]+)"\nsource = "registry\+https://github.com/rust-lang/crates.io-index"\nchecksum = "([a-f0-9]{64})"'
foreach($match in [regex]::Matches($lock,$pattern)){
    $hashes.Add(("$($match.Groups[1].Value)-$($match.Groups[2].Value).crate"),$match.Groups[3].Value.ToUpperInvariant())
}
$metadata=cargo metadata --manifest-path $manifest --offline --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json -Depth 100
Assert-NekoExit
$bundles=[ordered]@{}
$sha='F5D7799C8497CEF60DDFD38F7D92E267B9FA5D0B18E7691D31041453007400CA'
$fixed=Join-Path $tools 'idevice-0.1.68.crate'
if(!(Test-Path -LiteralPath $fixed)){
    $fixed=Get-ChildItem -Path "$env:CARGO_HOME/registry/cache/index.crates.io-*/idevice-0.1.68.crate" -File | Select-Object -First 1 -ExpandProperty FullName
}
$bundles.Add('idevice-0.1.68.crate',@($fixed,$sha))
foreach($entry in $metadata.packages|Sort-Object name,version){
    if($entry.name -in 'idevice','nekoclip-standalone'){continue}
    if($entry.source -cne 'registry+https://github.com/rust-lang/crates.io-index'){throw '发现额外的非注册表依赖'}
    $label="$($entry.name)-$($entry.version).crate"
    $expected=$hashes[$label]
    if(!$expected){throw "缺少校验值 $label"}
    $match=Get-ChildItem -Path "$env:CARGO_HOME/registry/cache/index.crates.io-*/$label" -File | Where-Object {(Get-FileHash -LiteralPath $_.FullName).Hash -ceq $expected} | Select-Object -First 1
    if(!$match){throw "找不到匹配的依赖源码 $label"}
    $bundles.Add($label,@($match.FullName,$expected))
}
if($bundles.Count -ne 159){throw '依赖树发生变化，先重新核对许可与对应源码范围'}
. "$root/standalone/release.ps1"
$file=Join-Path $dist "AirClip-$desktopVersion-Desktop-source.zip"
$temp=Join-Path $dist ([Guid]::NewGuid().ToString('N')+'.tmp')
try{
    git -C $root archive --format=zip '--prefix=AirClip/' "--output=$temp" $commit
    Assert-NekoExit
    $zip=[IO.Compression.ZipFile]::Open($temp,[IO.Compression.ZipArchiveMode]::Update)
    try{
        $list=[Collections.Generic.List[string]]::new()
        foreach($member in $bundles.GetEnumerator()){
            $name=$member.Key
            $path=$member.Value[0]
            if((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw '依赖源码必须为常规文件'}
            $hash=$member.Value[1]
            if((Get-FileHash -LiteralPath $path).Hash -cne $hash){throw "依赖内容变化 $name"}
            $entry=$zip.CreateEntry("AirClip/third-party/$name",[IO.Compression.CompressionLevel]::NoCompression)
            $entry.LastWriteTime=[DateTimeOffset]::new(2026,12,19,0,0,0,[TimeSpan]::Zero)
            $inputFile=[IO.File]::OpenRead($path)
            try{
                $output=$entry.Open()
                try{$inputFile.CopyTo($output)}finally{$output.Dispose()}
            }finally{$inputFile.Dispose()}
            $list.Add("$hash  $name")
        }
        $reader=$zip.CreateEntry('AirClip/third-party/SHA256SUMS.txt')
        $writer=[IO.StreamWriter]::new($reader.Open(),[Text.UTF8Encoding]::new($false))
        try{$writer.WriteLine(($list -join [Environment]::NewLine))}finally{$writer.Dispose()}
    }finally{$zip.Dispose()}
    $zip=[IO.Compression.ZipFile]::OpenRead($temp)
    try{
        foreach($key in $bundles.Keys){
            $stream=$zip.GetEntry("AirClip/third-party/$key").Open()
            try{if((Get-FileHash -InputStream $stream).Hash -cne $bundles[$key][1]){throw "依赖回读失败 $key"}}finally{$stream.Dispose()}
        }
        if(!$zip.GetEntry('AirClip/standalone/src/desktop_main.rs') -or !$zip.GetEntry('AirClip/standalone/installer/desktop.nsi') -or !$zip.GetEntry('AirClip/standalone/update/publisher.pub') -or !$zip.GetEntry('AirClip/LINKING-EXCEPTION.txt')){throw '归档缺少关键文件'}
    }finally{$zip.Dispose()}
    [IO.File]::Move($temp,$file,$true)
    $digest=(Get-FileHash -LiteralPath $file).Hash
    [IO.File]::WriteAllText("$file.sha256","$digest  $([IO.Path]::GetFileName($file))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
    [pscustomobject]@{提交=$commit;第三方源码=$bundles.Count;摘要=$digest;字节=(Get-Item -LiteralPath $file).Length}
}finally{ if(Test-Path -LiteralPath $temp -PathType Leaf){Remove-Item -LiteralPath $temp -Force} }
