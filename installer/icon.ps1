#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
# 由简单几何元素绘制多分辨率应用图标，不依赖外部图片。
function New-NekoClipIcon([string]$Path) {
    Add-Type -AssemblyName System.Drawing
    $sizes=@(16,24,32,48,64,128,256)
    $frames=[Collections.Generic.List[byte[]]]::new()
    foreach ($size in $sizes) {
        $image=[Drawing.Bitmap]::new($size,$size,[Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $g=[Drawing.Graphics]::FromImage($image)
        $shape=[Drawing.Drawing2D.GraphicsPath]::new()
        $blue=[Drawing.Drawing2D.LinearGradientBrush]::new([Drawing.Rectangle]::new(0,0,256,256),[Drawing.Color]::FromArgb(24,113,235),[Drawing.Color]::FromArgb(22,58,155),60)
        $pen=[Drawing.Pen]::new([Drawing.Color]::White,17)
        $memory=[IO.MemoryStream]::new()
        try {
            $g.SmoothingMode=[Drawing.Drawing2D.SmoothingMode]::AntiAlias
            $g.ScaleTransform($size/256,$size/256)
            $shape.AddArc(5,5,106,106,180,90)
            $shape.AddArc(145,5,106,106,270,90)
            $shape.AddArc(145,145,106,106,0,90)
            $shape.AddArc(5,145,106,106,90,90)
            $shape.CloseFigure()
            $g.FillPath($blue,$shape)
            $pen.StartCap=$pen.EndCap=[Drawing.Drawing2D.LineCap]::Round
            $pen.LineJoin=[Drawing.Drawing2D.LineJoin]::Round
            $g.DrawLine($pen,60,88,192,88)
            $g.DrawLines($pen,[Drawing.Point[]]@([Drawing.Point]::new(164,55),[Drawing.Point]::new(197,88),[Drawing.Point]::new(164,121)))
            $pen.Color=[Drawing.Color]::FromArgb(118,255,221)
            $g.DrawLine($pen,196,168,64,168)
            $g.DrawLines($pen,[Drawing.Point[]]@([Drawing.Point]::new(92,135),[Drawing.Point]::new(59,168),[Drawing.Point]::new(92,201)))
            $image.Save($memory,[Drawing.Imaging.ImageFormat]::Png)
            $frames.Add($memory.ToArray())
        } finally {
            foreach ($obj in $memory,$pen,$blue,$shape,$g,$image) { $obj.Dispose() }
        }
    }
    $writer=[IO.BinaryWriter]::new([IO.File]::Create($Path))
    try {
        $writer.Write([uint16]0)
        $writer.Write([uint16]1)
        $writer.Write([uint16]$sizes.Count)
        $offset=6+16*$sizes.Count
        for ($i=0;$i -lt $sizes.Count;$i++){
            $writer.Write([byte]($sizes[$i]%256))
            $writer.Write([byte]($sizes[$i]%256))
            $writer.Write([uint16]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]32)
            $writer.Write([uint32]$frames[$i].Length)
            $writer.Write([uint32]$offset)
            $offset+=$frames[$i].Length
        }
        foreach ($frame in $frames){ $writer.Write($frame) }
    } finally { $writer.Dispose() }
}
