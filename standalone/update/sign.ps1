#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 只对已核对的独立版发布目录签名。验证模式不读取任何本地私钥。
[CmdletBinding()]
param([switch]$VerifyOnly)
$ErrorActionPreference='Stop'
$standalone=[IO.Path]::GetDirectoryName($PSScriptRoot)
$verified=& "$standalone/desktop-package.ps1" -VerifyOnly
$root=Split-Path $standalone -Parent
. "$standalone/release.ps1"
$version=$desktopVersion
$issuer=$null
try {
    if (!$VerifyOnly) { $issuer=& "$PSScriptRoot/issuer.ps1" }
    & "$PSScriptRoot/bundle.ps1" -Verified $verified -Version $version -PublicFile "$PSScriptRoot/publisher.pub" -Issuer $issuer -VerifyOnly:$VerifyOnly
} finally {
    if ($issuer) { $issuer.Dispose() }
}
