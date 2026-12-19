#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
[CmdletBinding()]
param(
    [ValidateSet('Test','Build','Package')]
    [string]$Task='Test',
    [switch]$FetchDependencies
)
. "$PSScriptRoot/scripts/env.ps1"
if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64') {
    throw '此版本需要 Windows x64 和 MSVC。'
}
$manifest = Join-Path $root 'standalone/Cargo.toml'
$env:CARGO_TARGET_DIR = Join-Path $root 'transport/target'
$env:CARGO_NET_OFFLINE = 'true'
if (!$env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS='4' }
$crate = Join-Path $tools 'idevice-0.1.68.crate'
if ($FetchDependencies -and !(Test-Path -LiteralPath $crate)) {
    [void][IO.Directory]::CreateDirectory($tools)
    if ((Get-Item -LiteralPath $tools -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw '请使用普通的 .tools 文件夹。'
    }
    $temp = Join-Path $tools ([Guid]::NewGuid().ToString('N')+'.tmp')
    try {
        Invoke-WebRequest -Uri 'https://static.crates.io/crates/idevice/idevice-0.1.68.crate' -OutFile $temp -MaximumRedirection 0
        if ((Get-FileHash -LiteralPath $temp).Hash -cne 'F5D7799C8497CEF60DDFD38F7D92E267B9FA5D0B18E7691D31041453007400CA') {
            throw '下载的 idevice 依赖摘要不匹配。'
        }
        [IO.File]::Move($temp,$crate,$false)
    } finally {
        if (Test-Path -LiteralPath $temp -PathType Leaf) { Remove-Item -LiteralPath $temp -Force }
    }
}
& "$root/scripts/wifi-dependency.ps1"
if ($FetchDependencies) {
    try {
        $env:CARGO_NET_OFFLINE='false'
        cargo fetch --locked --target x86_64-pc-windows-msvc --manifest-path $manifest
        Assert-NekoExit
    } finally {
        $env:CARGO_NET_OFFLINE='true'
    }
}
switch ($Task) {
    'Test' {
        cargo clippy --offline --locked --all-targets --no-deps --manifest-path $manifest -- -D warnings
        Assert-NekoExit
        cargo test --offline --locked --manifest-path $manifest --lib
        Assert-NekoExit
        $original=$env:NEKOCLIP_DESKTOP_REPLAY
        try {
            $env:NEKOCLIP_DESKTOP_REPLAY='1'
            cargo test --offline --locked --manifest-path $manifest --lib -- --exact --test-threads=1 station::duplex
            Assert-NekoExit
        } finally {
            $env:NEKOCLIP_DESKTOP_REPLAY=$original
        }
    }
    'Build' {
        . "$root/standalone/release.ps1"
        Build-NekoClipRelease
        & "$root/standalone/helper/build.ps1" -BuildObjectTests
        foreach ($sample in 'object_tests','embedded_tests') {
            & "$root/target/files-094/$sample.exe"
            Assert-NekoExit
        }
        Get-Item -LiteralPath "$release/nekoclip.exe","$release/nekoclip-desktop.exe","$root/target/files-094/files.exe" |
            Select-Object Name,Length,FullName
    }
    'Package' {
        & "$root/standalone/package.ps1"
    }
}
