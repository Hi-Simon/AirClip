#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 仅维护者运行。只把未加密的公钥放到源码目录，不在项目或可分发包内创建私钥。
[CmdletBinding()]
param([switch]$Initialize)
$ErrorActionPreference='Stop'
$public=[IO.Path]::Combine($PSScriptRoot,'publisher.pub')
$store=[IO.Path]::Combine([Environment]::GetFolderPath('LocalApplicationData'),'NekoClip','ReleaseSigning')
$secret=[IO.Path]::Combine($store,'desktop-v1.p8.dpapi')
$entropy=[Text.Encoding]::ASCII.GetBytes('NekoClip/Desktop/ReleasePublisher/v1')
$userOnly=[Security.Cryptography.DataProtectionScope]::CurrentUser
if ($Initialize) {
    if ([IO.File]::Exists($public) -or [IO.File]::Exists($secret)) { throw '发布身份已经存在，拒绝覆盖。' }
    foreach ($dir in ([IO.Path]::GetDirectoryName($store),$store)) {
        $info=[IO.Directory]::CreateDirectory($dir)
        if ($info.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw '发布目录不得是链接。' }
    }
}
if (([IO.File]::GetAttributes($store) -band [IO.FileAttributes]::ReparsePoint)) { throw '请检查当前用户的发布目录。' }
$signer=[Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
$raw=$null
try {
    if ($Initialize) {
        $raw=$signer.ExportPkcs8PrivateKey()
        $blob=[Security.Cryptography.ProtectedData]::Protect($raw,$entropy,$userOnly)
        $file=[IO.File]::Open($secret,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
        try { $file.Write($blob); $file.Flush($true) } finally { $file.Dispose() }
    } else {
        $info=Get-Item -LiteralPath $secret -Force
        if ($info.Length -gt 8192 -or ($info.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw '本地签名身份文件异常。' }
        $raw=[Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($secret),$entropy,$userOnly)
        $used=0
        $signer.ImportPkcs8PrivateKey($raw,[ref]$used)
        if ($used -ne $raw.Length) { throw '本地签名身份格式错误。' }
    }
    $point=$signer.ExportParameters($false).Q
    $key=[Convert]::ToBase64String([byte[]](@(4)+$point.X+$point.Y))
    if ($Initialize) {
        $pub=[IO.File]::Open($public,[IO.FileMode]::CreateNew)
        try { $pub.Write([Text.Encoding]::ASCII.GetBytes($key+[Environment]::NewLine)); $pub.Flush($true) } finally { $pub.Dispose() }
    }
    if ([IO.File]::ReadAllText($public).Trim() -cne $key) { throw '发布身份与源码内的公钥不匹配。' }
    if ($Initialize) { $signer.Dispose(); Write-Output '已生成独立版公钥，私钥由当前 Windows 用户的 DPAPI 保护。' }
    else { return $signer }
} catch {
    $signer.Dispose()
    throw
} finally {
    if ($raw) { [Array]::Clear($raw,0,$raw.Length) }
}
