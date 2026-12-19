#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 签名格式的唯一编码器。仅操作参数给出的七个已核验成员，既不获取密钥也不访问网络。
[CmdletBinding()]
param([Parameter(Mandatory)]$Verified,[Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$PublicFile,[Security.Cryptography.ECDsa]$Issuer,[switch]$VerifyOnly)
$ErrorActionPreference='Stop'
$names=@('NekoClipDesktop.exe','请先阅读.txt','LICENSE','licenses/LINKING-EXCEPTION.txt',
    'NOTICE.txt','licenses/idevice.txt','licenses/dependencies.txt')
$dest=Join-Path ([IO.Path]::GetDirectoryName($verified.包)) "NekoClip-$version-Desktop-x64.nku"
$keyText=[IO.File]::ReadAllText("$PublicFile").Trim()
$key=[Convert]::FromBase64String($keyText)
if ($key.Length -ne 65 -or $key[0] -ne 4) { throw '发布公钥格式错误。' }
$public=[Security.Cryptography.ECParameters]::new()
$public.Curve=[Security.Cryptography.ECCurve+NamedCurves]::nistP256
$point=[Security.Cryptography.ECPoint]::new()
$point.X=[byte[]]$key[1..32]
$point.Y=[byte[]]$key[33..64]
$public.Q=$point
$sha=[Security.Cryptography.HashAlgorithmName]::SHA256
$format=[Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
$blob=[IO.MemoryStream]::new()
$header=[IO.MemoryStream]::new()
$writer=[IO.BinaryWriter]::new($header)
$verifier=[Security.Cryptography.ECDsa]::Create($public)
$bytesTotal=0
$entries=@()
try {
    $zip=[IO.Compression.ZLibStream]::new($blob,[IO.Compression.CompressionLevel]::Optimal,$true)
    try {
        foreach ($name in $names) {
            $path=Join-Path $verified.独立版 $name
            $data=[IO.File]::ReadAllBytes($path)
            if ($name -ceq $names[0] -and ![Text.Encoding]::ASCII.GetString($data).Contains($keyText)) {
                throw '目标程序没有内置当前公钥，拒绝发布。'
            }
            $bytesTotal+=$data.Length
            if (!$data.Length -or $bytesTotal -gt 32MB) {throw '独立版更新包成员长度异常。'}
            $zip.Write($data)
            $entries+=@{Length=$data.Length;Digest=[Security.Cryptography.SHA256]::HashData($data)}
        }
    } finally { $zip.Dispose() }
    $compressed=$blob.ToArray()
    $writer.Write([Text.Encoding]::ASCII.GetBytes("NekoClip/desktop/windows-x64/stable/1"+[char]10))
    foreach ($n in $version.Split('.')) { $writer.Write([uint32]$n) }
    $writer.Write([uint32]$compressed.Length)
    $writer.Write([Security.Cryptography.SHA256]::HashData($compressed))
    foreach ($file in $entries) {
        $writer.Write([uint32]$file.Length)
        $writer.Write([byte[]]$file.Digest)
    }
    $writer.Flush()
    $manifest=$header.ToArray()
    if ($manifest.Length+64+$compressed.Length -gt 32MB) {throw '更新包超过客户端上限。'}
    if (!$VerifyOnly) {
        if (!$Issuer) { throw '更新包签名需要独立的维护者密钥。' }
        $signature=$Issuer.SignData($manifest,$sha,$format)
        if (!$verifier.VerifyData($manifest,$signature,$sha,$format)) { throw '本机签名校验失败。' }
        $temp=$dest+'.'+[guid]::NewGuid().ToString('N')+'.partial'
        $stream=[IO.File]::Open($temp,[IO.FileMode]::CreateNew)
        try {
            $stream.Write($manifest)
            $stream.Write($signature)
            $stream.Write($compressed)
            $stream.Flush($true)
        } finally { $stream.Dispose() }
        [IO.File]::Move($temp,$dest,$true)
        [IO.File]::WriteAllText("$dest.sha256","$((Get-FileHash -LiteralPath $dest).Hash)  $([IO.Path]::GetFileName($dest))"+[Environment]::NewLine,[Text.Encoding]::ASCII)
    }
    $file=[IO.File]::OpenRead($dest)
    try {
        if ($file.Length -ne $manifest.Length+64+$compressed.Length) { throw '更新包长度不符。' }
        $check=[byte[]]::new($manifest.Length)
        $sig=[byte[]]::new(64)
        $file.ReadExactly($check,0,$check.Length)
        $file.ReadExactly($sig,0,64)
        if (!$verifier.VerifyData($check,$sig,$sha,$format) -or
            ![Linq.Enumerable]::SequenceEqual[byte]($manifest,$check) -or
            ![Linq.Enumerable]::SequenceEqual[byte]([Security.Cryptography.SHA256]::HashData($compressed),[Security.Cryptography.SHA256]::HashData($file))) {
            throw '签名或更新内容与当前桌面版不一致。'
        }
    } finally { $file.Dispose() }
    $sum=(Get-FileHash -LiteralPath $dest).Hash
    if ([IO.File]::ReadAllText("$dest.sha256").Trim() -cne "$sum  $([IO.Path]::GetFileName($dest))"){throw '更新包外部摘要不匹配。'}
    [pscustomobject]@{更新包=$dest;版本=$version;标签="v$version";字节=(Get-Item -LiteralPath $dest).Length;摘要=$sum;已签名=$true}
} finally {
    $verifier.Dispose()
    $writer.Dispose()
    $header.Dispose()
    $blob.Dispose()
}
