#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 只调整无线原型的本地构建副本。系统、Cargo 全局缓存、已发布插件和 USB 工具保持原状。
[CmdletBinding()]
param()
. "$PSScriptRoot\env.ps1"
$sha='F5D7799C8497CEF60DDFD38F7D92E267B9FA5D0B18E7691D31041453007400CA'
$archive=Join-Path $tools 'idevice-0.1.68.crate'
if(!(Test-Path -LiteralPath $archive)){
    $archive=Get-ChildItem -Path "$env:CARGO_HOME\registry\cache\index.crates.io-*\idevice-0.1.68.crate" -ErrorAction SilentlyContinue -File |
        Select-Object -First 1 -ExpandProperty FullName
}
if(!$archive -or (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $sha){
    throw '需要原版 idevice 0.1.68 归档，拒绝使用未核实的构建输入'
}
$stage=Join-Path $tools 'wifi-verified'
$source=Join-Path $stage 'idevice-0.1.68'
$marker=Join-Path $stage 'patch-01.sha256'
$transport=Join-Path $source 'src\remote_pairing\tls_psk.rs'
$session=Join-Path $source 'src\remote_pairing\mod.rs'
# 从原归档按下方 5 项变更独立重算。校验全部 139 个文件，不把可写的标记当作可信来源。
$expectedTree='B95D758D3B39525BFFB13AFB95C9D59DF9C79E0792218EE244C962F993D9251C'
function Get-NekoWirelessTreeHash([string]$Directory) {
    $folder=Get-Item -LiteralPath $Directory -Force
    if(!$folder.PSIsContainer -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)){
        throw '无线依赖目录无效'
    }
    $rows=[Collections.Generic.List[string]]::new()
    $total=0L
    foreach($file in Get-ChildItem -LiteralPath $Directory -Force -Recurse){
        if($file.Attributes -band [IO.FileAttributes]::ReparsePoint){throw '无线依赖内存在链接，已停止'}
        if($file.PSIsContainer){continue}
        $total+=$file.Length
        if($total -gt 8MB -or $rows.Count -ge 139){throw '无线依赖大小或文件数异常'}
        $relative=[IO.Path]::GetRelativePath($folder.FullName,$file.FullName).Replace('\','/')
        $sha=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([IO.File]::ReadAllBytes($file.FullName)))
        $rows.Add($relative + [char]0 + $sha)
    }
    $rows.Sort([StringComparer]::Ordinal)
    $bytes=[Text.Encoding]::UTF8.GetBytes(($rows -join [char]10))
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
}
function Get-NekoPatchedHash {
    ((Get-FileHash -LiteralPath $transport -Algorithm SHA256).Hash + (Get-FileHash -LiteralPath $session -Algorithm SHA256).Hash)
}
if(Test-Path -LiteralPath $stage) {
    if(((Get-Item -LiteralPath $stage -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
       (Get-NekoWirelessTreeHash $source) -cne $expectedTree -or
       !(Test-Path -LiteralPath $marker -PathType Leaf) -or
       (Get-Content -LiteralPath $marker -Raw).Trim() -ne (Get-NekoPatchedHash)){
        throw '独立构建副本与预期不符，已停止'
    }
    return
}
[void][IO.Directory]::CreateDirectory($tools)
[void](New-Item -ItemType Directory -Path $stage)
& "$env:SystemRoot\System32\tar.exe" -xzf $archive -C $stage
Assert-NekoExit
function Edit-NekoVerifiedFile([string]$File,[string]$Before,[string]$After) {
    $data=[IO.File]::ReadAllText($File)
    if($data.IndexOf($Before,[StringComparison]::Ordinal) -lt 0 -or
       $data.IndexOf($Before,[StringComparison]::Ordinal) -ne $data.LastIndexOf($Before,[StringComparison]::Ordinal)){
        throw '与固定版依赖不匹配'
    }
    [IO.File]::WriteAllText($File,$data.Replace($Before,$After))
}
Edit-NekoVerifiedFile $transport 'debug!("Server Finished verify_data mismatch (continuing anyway)");' 'return Err(IdeviceError::UnexpectedResponse("TLS Finished mismatch".into()));'
Edit-NekoVerifiedFile $transport 'CT_APPLICATION_DATA | CT_HANDSHAKE => {' 'CT_HANDSHAKE => {'
Edit-NekoVerifiedFile $transport 'if plaintext.len() >= 4 && plaintext[0] == HS_FINISHED {' 'if plaintext.len() == 16 && plaintext[..4] == [HS_FINISHED, 0, 0, 12] {'
Edit-NekoVerifiedFile $transport 'debug!("Unexpected record type {ct} during handshake");' 'return Err(IdeviceError::UnexpectedResponse("Unexpected TLS handshake record".into()));'
Edit-NekoVerifiedFile $session 'let shared_secret = x_private_key.diffie_hellman(&device_public_key);' 'let shared_secret = x_private_key.diffie_hellman(&device_public_key); if !shared_secret.was_contributory() { return Err(IdeviceError::UnexpectedResponse("Invalid remote public key".into())); }'
if((Get-NekoWirelessTreeHash $source) -cne $expectedTree){throw '新建无线依赖副本与核准版本不一致'}
Set-Content -LiteralPath $marker -Value (Get-NekoPatchedHash) -Encoding ascii -NoNewline
Write-Host '已准备无线验证专用依赖，签名会话的异常应答会中止连接'
