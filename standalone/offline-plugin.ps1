#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 对网络受限的插件，可在本人有权使用开发资源的电脑上生成额外的本机包。不会安装或上传。
[CmdletBinding(DefaultParameterSetName='Cache')]
param(
    [Parameter(Mandatory,ParameterSetName='Cache')][string]$Cache,
    [Parameter(Mandatory,ParameterSetName='Fetch')][switch]$Download
)
. "$PSScriptRoot/../scripts/env.ps1"
$ErrorActionPreference='Stop'
$null=& "$PSScriptRoot/package.ps1" -VerifyOnly
$version=(Get-Content -LiteralPath "$PSScriptRoot/plugin.json" -Raw | ConvertFrom-Json).version
$dist=Join-Path $root 'dist'
$ordinary=Join-Path $dist "NekoClip-$version.nekoplugin"
$target=Join-Path $dist "NekoClip-$version-LocalImages.nekoplugin"
$catalog=Get-Content -LiteralPath "$root/tests/Device/ddi/src/catalog.rs" -Raw
$build=[regex]::Match($catalog,'pub const BUILD: &str = "([0-9A-Z]+)"').Groups[1].Value
if(!$build){throw '无法核对映像构建号'}
function Assert-NekoImageDirectory([string]$Folder){
    $d=Get-Item -Force -LiteralPath $Folder
    if(!$d.PSIsContainer -or ($d.Attributes -band [System.IO.FileAttributes]::ReparsePoint)){throw '不能使用链接或文件代替缓存目录'}
}
if($Download){
    # 复用共享核心的显式联网验收，避免另写一个下载器或处理任何个人目录。
    $prev=$env:NC_ASSET_LAB
    try{
        $env:NC_ASSET_LAB=Join-Path $root 'target/NekoClip-asset-test'
        [void][IO.Directory]::CreateDirectory($env:NC_ASSET_LAB)
        Assert-NekoImageDirectory $env:NC_ASSET_LAB
        $Cache=Join-Path $env:NC_ASSET_LAB 'DeveloperImages'
        cargo test --offline --locked --manifest-path "$PSScriptRoot/Cargo.toml" --target-dir "$root/transport/target" --lib -- images::tests::live_pinned_assets --exact --ignored --test-threads=1 | Out-Host
        Assert-NekoExit
    }finally{$env:NC_ASSET_LAB=$prev}
}
Assert-NekoImageDirectory $Cache
$files=[ordered]@{}
foreach($mode in 'Cryptex','Personalized'){
    $prefix=if($mode -eq 'Cryptex'){'ddi'}else{'ddi-personalized'}
    $folder=Join-Path $Cache "$mode-$build"
    Assert-NekoImageDirectory $folder
    $part=[regex]::Match($catalog,('(?s)pub const '+$mode.ToUpperInvariant()+': \[Artifact; \d+\] = \[(.*?)\];')).Groups[1].Value
    $cert=[regex]::Match($catalog,'(?s)pub const ROOT: Artifact = Artifact \{(.*?)\};').Groups[1].Value
    $matchesInCatalog=[regex]::Matches(($part+$cert),'name:\s*"([A-Za-z._]+)",\s*size:\s*(\d+),\s*digest:\s*"([0-9A-F]+)"')
    $expect=if($mode -eq 'Cryptex'){6}else{4}
    if($matchesInCatalog.Count -ne $expect){throw "清单结构已变化 $mode"}
    foreach($match in $matchesInCatalog){
        $name=$match.Groups[1].Value
        if($name -cnotin @('BuildManifest.plist','Image.dmg','Image.dmg.root_hash','Image.dmg.cryptex_info','Image.dmg.trustcache','AppleIncRootCertificate.cer')){throw '未知的资源文件名'}
        $file=Get-Item -Force -LiteralPath (Join-Path $folder $name)
        if($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -ne [int]$match.Groups[2].Value){throw "文件大小或路径不符 $name"}
        $alg=if($name -ceq 'AppleIncRootCertificate.cer'){'SHA256'}else{'SHA384'}
        $pin=$match.Groups[3].Value
        if((Get-FileHash -LiteralPath $file.FullName -Algorithm $alg).Hash -cne $pin){throw "本机资源不匹配 $name"}
        $files.Add("$prefix/$name",@{Path=$file.FullName;Hash=$pin;Algorithm=$alg})
    }
}
$tmp=Join-Path $dist ('local-'+[guid]::NewGuid().ToString('N')+'.tmp')
try{
    [IO.File]::Copy($ordinary,$tmp,$false)
    $archive=[IO.Compression.ZipFile]::Open($tmp,[IO.Compression.ZipArchiveMode]::Update)
    try{
        $originalCount=$archive.Entries.Count
        foreach($entry in $files.GetEnumerator()){
            if($archive.GetEntry($entry.Key)){throw '程序包内已有同名资源'}
            $null=[IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive,$entry.Value.Path,$entry.Key,[IO.Compression.CompressionLevel]::Optimal)
        }
    }finally{$archive.Dispose()}
    $archive=[IO.Compression.ZipFile]::OpenRead($tmp)
    try{
        if($archive.Entries.Count -ne ($originalCount+$files.Count)){throw '本机包文件数量不符'}
        foreach($entry in $files.GetEnumerator()){
            $stream=$archive.GetEntry($entry.Key).Open()
            try{$actual=(Get-FileHash -InputStream $stream -Algorithm $entry.Value.Algorithm).Hash}finally{$stream.Dispose()}
            if($actual -cne $entry.Value.Hash){throw '写入后的资源不符'}
        }
    }finally{$archive.Dispose()}
    [IO.File]::Move($tmp,$target,$true)
    $hash=(Get-FileHash -LiteralPath $target).Hash
    [IO.File]::WriteAllText("$target.sha256","$hash  $([IO.Path]::GetFileName($target))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
    [pscustomobject]@{仅限本机=$target;映像文件数=$files.Count;包摘要=$hash;字节=(Get-Item -LiteralPath $target).Length}
}finally{if(Test-Path -LiteralPath $tmp -PathType Leaf){[IO.File]::Delete($tmp)}}
