#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 仅两款主程序。以相同编译开关在一次 Cargo 构建中链接相同的核心和静态运行库。
$triple='x86_64-pc-windows-msvc'
$buildRoot=Join-Path $root 'target/static-094'
$release=Join-Path $buildRoot "$triple/release"
function Build-NekoClipRelease {
    $oldFlags=$env:CARGO_ENCODED_RUSTFLAGS
    try{
        if($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS){throw '发布时请勿覆盖项目的静态链接选项'}
        # 各前缀分别编码，Windows 用户目录中的空格不会被当作新选项。
        $flags=@('-C','target-feature=+crt-static')
        foreach($row in @(
            @{path=$env:USERPROFILE;label='profile'},
            @{path=$env:RUSTUP_HOME;label='toolchain'},
            @{path=$env:CARGO_HOME;label='cargo'},
            @{path=$root;label='NekoClip'}
        )){
            if(!$row.path){continue}
            $path=[IO.Path]::GetFullPath($row.path).TrimEnd('\')
            $flags+="--remap-path-prefix=$path=$($row.label)"
            $flags+="--remap-path-prefix=$($path.Replace('\','/'))=$($row.label)"
        }
        $env:CARGO_ENCODED_RUSTFLAGS=$flags -join [char]31
        cargo build --manifest-path "$root/standalone/Cargo.toml" --target-dir $buildRoot --target $triple --locked --offline --release --bins
        Assert-NekoExit
    }finally{$env:CARGO_ENCODED_RUSTFLAGS=$oldFlags}
}
