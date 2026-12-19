#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 桌面端单独出包，入口共享同一份 Rust 库。插件仍可在常规检查中编译。
$triple='x86_64-pc-windows-msvc'
$desktopVersion=[regex]::Match([IO.File]::ReadAllText("$PSScriptRoot/Cargo.toml"),'(?m)^version = "([0-9.]+)"').Groups[1].Value
if ($desktopVersion -ceq '0.0.0' -or $desktopVersion -cnotmatch '^(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})$') {throw '独立版需要三段正式版本号。'}
$buildRoot=Join-Path $root ("target/static-"+$desktopVersion.Replace('.',''))
$release=Join-Path $buildRoot "$triple/release"
function Build-NekoClipRelease {
    $oldFlags=$env:CARGO_ENCODED_RUSTFLAGS
    $oldIcon=$env:AIRCLIP_DESKTOP_RES
    try{
        if($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS){throw '发布时请勿覆盖项目的静态链接选项'}
        # 各前缀分别编码，Windows 用户目录中的空格不会被当作新选项。
        $flags=@('-C','target-feature=+crt-static')
        foreach($row in @(
            @{path=$env:USERPROFILE;label='profile'},
            @{path=$workspace;label='workspace'},
            @{path=$env:RUSTUP_HOME;label='toolchain'},
            @{path=$env:CARGO_HOME;label='cargo'},
            @{path=$root;label='AirClip'}
            @{path=$tools;label='workspace\.tools'}
        )){
            if(!$row.path){continue}
            $path=[IO.Path]::GetFullPath($row.path).TrimEnd('\')
            $flags+="--remap-path-prefix=$path=$($row.label)"
            $flags+="--remap-path-prefix=$($path.Replace('\','/'))=$($row.label)"
        }
        $env:CARGO_ENCODED_RUSTFLAGS=$flags -join [char]31
        $art=Join-Path $buildRoot 'art'
        & "$PSScriptRoot/art/icons.ps1" -Destination $art
        $env:AIRCLIP_DESKTOP_RES=Join-Path $art 'desktop.res'
        cargo build --manifest-path "$root/standalone/Cargo.toml" --target-dir $buildRoot --target $triple --locked --offline --release --bin airclip-desktop
        Assert-NekoExit
    }finally{
        $env:CARGO_ENCODED_RUSTFLAGS=$oldFlags
        $env:AIRCLIP_DESKTOP_RES=$oldIcon
    }
}
