#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 仅两款主程序。以相同编译开关在一次 Cargo 构建中链接相同的核心和静态运行库。
$triple='x86_64-pc-windows-msvc'
$buildRoot=Join-Path $root 'target/static-094'
$release=Join-Path $buildRoot "$triple/release"
function Build-NekoClipRelease {
    $oldFlags=$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
    try{
        if($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS){throw '发布时请勿覆盖项目的静态链接选项'}
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS='-C target-feature=+crt-static'
        cargo build --manifest-path "$root/standalone/Cargo.toml" --target-dir $buildRoot --target $triple --locked --offline --release --bins
        Assert-NekoExit
    }finally{$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=$oldFlags}
}
