#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 图标和版本资源只在构建机生成。桌面程序无需 WPF，也不会加载外部图片。
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference='Stop'
. "$PSScriptRoot/../../scripts/env.ps1"
. "$PSScriptRoot/../release.ps1"
# 此图标只用实色、线性渐变和路径。仅在构建时用 Windows 自带的矢量绘制组件栅格化。
Add-Type -AssemblyName WindowsBase,PresentationCore
function New-AirClipArtwork([xml]$Doc){
    $brushes=@{}
    $art=[Windows.Media.DrawingGroup]::new()
    foreach($fill in $Doc.svg.defs.linearGradient){
        $brush=[Windows.Media.LinearGradientBrush]::new()
        $brush.MappingMode='Absolute'
        $brush.ColorInterpolationMode='SRgbLinearInterpolation'
        $brush.StartPoint=[Windows.Point]::new($fill.x1,$fill.y1)
        $brush.EndPoint=[Windows.Point]::new($fill.x2,$fill.y2)
        foreach($stop in $fill.stop){
            $color=[Windows.Media.ColorConverter]::ConvertFromString($stop.'stop-color')
            $brush.GradientStops.Add([Windows.Media.GradientStop]::new($color,$stop.offset))
        }
        $brushes["url(#$($fill.id))"]=$brush
    }
    function Get-AirClipBrush([string]$Name){
        if(!$Name -or $Name -ceq 'none'){return $null}
        if($brushes.ContainsKey($Name)){return $brushes[$Name]}
        if($Name -cnotmatch '^#[0-9a-fA-F]{6}$'){throw '无法识别的徽标颜色'}
        return [Windows.Media.SolidColorBrush]::new([Windows.Media.ColorConverter]::ConvertFromString($Name))
    }
    foreach($path in $Doc.svg.path){
        $pen=$null
        if($path.stroke){
            $pen=[Windows.Media.Pen]::new((Get-AirClipBrush $path.stroke),$path.'stroke-width')
            $pen.StartLineCap='Round'
            $pen.EndLineCap='Round'
            $pen.LineJoin='Round'
        }
        $art.Children.Add([Windows.Media.GeometryDrawing]::new((Get-AirClipBrush $path.fill),$pen,[Windows.Media.Geometry]::Parse($path.d)))
    }
    $art.Freeze()
    return $art
}
function Get-AirClipBitmap($Art,[int]$Size) {
    $visual=[Windows.Media.DrawingVisual]::new()
    $context=$visual.RenderOpen()
    $context.PushTransform([Windows.Media.ScaleTransform]::new($Size/256.0,$Size/256.0))
    $context.DrawDrawing($Art)
    $context.Pop()
    $context.Close()
    $image=[Windows.Media.Imaging.RenderTargetBitmap]::new($Size,$Size,96,96,[Windows.Media.PixelFormats]::Pbgra32)
    $image.Render($visual)
    return $image
}
function Get-AirClipPng($Image) {
    $buffer=[IO.MemoryStream]::new()
    try{
        $png=[Windows.Media.Imaging.PngBitmapEncoder]::new()
        $png.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($Image))
        $png.Save($buffer)
        return ,$buffer.ToArray()
    }finally{$buffer.Dispose()}
}

# 传统尺寸保留带掩码的 32 位 DIB，较大尺寸使用 PNG 帧。
function Get-AirClipDib($Image) {
    $n=$Image.PixelWidth
    $stride=4*$n
    $maskStride=4*[int][Math]::Ceiling($n/32.0)
    $pixels=[byte[]]::new($stride*$n)
    $bmp=[Windows.Media.Imaging.FormatConvertedBitmap]::new($Image,[Windows.Media.PixelFormats]::Bgra32,$null,0)
    $bmp.CopyPixels($pixels,$stride,0)
    $mask=[byte[]]::new($maskStride*$n)
    $mem=[IO.MemoryStream]::new()
    $bin=[IO.BinaryWriter]::new($mem)
    try{
        foreach($i in 40,$n,($n*2),0x200001,0,($stride*$n),0,0,0,0){$bin.Write([int]$i)}
        for($y=0;$y -lt $n;$y++){
            $row=($n-1-$y)*$stride
            $bin.Write($pixels,$row,$stride)
            for($x=0;$x -lt $n;$x++){
                if($pixels[$row+4*$x+3] -eq 0){
                    $mask[$y*$maskStride+($x -shr 3)] = $mask[$y*$maskStride+($x -shr 3)] -bor (128 -shr ($x % 8))
                }
            }
        }
        $bin.Write($mask)
        return ,$mem.ToArray()
    }finally{$bin.Dispose()}
}
function Get-AirClipIco($Art){
    $sizes=16,20,24,32,40,48,64,128,256
    $mem=[IO.MemoryStream]::new()
    $bin=[IO.BinaryWriter]::new($mem)
    try{
        $bin.Write([int]65536)
        $bin.Write([uint16]$sizes.Count)
        $frames=foreach($n in $sizes){
            $image=Get-AirClipBitmap $Art $n
            if($n -ge 128){Get-AirClipPng $image}else{Get-AirClipDib $image}
        }
        $pos=6+16*$sizes.Count
        for($i=0;$i -lt $sizes.Count;$i++){
            $side=$sizes[$i] -band 255
            $bin.Write([int](257*$side))
            $bin.Write([uint16]1)
            $bin.Write([uint16]32)
            $bin.Write([int]$frames[$i].Length)
            $bin.Write([int]$pos)
            $pos+=$frames[$i].Length
        }
        foreach($frame in $frames){$bin.Write([byte[]]$frame)}
        return ,$mem.ToArray()
    }finally{$bin.Dispose()}
}

$dest=[IO.Directory]::CreateDirectory($Destination)
if($dest.Attributes -band [IO.FileAttributes]::ReparsePoint){throw '图标构建目录不能是链接。'}
$source=[IO.File]::ReadAllText("$PSScriptRoot/../../docs/airclip.svg")
$art=New-AirClipArtwork ([xml]$source)
$tile=Get-AirClipBitmap $art 128
$pixels=[byte[]]::new(128*128*4)
$tile.CopyPixels($pixels,128*4,0)
$ico=Get-AirClipIco $art
$png=Get-AirClipPng (Get-AirClipBitmap $art 512)
$ver=$desktopVersion.Split('.')
# 仅显式指定的构建嵌入作者提供的双码。源代码分发不携带个人资源。
$supportDefines=@()
if($env:AIRCLIP_SUPPORT_DIR){
    $supportDefines+=@('/d','AIRCLIP_WITH_SUPPORT=1')
    foreach($kind in 'wechat','alipay'){
        $asset=Get-Item -LiteralPath (Join-Path $env:AIRCLIP_SUPPORT_DIR "airclip-$kind.jpg.b64") -Force
        if($asset.PSIsContainer -or $asset.Length -lt 4 -or $asset.Length -gt 1048576 -or
           $asset.Attributes -band [IO.FileAttributes]::ReparsePoint){throw '请使用常规的双码资源文件。'}
        $raw=[Convert]::FromBase64String([IO.File]::ReadAllText($asset.FullName))
        if($raw.Length -lt 4 -or $raw[0] -ne 255 -or $raw[1] -ne 216 -or $raw[-2] -ne 255 -or $raw[-1] -ne 217){
            throw '二维码资源必须是完整的 JPEG。'
        }
        $name='AIRCLIP_'+$kind.ToUpperInvariant()
        $supportDefines+=@('/d',($name+'="'+$asset.FullName.Replace('\','/')+'"'))
    }
}
Push-Location -LiteralPath $dest.FullName
try{
    foreach($name in 'AirClip.ico','AirClip.png','AirClip.pbgra','desktop.res'){
        $output=Join-Path $dest.FullName $name
        if([IO.File]::Exists($output) -and ([IO.File]::GetAttributes($output) -band [IO.FileAttributes]::ReparsePoint)){
            throw '图标目标不能是链接。'
        }
    }
    [IO.File]::WriteAllBytes("$($dest.FullName)/AirClip.ico",$ico)
    [IO.File]::WriteAllBytes("$($dest.FullName)/AirClip.png",$png)
    [IO.File]::WriteAllBytes("$($dest.FullName)/AirClip.pbgra",$pixels)
    & rc.exe /nologo @supportDefines /d "MAJOR=$($ver[0])" /d "MINOR=$($ver[1])" /d "PATCH=$($ver[2])" /fo desktop.res "$PSScriptRoot/desktop.rc" | Out-Host
    if($LASTEXITCODE -or !(Test-Path -LiteralPath 'desktop.res' -PathType Leaf)){throw '编译 AirClip 图标资源失败。'}
}finally{Pop-Location}
