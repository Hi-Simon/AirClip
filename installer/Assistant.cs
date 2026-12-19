// SPDX-License-Identifier: GPL-2.0-only
// 资源准备完成即退出。不会连接设备、更改系统证书或创建开机项。
using System;
using System.Drawing;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;

internal sealed class Assistant : Form
{
    static readonly Color Accent = Color.FromArgb(24, 86, 184);
    static readonly Color TextColor = Color.FromArgb(22, 45, 76);
    static readonly Color Muted = Color.FromArgb(71, 93, 121);
    static readonly Color Pale = Color.FromArgb(234, 242, 253);
    readonly Label status, percent;
    readonly Panel track, progress;
    readonly Button source, package, start;
    readonly LinkLabel help;
    CancellationTokenSource pending;
    bool closeRequested, ready;
    public bool Launch { get; private set; }

    Label Line(string text, int y, int height, float size, Color color, bool bold)
    {
        var label = new Label { Text=text, Left=28, Top=y, Width=516, Height=height,
            Font = new Font("Microsoft YaHei UI", size, bold ? FontStyle.Bold : FontStyle.Regular),
            UseMnemonic=false, ForeColor=color, BackColor=Color.Transparent };
        Controls.Add(label);
        return label;
    }
    Button ActionButton(int x, int y, int width, string text, bool primary)
    {
        var button = new Button {
            Text=text, Left=x, Top=y, Width=width, Height=primary ? 48 : 40,
            FlatStyle=FlatStyle.Flat, Cursor=Cursors.Hand,
            Font=new Font("Microsoft YaHei UI", primary ? 11 : 10, primary ? FontStyle.Bold : FontStyle.Regular),
            BackColor=primary ? Accent : Pale, ForeColor=primary ? Color.White : Accent
        };
        button.FlatAppearance.BorderSize=0;
        Controls.Add(button);
        return button;
    }
    internal Assistant(bool alreadyReady)
    {
        ready=alreadyReady;
        Text="NekoClip · 预先准备资源";
        Icon=System.Drawing.Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        StartPosition=FormStartPosition.CenterScreen;
        Font=new Font("Microsoft YaHei UI",10);
        AutoScaleDimensions=new SizeF(96,96);
        AutoScaleMode=AutoScaleMode.Dpi;
        FormBorderStyle=FormBorderStyle.FixedDialog;
        MaximizeBox=false;
        BackColor=Color.White;
        ClientSize=new Size(574,494);
        KeyPreview=true;

        Line("NekoClip    /    Windows  x64      ·      " + Product.Version,20,26,10,Accent,true);
        Line(ready ? "Cryptex 资源已就绪" : "预先准备 Cryptex 映像",51,44,18,TextColor,true);
        Line("此工具供预下载或导入。正常启动后会按手机选择映像。",102,34,10,TextColor,false);
        Line("开发映像来自 GitHub 社区项目 DeveloperDiskImage。\n根证书来自 Apple。首次下载约 17.21 MiB。",143,53,10,TextColor,false);
        Line("仅在有权使用时下载。此步骤不连接手机，不安装系统证书。",204,40,9,Muted,false);
        status=Line(ready ? "本机文件已通过校验，无需下载。" : "将自动下载并校验缺失或损坏的文件。",245,50,9,Muted,false);
        status.Width=445;
        status.AccessibleName="资源准备状态";
        percent=Line("",245,26,10,Accent,true);
        percent.Left=474;
        percent.Width=70;
        percent.TextAlign=ContentAlignment.TopRight;
        track=new Panel { Left=30,Top=299,Width=514,Height=5,BackColor=Pale };
        progress=new Panel { Left=0,Top=0,Width=ready ? track.Width : 0,Height=5,BackColor=Accent };
        track.Controls.Add(progress);
        Controls.Add(track);
        start=ActionButton(30,319,514,ready ? "打开 NekoClip" : "同意下载并自动配置",true);
        source=ActionButton(30,380,251,"从本机目录导入",false);
        package=ActionButton(293,380,251,"从完整包导入",false);
        source.Enabled=package.Enabled=!ready;
        Line("需开启开发者模式，配对授权范围超出剪贴板。",444,35,9,Muted,false).Width=362;
        help=new LinkLabel {Text="来源与使用说明",Left=399,Top=444,Width=145,Height=32,
            LinkColor=Accent,Font=new Font("Microsoft YaHei UI",9),TextAlign=ContentAlignment.TopRight};
        Controls.Add(help);
        help.LinkClicked+=delegate {
            MessageBox.Show(this,
                "如需自动匹配 iOS，请关闭此窗口并直接运行 NekoClip.exe。仅在你确认后下载。5 项 27B52 Cryptex 映像文件取自 GitHub 社区项目 doronz88/DeveloperDiskImage。"+
                "证书取自 apple-oss-distributions/security_certificates 或 www.apple.com。\n\n"+
                "程序使用固定版本和内置文件摘要校验。下载站点会看到 IP 地址及所请求的公开文件，不会收到配对信息或剪贴板正文。"+
                "请确认你有权使用这些资源。\n\n"+
                "离线使用可选择含 6 项匹配文件的 ddi 目录、本机完整 ZIP 或 .nekoplugin 文件。GitHub 源码包不含这些文件。"+
                "请参阅安装目录中的 START.txt。\n\n"+
                "之后需在手机上开启开发者模式并确认配对。实际同步时会按需向 Apple 申请设备签名。",
                "资源来源与配对",MessageBoxButtons.OK,MessageBoxIcon.Information);
        };
        ActiveControl=start;
        start.Click+=delegate {
            if (pending!=null) { Stop(false); return; }
            if (ready) { Launch=true; Close(); return; }
            BeginPreparation(null);
        };
        source.Click+=delegate {
            using(var d=new FolderBrowserDialog { Description="选择 ddi 文件夹或开发资源目录", ShowNewFolderButton=false })
                if(d.ShowDialog(this)==DialogResult.OK) BeginPreparation(d.SelectedPath);
        };
        package.Click+=delegate {
            using(var d=new OpenFileDialog { Filter="本机完整包 (*.zip;*.nekoplugin)|*.zip;*.nekoplugin",CheckFileExists=true,Multiselect=false,RestoreDirectory=true })
                if(d.ShowDialog(this)==DialogResult.OK) BeginPreparation(d.FileName);
        };
        FormClosing+=delegate(object sender, FormClosingEventArgs e) {
            if (pending!=null) { e.Cancel=true; Stop(true); }
        };
        KeyDown+=delegate(object sender, KeyEventArgs e) {
            if(e.KeyCode!=Keys.Escape) return;
            e.SuppressKeyPress=true;
            if (pending==null) Close(); else if (start.Enabled) Stop(false);
        };
    }

    void Stop(bool close)
    {
        closeRequested |= close;
        start.Enabled=false;
        status.Text="正在取消，等待清理临时文件…";
        pending.Cancel();
    }
    void ShowProgress(PreparationProgress update)
    {
        status.Text=update.Detail;
        percent.Text=update.Percent+"%";
        progress.Width=track.ClientSize.Width*update.Percent/100;
    }
    async void BeginPreparation(string path)
    {
        if (pending!=null) return;
        bool online=path==null;
        var current=new CancellationTokenSource();
        pending=current;
        var token=current.Token;
        source.Enabled=package.Enabled=help.Enabled=false;
        status.ForeColor=Muted;
        ShowProgress(new PreparationProgress(online ? "正在核对已安装的资源…" : "正在核对所选资源…",0,1));
        start.Text=online ? "取消下载" : "正在核验…";
        start.Enabled=online;
        IProgress<PreparationProgress> changes=new Progress<PreparationProgress>(delegate(PreparationProgress change) {
            if (pending==current && !token.IsCancellationRequested) ShowProgress(change);
        });
        try
        {
            await Task.Run(delegate {
                if (online) Download.Prepare(token, changes.Report);
                else LocalAssets.Import(path);
                token.ThrowIfCancellationRequested();
            });
            Launch=!token.IsCancellationRequested && !closeRequested;
            ready=true;
        }
        catch (OperationCanceledException) { status.Text="已取消。可以重试或从本机导入。"; }
        catch (Exception ex)
        {
            status.ForeColor=Color.FromArgb(158,55,21);
            status.Text=Entry.Summary(ex);
        }
        finally
        {
            pending=null;
            current.Dispose();
            start.Enabled=help.Enabled=true;
            source.Enabled=package.Enabled=!ready;
            start.Text=ready ? "打开 NekoClip" : "重试自动配置";
            progress.Width=ready ? track.ClientSize.Width : 0;
            percent.Text="";
        }
        if(Launch || closeRequested) Close();
    }
}
