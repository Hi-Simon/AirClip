#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 默认隐藏，-View preview 打开交互预览。所有模式均不打开外部链接、读取用户配置或连接手机。
[CmdletBinding()]
param([ValidateSet('test','home','home-large','default','ready','error','large','dpi125','dpi200','compact','preview','expanded-default','expanded-large',
    'expanded-ready','expanded-error','expanded-compact','expanded-dpi125','expanded-dpi200')][string]$View='test')
$ErrorActionPreference='Stop'
. "$PSScriptRoot/../scripts/env.ps1"
. "$PSScriptRoot/release.ps1"
if(!(Get-Command cl.exe -ErrorAction SilentlyContinue)){
    if(!$env:NC_VSDEV){throw '请在 Visual Studio x64 开发者终端中运行。'}
    & $env:NC_VSDEV -SkipAutomaticLocation -Arch amd64 -HostArch amd64 | Out-Null
}
$target=Join-Path $root 'target'
$work=Join-Path $target $(if($env:AIRCLIP_SUPPORT_DIR){'about-page'}else{'about-page-plain'})
foreach($path in $target,$work){
    [void][IO.Directory]::CreateDirectory($path)
    if((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw '请使用普通的测试目录。'}
}
& "$PSScriptRoot/art/icons.ps1" -Destination $work
$libs='gdiplus.lib','shell32.lib','user32.lib','advapi32.lib','gdi32.lib','bcrypt.lib','userenv.lib','wtsapi32.lib','iphlpapi.lib','dwmapi.lib','oleaut32.lib','ole32.lib','uuid.lib','crypt32.lib'
Push-Location -LiteralPath $work
try{
    & cl.exe /nologo /utf-8 /EHsc /W4 /WX /permissive- /std:c++20 /O1 /MT /GS /Gy /Fo:about.obj /Fe:about.exe "$PSScriptRoot/examples/about.cpp" desktop.res /link /OPT:REF /DYNAMICBASE /NXCOMPAT /HIGHENTROPYVA @libs
    Assert-NekoExit
    if($View -eq 'test'){& "$work/about.exe" $desktopVersion}
    else{& "$work/about.exe" $desktopVersion $View}
    Assert-NekoExit
}finally{Pop-Location}
