// SPDX-License-Identifier: GPL-2.0-only
// 仅在安装、启动、导入与卸载期间运行。同步工作全部交给同批 Rust 独立程序。
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Windows.Forms;

internal static class LocalFiles
{
    internal const string Main = @"app\NekoClipDesktop.exe";
    internal const string Assets = @"app\ddi";
    internal const string Mark = ".nekoclip-install-v1";
    internal const string Launcher = "NekoClip.exe";
    internal const string Uninstaller = "Uninstall.exe";
    internal static readonly string Home = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);
    static readonly StringComparer CI = StringComparer.OrdinalIgnoreCase;
    internal static void Require(bool condition, string text)
    {
        if (!condition) throw new InvalidDataException(text);
    }
    // 安装仅允许固定本地卷。导入允许移动卷。拒绝 UNC、备用数据流及路径上任何重解析点。
    internal static string Local(string input, bool reading)
    {
        Require(!String.IsNullOrWhiteSpace(input) && input.Length <= 200 && input.Length >= 4 &&
                input[1] == ':' && input[2] == '\\' && input.IndexOf(':', 2) < 0 &&
                input.IndexOf('/') < 0 && input.IndexOf('"') < 0, "请选择常规本地路径。");
        string path = Path.GetFullPath(input).TrimEnd('\\');
        Require(CI.Equals(input.TrimEnd('\\'), path) && path.Length > 3, "目录不能是盘符根目录或相对路径。");
        var volume = new DriveInfo(path.Substring(0, 3));
        Require(volume.DriveType == DriveType.Fixed || (reading && volume.DriveType == DriveType.Removable),
                "请选择本机磁盘上的目录或文件。");
        string p = path.Substring(0, 3);
        foreach (string segment in path.Substring(3).Split('\\'))
        {
            Require(segment.Length > 0 && !segment.EndsWith(".") && !segment.EndsWith(" "),
                    "路径含有不支持的名称。");
            p = Path.Combine(p, segment);
            try { NoLink(p); }
            catch (FileNotFoundException) { break; }
            catch (DirectoryNotFoundException) { break; }
        }
        return path;
    }
    internal static void NoLink(string path)
    {
        var attrs = File.GetAttributes(path);
        Require((attrs & (FileAttributes.ReparsePoint | FileAttributes.Offline)) == 0,
                "请使用已下载到本地的普通文件和目录，不能使用链接。");
    }
    internal static string Hash(string path, bool large)
    {
        NoLink(path);
        using (Stream file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
        using (HashAlgorithm algo = large ? (HashAlgorithm)SHA384.Create() : SHA256.Create())
            return BitConverter.ToString(algo.ComputeHash(file)).Replace("-", "");
    }
    internal static bool Exists(string path)
    {
        try { NoLink(path); return true; }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
    }
    internal static string NewDirectory(string parent, string prefix)
    {
        string dir = Path.Combine(parent, prefix + Guid.NewGuid().ToString("N"));
        Require(!Exists(dir), "临时目录已存在。");
        Directory.CreateDirectory(dir);
        NoLink(dir);
        return dir;
    }
    // 删除前再次核对明确列出的文件。严禁递归删除安装目录或沿链接进行清理。
    internal static void DropFile(string file)
    {
        if (Exists(file)) File.Delete(file);
    }
    internal static void DropDir(string dir)
    {
        if (Exists(dir)) Directory.Delete(dir, false);
    }
    internal static void PlainTree(string root, IEnumerable<string> allowed, IEnumerable<string> directories)
    {
        NoLink(root);
        var files = new HashSet<string>(allowed, CI);
        var folders = new HashSet<string>(directories, CI);
        foreach (string sub in new[] { "" }.Concat(folders))
        {
            string here = Path.Combine(root, sub);
            if (!Exists(here)) continue;
            NoLink(here);
            foreach (string path in Directory.EnumerateFileSystemEntries(here))
            {
                NoLink(path);
                string relative = Path.Combine(sub, Path.GetFileName(path));
                Require(Directory.Exists(path) ? folders.Contains(relative) : files.Contains(relative),
                        "目录内有其他文件。请先将个人文件移出，或选择一个新的空目录。");
            }
        }
    }
}

internal sealed class ResourceFile
{
    internal readonly string Name;
    internal readonly int Size;
    internal readonly string Digest;
    internal ResourceFile(string name, int size, string digest)
    {
        Name = name; Size = size; Digest = digest;
    }
    internal void Length(long count)
    {
        LocalFiles.Require(Size == 0 ? count > 0 && count <= 8192 : count == Size,
                          "开发资源长度不匹配，请检查 " + Name + "。");
    }
    internal void Verify(string place)
    {
        string file = Path.Combine(place, Name);
        LocalFiles.NoLink(file);
        Length(new FileInfo(file).Length);
        LocalFiles.Require(LocalFiles.Hash(file, Size != 0) == Digest,
                           "开发资源校验失败，请检查 " + Name + "。");
    }
    internal void Copy(Stream source, long size, string place)
    {
        Length(size);
        string path = Path.Combine(place, Name);
        using (Stream output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            LocalAssets.CopyExact(source, output, size);
        Verify(place);
    }
}

internal static class LocalAssets
{
    internal static string DirectoryAt(string place) { return Path.Combine(place, LocalFiles.Assets); }
    internal static readonly string Location = DirectoryAt(LocalFiles.Home);
    internal static IEnumerable<string> Names
    {
        get { return Product.Resources.Select(r => r.Name); }
    }
    internal static void CopyExact(Stream input, Stream output, long bytes)
    {
        byte[] buffer = new byte[65536];
        while (bytes > 0)
        {
            int n = input.Read(buffer, 0, (int)Math.Min(bytes, buffer.Length));
            LocalFiles.Require(n > 0, "资源内容不完整。");
            output.Write(buffer, 0, n);
            bytes -= n;
        }
        LocalFiles.Require(input.ReadByte() == -1, "资源长度不符合清单。");
    }
    internal static void Verify(string place)
    {
        LocalFiles.PlainTree(place, Names, new string[0]);
        foreach (ResourceFile asset in Product.Resources) asset.Verify(place);
    }
    internal static void Clean(string place)
    {
        if (!LocalFiles.Exists(place)) return;
        foreach (string name in Names) LocalFiles.DropFile(Path.Combine(place, name));
        LocalFiles.DropDir(place);
    }
    internal static void FromDirectory(string source, string dest)
    {
        foreach (ResourceFile file in Product.Resources)
        {
            string path = Path.Combine(source, file.Name);
            LocalFiles.NoLink(path);
            using (var handle = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
                file.Copy(handle, handle.Length, dest);
        }
    }
    static ZipArchiveEntry Unique(ZipArchive archive, string name)
    {
        var items = archive.Entries.Where(e => String.Equals(e.FullName, name, StringComparison.OrdinalIgnoreCase)).Take(2).ToArray();
        LocalFiles.Require(items.Length == 1 && items[0].FullName == name, "缺少或重复的开发资源，请选择正确的目录或完整包。");
        return items[0];
    }
    // 只读取六个已知成员。包中的程序、路径、链接和其他内容不会被解压或执行。
    static void FromZip(Stream source, string dest, bool allowOuter)
    {
        using (var archive = new ZipArchive(source, ZipArchiveMode.Read, true))
        {
            LocalFiles.Require(archive.Entries.Count <= 128, "包内文件过多，请选择 NekoClip 原始安装包。");
            string nested = "NekoClip-" + Product.Version + "/NekoClip-" + Product.Version + "-Desktop-x64.zip";
            if (allowOuter && archive.GetEntry(nested) != null)
            {
                var entry = Unique(archive, nested);
                LocalFiles.Require(entry.Length > 0 && entry.Length <= 32 * 1024 * 1024, "独立版包长度异常。");
                using (var buffer = new MemoryStream((int)entry.Length))
                {
                    using (var input = entry.Open()) CopyExact(input, buffer, entry.Length);
                    buffer.Position = 0;
                    FromZip(buffer, dest, false);
                }
                return;
            }
            foreach (ResourceFile resource in Product.Resources)
            {
                var entry = Unique(archive, "ddi/" + resource.Name);
                resource.Length(entry.Length);
                using (Stream input = entry.Open()) resource.Copy(input, entry.Length, dest);
            }
        }
    }
    internal static void Import(string input)
    {
        string source = LocalFiles.Local(input, true);
        string parent = Path.GetDirectoryName(Location);
        LocalFiles.Local(parent, false);
        bool present=LocalFiles.Exists(Location);
        if (present) Verify(Location);
        string stage = LocalFiles.NewDirectory(parent, ".ddi-");
        try
        {
            if (Directory.Exists(source))
            {
                Restore.Import(source, stage);
            }
            else
            {
                var ext = Path.GetExtension(source).ToLowerInvariant();
                LocalFiles.Require(ext == ".zip" || ext == ".nekoplugin", "请使用本机完整 ZIP 或 .nekoplugin 文件。");
                using (var stream = new FileStream(source, FileMode.Open, FileAccess.Read, FileShare.Read))
                {
                    LocalFiles.Require(stream.Length <= 64 * 1024 * 1024, "压缩包大小不符合本版格式。");
                    FromZip(stream, stage, true);
                }
            }
            Verify(stage);
            if (!present) Directory.Move(stage, Location);
        }
        finally { Clean(stage); }
    }
}

internal static class Shortcut
{
    internal const string Receipt=".desktop-link.sha256";
    static string PathOnDesktop()
    {
        return LocalFiles.Local(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                                "NekoClip " + Product.Version + ".lnk"), false);
    }
    internal static void Create()
    {
        string link=PathOnDesktop();
        string receipt=Path.Combine(LocalFiles.Home,Receipt);
        LocalFiles.Require(!LocalFiles.Exists(link) && !LocalFiles.Exists(receipt),
                           "已存在同名快捷方式，已保留原文件。");
        Type type=Type.GetTypeFromProgID("WScript.Shell",true);
        dynamic shell=Activator.CreateInstance(type);
        dynamic item=shell.CreateShortcut(link);
        item.TargetPath=Path.Combine(LocalFiles.Home,LocalFiles.Launcher);
        item.WorkingDirectory=LocalFiles.Home;
        item.Description="打开 NekoClip 独立版";
        item.Save();
        File.WriteAllText(receipt,LocalFiles.Hash(link,false),Encoding.ASCII);
    }
    internal static void RemoveUnchanged(string dir)
    {
        string receipt=Path.Combine(dir,Receipt);
        if (!LocalFiles.Exists(receipt)) return;
        try
        {
            string link=PathOnDesktop();
            if(!LocalFiles.Exists(link) || LocalFiles.Hash(link,false)!=File.ReadAllText(receipt))return;
            Type type=Type.GetTypeFromProgID("WScript.Shell",true);
            dynamic shell=Activator.CreateInstance(type);
            dynamic item=shell.CreateShortcut(link);
            if (String.Equals((string)item.TargetPath,Path.Combine(dir,LocalFiles.Launcher),StringComparison.OrdinalIgnoreCase))
                LocalFiles.DropFile(link);
        }
        catch (Exception) { /* 客户端改动或移动的桌面项留给用户处理。 */ }
    }
}

internal static class Deployment
{
    static readonly string[] Control = { LocalFiles.Launcher, LocalFiles.Uninstaller };
    static readonly string[] Directories = { "app", "licenses", LocalFiles.Assets };
    static readonly string[] Files = Product.Files.Keys.Concat(Control).ToArray();
    static readonly string[] Optional = LocalAssets.Names.Select(n => Path.Combine(LocalFiles.Assets, n)).ToArray();
    static readonly string[] All = Files.Concat(Optional).Concat(new[] { LocalFiles.Mark, Shortcut.Receipt }).ToArray();

    static void CheckPayload(string dir)
    {
        foreach (var pair in Product.Files)
            LocalFiles.Require(LocalFiles.Hash(Path.Combine(dir, pair.Key), false) == pair.Value, "安装文件校验失败，请重新下载安装器。");
        foreach (string name in Control)
            LocalFiles.NoLink(Path.Combine(dir, name));
    }
    static string Manifest(string dir)
    {
        var lines = new List<string>();
        lines.Add("NekoClip Desktop Windows x64 " + Product.Version);
        foreach (string name in Files.OrderBy(x => x, StringComparer.Ordinal))
            lines.Add(LocalFiles.Hash(Path.Combine(dir, name), false) + "  " + name);
        return String.Join("\n", lines);
    }
    static void CheckInstalled(string dir)
    {
        LocalFiles.PlainTree(dir, All, Directories);
        string shortcut = Path.Combine(dir, Shortcut.Receipt);
        if(LocalFiles.Exists(shortcut))
            LocalFiles.Require(new FileInfo(shortcut).Length==64 && File.ReadAllText(shortcut).All(Uri.IsHexDigit),
                              "请核对目录内的桌面快捷方式回执。");
        string mark = Path.Combine(dir, LocalFiles.Mark);
        LocalFiles.Require(LocalFiles.Exists(mark) && new FileInfo(mark).Length <= 8192 &&
            File.ReadAllText(mark) == Manifest(dir), "无法核实目标是完整的本版安装。请使用新的空目录，或检查文件是否被改动。");
        string assets = LocalAssets.DirectoryAt(dir);
        if (LocalFiles.Exists(assets)) LocalAssets.Verify(assets);
        foreach (string name in Files)
        {
            using (var handle = File.Open(Path.Combine(dir, name), FileMode.Open, FileAccess.ReadWrite, FileShare.None))
                LocalFiles.Require(handle.Length != 0, "安装目录包含空文件。");
        }
    }
    static void Cleanup(string dir)
    {
        if (!LocalFiles.Exists(dir)) return;
        LocalFiles.PlainTree(dir, All, Directories);
        LocalAssets.Clean(LocalAssets.DirectoryAt(dir));
        foreach (string name in Files) LocalFiles.DropFile(Path.Combine(dir, name));
        LocalFiles.DropFile(Path.Combine(dir, Shortcut.Receipt));
        LocalFiles.DropFile(Path.Combine(dir, LocalFiles.Mark));
        LocalFiles.DropDir(Path.Combine(dir, "licenses"));
        LocalFiles.DropDir(Path.Combine(dir, "app"));
        LocalFiles.DropDir(dir);
    }
    internal static void Install(string target)
    {
        target = LocalFiles.Local(target, false);
        string source = LocalFiles.Local(LocalFiles.Home, false);
        LocalFiles.Require(!source.Equals(target, StringComparison.OrdinalIgnoreCase), "请通过安装包执行安装。");
        CheckPayload(source);
        string parent = Path.GetDirectoryName(target);
        Directory.CreateDirectory(parent);
        bool present = LocalFiles.Exists(target);
        bool upgrade = present && Directory.EnumerateFileSystemEntries(target).Any();
        if (upgrade) CheckInstalled(target);
        string stage = LocalFiles.NewDirectory(parent, ".NekoClip-new-");
        string old = Path.Combine(parent, ".NekoClip-previous-" + Guid.NewGuid().ToString("N"));
        try
        {
            Directory.CreateDirectory(Path.Combine(stage, "app"));
            Directory.CreateDirectory(Path.Combine(stage, "licenses"));
            foreach (string name in Files)
                File.Copy(Path.Combine(source, name), Path.Combine(stage, name), false);
            CheckPayload(stage);
            if (upgrade && LocalFiles.Exists(LocalAssets.DirectoryAt(target)))
            {
                Directory.CreateDirectory(LocalAssets.DirectoryAt(stage));
                LocalAssets.FromDirectory(LocalAssets.DirectoryAt(target), LocalAssets.DirectoryAt(stage));
            }
            if (upgrade && LocalFiles.Exists(Path.Combine(target,Shortcut.Receipt)))
                File.Copy(Path.Combine(target,Shortcut.Receipt),Path.Combine(stage,Shortcut.Receipt),false);
            File.WriteAllText(Path.Combine(stage, LocalFiles.Mark), Manifest(stage), new UTF8Encoding(false));
            CheckInstalled(stage);
            if (present)
            {
                if (upgrade) CheckInstalled(target);
                else LocalFiles.Require(!Directory.EnumerateFileSystemEntries(target).Any(), "安装目标已改变。");
                Directory.Move(target, old);
            }
            try { Directory.Move(stage, target); }
            catch
            {
                if (present && !LocalFiles.Exists(target)) Directory.Move(old, target);
                throw;
            }
            if (present) Cleanup(old);
        }
        finally { Cleanup(stage); }
    }
    internal static void Remove(string target)
    {
        target = LocalFiles.Local(target, false);
        CheckInstalled(target);
        CheckPayload(target);
        LocalFiles.Require(LocalFiles.Hash(Path.Combine(target, LocalFiles.Launcher), false) ==
            LocalFiles.Hash(Assembly.GetExecutingAssembly().Location, false), "请使用当前版本自带的卸载程序。");
        Shortcut.RemoveUnchanged(target);
        Cleanup(target);
    }
    internal static void VerifyProgram()
    {
        string dir = LocalFiles.Local(LocalFiles.Home, false);
        string executable = LocalFiles.Local(Path.Combine(dir, LocalFiles.Main), false);
        LocalFiles.Require(LocalFiles.Hash(executable, false) == Product.Files[LocalFiles.Main],
            "主程序缺失或已改变，请重新安装。");
    }
}

internal sealed class Assistant : Form
{
    readonly Label status = new Label();
    readonly Button source = new Button(), package = new Button(), launch = new Button();
    static readonly Color Accent = Color.FromArgb(22, 89, 188);
    public bool Launch { get; private set; }
    Label Line(string text, int y, int height, float size, Color color, bool bold)
    {
        var line = new Label { Text=text, Left=26, Top=y, Width=522, Height=height,
            Font = new Font("Microsoft YaHei UI", size, bold ? FontStyle.Bold : FontStyle.Regular),
            ForeColor=color };
        Controls.Add(line);
        return line;
    }
    void ActionButton(Button button, int x, int y, int width, string text, bool primary)
    {
        button.SetBounds(x,y,width,40);
        button.Text=text;
        button.FlatStyle=FlatStyle.Flat;
        button.FlatAppearance.BorderSize=0;
        button.BackColor=primary ? Accent : Color.FromArgb(227,238,254);
        button.ForeColor=primary ? Color.White : Color.FromArgb(20,78,160);
        Controls.Add(button);
    }
    internal Assistant()
    {
        Text="NekoClip · 首次使用";
        Icon=System.Drawing.Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        StartPosition=FormStartPosition.CenterScreen;
        Font=new Font("Microsoft YaHei UI",10);
        AutoScaleDimensions=new SizeF(96,96);
        AutoScaleMode=AutoScaleMode.Dpi;
        FormBorderStyle=FormBorderStyle.FixedDialog;
        MaximizeBox=false;
        BackColor=Color.White;
        ClientSize=new Size(576,456);
        Line("NekoClip   /   Windows x64   ·   " + Product.Version,21,30,10,Accent,true);
        Line("准备 iPhone 开发资源",53,43,18,Color.FromArgb(16,47,86),true);
        Line("本版要求 iOS 27.2.1 和开发者模式。请从本机导入有权使用的资源，完成后再启动独立版。",102,56,10,Color.FromArgb(37,56,79),false);
        Line("已有旧版可选择独立 ZIP、总包或完整插件文件。首次使用请选择含六个匹配文件的 ddi 文件夹。GitHub 源码包不含开发资源。",159,76,10,Color.FromArgb(37,56,79),false);
        ActionButton(source,26,236,246,"选择开发资源目录",false);
        ActionButton(package,288,236,262,"选择本机完整包",false);
        status.SetBounds(26,291,524,70);
        status.ForeColor=Color.FromArgb(43,76,124);
        status.Text="只核对和复制六个已知文件。不会安装证书、连接手机或上传资料。";
        Controls.Add(status);
        ActionButton(launch,26,365,524,"启动 NekoClip",true);
        Line("开发配对权限大于剪贴板同步，请仅用于本人设备。",416,32,9,Color.FromArgb(81,101,129),false).Width=355;
        var help=new LinkLabel { Text="如何准备资源？", Left=398,Top=416,Width=152,Height=30,LinkColor=Accent,
                                Font=new Font("Microsoft YaHei UI",9),TextAlign=ContentAlignment.TopRight };
        help.LinkClicked+=delegate {
            MessageBox.Show(this,
                "请准备本版匹配的 Apple 27B52 Cryptex 开发文件，将它们与 Apple Inc. Root 证书放在同一目录。\n\n"+
                "BuildManifest.plist\nImage.dmg\nImage.dmg.cryptex_info\nImage.dmg.root_hash\nImage.dmg.trustcache\nAppleIncRootCertificate.cer\n\n"+
                "请参阅安装目录的 START.txt 与 GitHub 项目的资源说明。缺少匹配文件时可以完成安装，但无法开始同步。",
                "首次准备本地开发资源",MessageBoxButtons.OK,MessageBoxIcon.Information);
        };
        Controls.Add(help);
        launch.Enabled=false;
        launch.BackColor=Color.FromArgb(228,234,243);
        launch.Click+=delegate { Launch=true; Close(); };
        source.Click+=delegate {
            using(var d=new FolderBrowserDialog { Description="选择本机 ddi 文件夹或其上级目录", ShowNewFolderButton=false })
                if(d.ShowDialog(this)==DialogResult.OK) ReadLocal(d.SelectedPath);
        };
        package.Click+=delegate {
            using(var d=new OpenFileDialog { Filter="本机完整包 (*.zip;*.nekoplugin)|*.zip;*.nekoplugin",CheckFileExists=true,Multiselect=false,RestoreDirectory=true })
                if(d.ShowDialog(this)==DialogResult.OK) ReadLocal(d.FileName);
        };
        if (LocalFiles.Exists(LocalAssets.Location)) ReadLocal(null);
    }
    void ReadLocal(string path)
    {
        try
        {
            UseWaitCursor=true;
            if(path!=null) LocalAssets.Import(path);
            LocalAssets.Verify(LocalAssets.Location);
            status.Text="6 项资源均已核验。可以启动独立版，在主界面确认网络并开启同步。";
            status.ForeColor=Color.FromArgb(0,103,75);
            source.Enabled=package.Enabled=false;
            launch.Enabled=true;
            launch.BackColor=Accent;
        }
        catch(Exception ex)
        {
            launch.Enabled=false;
            status.Text=Entry.Summary(ex);
            status.ForeColor=Color.FromArgb(162,54,18);
        }
        finally { UseWaitCursor=false; }
    }
}

internal static class Entry
{
    internal static string Summary(Exception err)
    {
        if(err is InvalidDataException && err.Message.Length <= 100) return err.Message;
        if(err is FileNotFoundException || err is DirectoryNotFoundException)
            return "没有找到全部六项文件。请选择包含 BuildManifest.plist 和 Image.dmg 的完整资源目录。";
        if(err is UnauthorizedAccessException) return "目录不可写，请用普通用户在个人目录中安装。";
        if(err is IOException) return "文件正在使用或无法读取。请在主程序中停止同步并退出，再检查本地目录。";
        return "无法完成操作。请核对安装来源与匹配的本地资源。";
    }
    [STAThread]
    static int Main(string[] args)
    {
        try
        {
            var principal=new WindowsPrincipal(WindowsIdentity.GetCurrent());
            LocalFiles.Require(!principal.IsInRole(WindowsBuiltInRole.Administrator),
                               "请以普通用户运行，无需管理员权限。");
            // 自动验收限定在测试目录，静默安装参数丢失时不得回退到个人安装位置。
            string limited = Environment.GetEnvironmentVariable("NEKOCLIP_SETUP_TEST_DIRECTORY");
            if (!String.IsNullOrEmpty(limited))
            {
                if (args.Length==2 && (args[0]=="--install" || args[0]=="--uninstall"))
                    LocalFiles.Require(String.Equals(limited, args[1], StringComparison.OrdinalIgnoreCase), "测试目标不符。");
                else
                    LocalFiles.Require(args.Length>0 && (args[0]=="--verify" || args[0]=="--import") &&
                                 String.Equals(limited, LocalFiles.Home, StringComparison.OrdinalIgnoreCase), "测试操作超出范围。");
            }
            if(args.Length==2 && args[0]=="--install") { Deployment.Install(args[1]); return 0; }
            if(args.Length==2 && args[0]=="--uninstall") { Deployment.Remove(args[1]); return 0; }
            Deployment.VerifyProgram();
            if(args.Length==2 && args[0]=="--import") { LocalAssets.Import(args[1]); return 0; }
            if(args.Length==1 && args[0]=="--verify") { LocalAssets.Verify(LocalAssets.Location); return 0; }
            if(args.Length==1 && args[0]=="--shortcut") { Shortcut.Create(); return 0; }
            bool guide=args.Length==1 && args[0]=="--guide";
            LocalFiles.Require(guide || args.Length==0, "未知参数。");
            if(guide || !LocalFiles.Exists(LocalAssets.Location))
            {
                Application.EnableVisualStyles();
                Application.SetCompatibleTextRenderingDefault(false);
                using(var form=new Assistant())
                {
                    form.ShowDialog();
                    if(!form.Launch) return 0;
                }
            }
            LocalAssets.Verify(LocalAssets.Location);
            string path=Path.Combine(LocalFiles.Home,LocalFiles.Main);
            using(Process p=Process.Start(new ProcessStartInfo(path) {
                WorkingDirectory=Path.GetDirectoryName(path),UseShellExecute=false
            })) { return p==null ? 2 : 0; }
        }
        catch(Exception err)
        {
            if(args.Length==0 || (args.Length==1 && (args[0]=="--guide" || args[0]=="--shortcut")))
                MessageBox.Show(Summary(err),"NekoClip",MessageBoxButtons.OK,MessageBoxIcon.Warning);
            return 8;
        }
    }
}
