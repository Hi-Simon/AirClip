#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 在隔离目录测试安装、修复、导入和卸载。不会启动实际同步程序或向系统注册项目。
[CmdletBinding()]
param([string]$ResourceSource,[string]$PreviousInstaller,[switch]$Online)
if ($Online -and ($ResourceSource -or $PreviousInstaller)){throw '空白联网测试请单独运行'}
. "$PSScriptRoot/../scripts/env.ps1"
$setup=Join-Path $root 'dist/NekoClip-0.9.4-desktop.3-Setup-x64.exe'
$build=Join-Path $root 'target/setup-tests'
$lab=Join-Path $build ([Guid]::NewGuid().ToString('N'))
$install=Join-Path $lab 'NekoClip 隔离安装'
$program=Join-Path $install 'NekoClip.exe'
$uninstaller=Join-Path $install 'Uninstall.exe'
$original=Join-Path $root 'target/setup-094/payload'
$resources=Join-Path $install 'app/ddi'
if([Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw '请使用普通用户执行离线测试'}
foreach($dir in @((Join-Path $root 'target'),$build,$lab)){
    [void][IO.Directory]::CreateDirectory($dir)
    if((Get-Item -LiteralPath $dir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw '测试目录异常'}
}
if(Test-Path -LiteralPath $install){throw '非空白验收位置'}
if((Get-FileHash -LiteralPath $setup).Hash -cne (Get-Content -LiteralPath "$setup.sha256" -Raw).Split(' ')[0]){throw '安装器与摘要不一致'}

function Invoke-NekoSetupTest([string]$File,[string]$Parameters,[bool]$Success=$true) {
    $start=[Diagnostics.ProcessStartInfo]::new()
    $start.Environment['NEKOCLIP_SETUP_TEST_DIRECTORY']=$install
    $start.FileName=$File
    $start.UseShellExecute=$false
    $start.WindowStyle='Hidden'
    $start.CreateNoWindow=$true
    $start.WorkingDirectory=$lab
    $start.Arguments=$Parameters
    $p=[Diagnostics.Process]::Start($start)
    try{
        $timeout=if($Parameters -eq '--prepare-resources'){340000}else{30000}
        if(!$p.WaitForExit($timeout)){
            if(!$p.HasExited -and $p.Path -ieq $File){$p.Kill($true);$null=$p.WaitForExit(4000)}
            throw '测试超时'
        }
        if(($p.ExitCode -eq 0) -ne $Success){throw "返回码 $($p.ExitCode)，不符合预期。程序 $([IO.Path]::GetFileName($File))"}
    } finally { $p.Dispose() }
}
function Assert-NekoPackage {
    $expected=@(Get-ChildItem -Recurse -File -LiteralPath $original)
    if($expected.Count -ne 9){throw '构建文件树已变化'}
    foreach($entry in $expected){
        $path=Join-Path $install ([IO.Path]::GetRelativePath($original,$entry.FullName))
        if((Get-FileHash -LiteralPath $path).Hash -cne (Get-FileHash -LiteralPath $entry.FullName).Hash){throw '公开程序解包后摘要变化'}
    }
    if(!(Test-Path -LiteralPath $uninstaller -PathType Leaf)){throw '缺少卸载器'}
}
function Remove-NekoTestInstallation {
    Invoke-NekoSetupTest $uninstaller '/S'
    for($i=0;$i -lt 150 -and (Test-Path -LiteralPath $install);$i++){Start-Sleep -Milliseconds 100}
    if(Test-Path -LiteralPath $install){throw '独立测试卸载后存在残留文件'}
}
function Test-NekoPrivacyBoundary {
    if(Test-Path -LiteralPath $resources){throw '不应包含个人开发资源'}
    $extra=@(Get-ChildItem -LiteralPath $install -Recurse -Force -File)
    if($extra.Count -ne 11 -or @($extra|Where-Object Name -Match '\.cer$|\.plist$|\.dmg|\.v1$|\.dpapi$|\.pending$|\.nekoplugin$|\.pfx$').Count){throw '文件白名单不符'}
    Invoke-NekoSetupTest $program '--verify' $false
}
Invoke-NekoSetupTest $setup "/S /D=$install"
Assert-NekoPackage
Test-NekoPrivacyBoundary
$extra=Join-Path $install '保留.txt'
[IO.File]::WriteAllText($extra,'keep')
Invoke-NekoSetupTest $setup "/S /D=$install" $false
if([IO.File]::ReadAllText($extra) -cne 'keep'){throw '外来文件被覆盖'}
Invoke-NekoSetupTest "$original/NekoClip.exe" ('--uninstall "'+$install+'"') $false
if([IO.File]::ReadAllText($extra) -cne 'keep'){throw '误删目录内的外来文件'}
[IO.File]::Delete($extra)
$bad=Join-Path $lab 'wrong.zip'
$archive=[IO.Compression.ZipFile]::Open($bad,[IO.Compression.ZipArchiveMode]::Create)
try {
    $null=$archive.CreateEntry('ddi/BuildManifest.plist')
    $null=$archive.CreateEntry('../OUTSIDE')
} finally { $archive.Dispose() }
Invoke-NekoSetupTest $program ('--import "'+$bad+'"') $false
if(Test-Path -LiteralPath "$lab/OUTSIDE"){throw '异常文件路径'}
Test-NekoPrivacyBoundary
[IO.File]::Delete($bad)
if($PreviousInstaller) {
    Remove-NekoTestInstallation
    Invoke-NekoSetupTest $PreviousInstaller "/S /D=$install"
    $before=(Get-FileHash -LiteralPath $program).Hash
}
$imported=$false
$onlineResult=$null
if($Online){
    # 只在全新的隔离安装中从固定来源下载，进入该分支之前已确认没有 6 项资源。
    $time=[Diagnostics.Stopwatch]::StartNew()
    try{
        Invoke-NekoSetupTest $program '--prepare-resources'
        $elapsed=$time.ElapsedMilliseconds
        Invoke-NekoSetupTest $program '--verify'
        $files=@(Get-ChildItem -LiteralPath $resources -File -Force)
        $total=($files|Measure-Object -Property Length -Sum).Sum
        if($files.Count -ne 6 -or $total -ne 18046860){throw "下载内容意外 $total"}
        $samples=@{}
        foreach($entry in $files){$samples[$entry.Name]=$entry.LastWriteTimeUtc}
        $time.Restart()
        Invoke-NekoSetupTest $program '--prepare-resources'
        $cached=$time.ElapsedMilliseconds
        foreach($entry in Get-ChildItem -LiteralPath $resources -File -Force){
            if($samples[$entry.Name] -ne $entry.LastWriteTimeUtc){throw '已校验文件被重复写入'}
        }
        $onlineResult=[ordered]@{首次准备毫秒=$elapsed;文件数=$files.Count;字节=$total;再次核验毫秒=$cached;重写已有文件=$false}
        $imported=$true
    }catch{
        if(!(Test-Path -LiteralPath $resources)){
            Test-NekoPrivacyBoundary
            Remove-NekoTestInstallation
            [IO.Directory]::Delete($lab,$false)
        }
        throw
    }
}
if($ResourceSource){
    $inputPath=(Get-Item -LiteralPath $ResourceSource -Force).FullName
    Invoke-NekoSetupTest $program ('--import "'+$inputPath+'"')
    Invoke-NekoSetupTest $program '--verify'
    $imported=$true
}
Invoke-NekoSetupTest $setup "/S /D=$install"
Assert-NekoPackage
if($PreviousInstaller -and $before -ceq (Get-FileHash -LiteralPath $program).Hash){throw '旧安装器未被替换'}
if($imported){
    Invoke-NekoSetupTest $program '--verify'
    if(@(Get-ChildItem -LiteralPath $resources -File).Count -ne 6){throw '不应复制额外文件'}
}else{ Test-NekoPrivacyBoundary }
Remove-NekoTestInstallation
if(@(Get-ChildItem -LiteralPath $lab -Force).Count -ne 0){throw '存在意外诊断文件'}
[IO.Directory]::Delete($lab,$false)
[pscustomobject]@{
    公开安装器无开发资源=$true
    解包摘要均匹配=$true
    异常文件和外来文件保护=$true
    复装=$true
    替换上一构建=[bool]$PreviousInstaller
    本机资源导入及保留=$imported -and !$Online
    联网验收=$onlineResult
    测试卸载残留=0
    启动同步程序=$false
}
