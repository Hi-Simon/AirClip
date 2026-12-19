#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 本地校验，不下载、不安装、不连接设备。
[CmdletBinding()]
param()
. "$PSScriptRoot/env.ps1"
$folder=Join-Path $root '.private/ddi'
$files=[ordered]@{
    'BuildManifest.plist'=@(804097,'565DF5C2308871121C634151194C626C13C148EE0D6B2F83795386EAABC3C8EFB1079E5ED636470A6FA70E605C293F18','8a1bdfb94677db0a935749c1daa57ffa0bd4b569')
    'Image.dmg.cryptex_info'=@(428,'852A4CF24B6D4B4BF942C31DA88BCA938F6E5F8B4F661096B80B4411944FA53485F3B2A1CE0F160348BBFA91D9D43B36','9be13ce00289d8cc46315ed7f975a89be3af9dd1')
    'Image.dmg.root_hash'=@(229,'326E563A2AFB2CDB5365F77DC6834B82BCB3982809E8DDA2DF1416C8887DAD295A42D22E28CFBE3703609556CA361B5C','85fc5c4d3be2226e9197bfa339a5ad5b7eb61a5c')
    'Image.dmg.trustcache'=@(1851,'B6A8BBADBD2F90A09215FE6CE61E7AE37EAA4C1914098120AE714BFF4095E4A9837C768C925959FBFDB82ADC81C000D1','c82e227c779a726cf7a8ebf4a12d807d3d0d9ac4')
    'Image.dmg'=@(17239040,'BFC0F37B6ACED0DAC290B870C7813EB4B2656ACAA3E69238AB6AF24CAEB52581190DD3011F622F61A8F06A31D8AD04A7','dd404fd2770097e3b0799b02ca8fdecb077b3af0')
}
$rootHash='B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024'
$certificate='AppleIncRootCertificate.cer'

function Confirm-NekoDdiFile([string]$File,[string]$Name) {
    $item=Get-Item -LiteralPath $File -Force
    if($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "不接受链接或目录 $Name"}
    if($Name -ceq $certificate){
        if($item.Length -gt 8192 -or (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash -cne $rootHash){throw 'Apple 官方根证书指纹不匹配'}
        return
    }
    $pin=$files[$Name]
    if($item.Length -ne $pin[0] -or (Get-FileHash -LiteralPath $File -Algorithm SHA384).Hash -cne $pin[1]){throw "映像摘要或长度不符 $Name"}
    $gitHash=git hash-object --no-filters -- $File
    Assert-NekoExit
    if($gitHash -cne $pin[2]){throw "Git 文件校验不符 $Name"}
}

foreach($d in @((Join-Path $root '.private'),$folder)){
    $item=Get-Item -LiteralPath $d -Force
    if(!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw '本机映像目录无效'}
}
foreach($name in @($files.Keys)+@($certificate)){
    Confirm-NekoDdiFile (Join-Path $folder $name) $name
}
'本机开发资源校验通过。'
