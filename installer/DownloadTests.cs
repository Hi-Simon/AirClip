// SPDX-License-Identifier: GPL-2.0-only
// 仅用于 test-download.ps1。六个合成文件在本机生成，不需要 Apple 资源、网络或用户配置。
#if DOWNLOAD_TESTS
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Threading;

internal static class Product
{
    internal const string Version = "0.9.4";
    internal static readonly Dictionary<string,string> Files = new Dictionary<string,string>();
    internal static readonly Dictionary<string,byte[]> Data = new Dictionary<string,byte[]>();
    internal static readonly ResourceFile[] Resources = {
        Sample("BuildManifest.plist", 472), Sample("Image.dmg.cryptex_info", 9),
        Sample("Image.dmg.root_hash", 33), Sample("Image.dmg.trustcache", 234),
        Sample("Image.dmg", 131075), Sample(Download.CertName, 23)
    };

    static ResourceFile Sample(string name, int size)
    {
        byte[] bytes = new byte[size];
        new Random(size).NextBytes(bytes);
        Data.Add(name, bytes);
        using (HashAlgorithm h = name == Download.CertName ? (HashAlgorithm)SHA256.Create() : SHA384.Create())
            return new ResourceFile(name, size, BitConverter.ToString(h.ComputeHash(bytes)).Replace("-",""), new string('a',40));
    }
}

internal sealed class SimulatedSource : IAssetTransport
{
    internal readonly List<string> Calls = new List<string>();
    internal Func<ResourceFile,byte[],byte[]> Change;
    internal Func<int,Exception> Failure;
    public void Read(Uri address, ResourceFile file, CancellationToken token, Action<Stream> consume)
    {
        token.ThrowIfCancellationRequested();
        Calls.Add(file.Name);
        if (Failure != null)
        {
            Exception e = Failure(Calls.Count);
            if (e != null) throw e;
        }
        var bytes = (byte[])Product.Data[file.Name].Clone();
        using (var s = new MemoryStream(Change == null ? bytes : Change(file,bytes))) consume(s);
    }
}

internal static class ResourceTests
{
    static string App = Path.Combine(LocalFiles.Home,"app");
    static string Store = LocalAssets.Location;
    static string Work = Path.Combine(App,".nekoclip-assets-v2");
    static ResourceFile One = Product.Resources[0];
    static int count;
    static void Check(bool ok, string reason)
    {
        if (!ok) throw new Exception(reason);
        ++count;
    }
    static void Expect<T>(Action act) where T:Exception
    {
        try { act(); }
        catch (T) { ++count; return; }
        throw new Exception("预期发生 " + typeof(T).Name);
    }
    static void Run(SimulatedSource source)
    {
        LocalAssets.Prepare(new Download(source,null).Fill,CancellationToken.None,true);
    }
    static void Sources()
    {
        foreach (var f in Product.Resources)
        {
            var primary=Download.Address(f,0);
            var fallback=Download.Address(f,1);
            bool cert=f.Name==Download.CertName;
            string suffix=cert ? f.Digest+".cer" : "/PersonalizedImages/Xcode_iOS_DDI_Cryptex/"+f.Name;
            Check(primary.Scheme=="https" && primary.Host=="raw.githubusercontent.com" &&
                  primary.AbsolutePath.EndsWith(suffix,StringComparison.Ordinal),"主地址错误");
            Check(fallback.Scheme=="https" && fallback.Host==(cert?"www.apple.com":"api.github.com") &&
                  fallback.AbsolutePath.EndsWith(cert?f.Name:f.Blob,StringComparison.Ordinal),"备用地址错误");
            Check(primary.UserInfo=="" && primary.Query=="" && fallback.UserInfo=="" && fallback.Query=="","下载地址含额外信息");
        }
        Expect<InvalidDataException>(delegate { Download.Address(One,2); });
        Expect<InvalidDataException>(delegate { Download.Address(new ResourceFile("other",1,"",""),0); });
        PublicHttps.Validate(200,One.Size,"identity",One);
        PublicHttps.Validate(200,-1,"",One);
        foreach(var code in new[]{204,206,301,302,307,308,401,403,404,408,429,500,503})
        {
            Expect<FetchFailure>(delegate { PublicHttps.Validate(code,One.Size,"",One); });
            Check(PublicHttps.Transient(code)==(code==403||code==404||code==408||code==429||code>=500),"重试策略错误");
        }
        Expect<InvalidDataException>(delegate { PublicHttps.Validate(200,One.Size+1,"",One); });
        Expect<InvalidDataException>(delegate { PublicHttps.Validate(200,One.Size-1,"",One); });
        Expect<InvalidDataException>(delegate { PublicHttps.Validate(200,One.Size,"gzip",One); });
    }
    static void Fresh()
    {
        Check(!LocalAssets.Ready(),"空目录误判");
        var sample=new SimulatedSource();
        var events=new List<int>();
        var download=new Download(sample,delegate(PreparationProgress p){events.Add(p.Percent);});
        LocalAssets.Prepare(download.Fill,CancellationToken.None,true);
        Check(LocalAssets.Ready() && !Directory.Exists(Work) && sample.Calls.Count==6,"首次准备不完整");
        Check(events.First()==0 && events.Last()==100 && events.SequenceEqual(events.OrderBy(x=>x)),"进度错误");
        sample.Calls.Clear();
        Run(sample);
        Check(sample.Calls.Count==0 && !Directory.Exists(Work),"重复下载");
        string first=Path.Combine(Store,One.Name);
        var bytes=File.ReadAllBytes(first);
        bytes[0]^=1;
        File.WriteAllBytes(first,bytes);
        File.Delete(Path.Combine(Store,Download.CertName));
        Check(!LocalAssets.Ready(),"损坏资源误判");
        Run(sample);
        Check(LocalAssets.Ready() && sample.Calls.SequenceEqual(new[]{One.Name,Download.CertName}),"补齐范围错误");
    }
    static void Faults()
    {
        string target=Path.Combine(Store,One.Name);
        File.WriteAllText(target,"old");
        Action intact=delegate { Check(File.ReadAllText(target)=="old" && !Directory.Exists(Work),"操作失败后原目录发生变化"); };
        var sample=new SimulatedSource();
        sample.Change=(file,bytes)=>{bytes[0]^=1; return bytes;};
        Expect<InvalidDataException>(delegate { Run(sample); });
        Check(sample.Calls.Count==1,"摘要错误不应换源");
        intact();

        sample=new SimulatedSource{Change=(f,b)=>new byte[f.Size+1]};
        Expect<InvalidDataException>(delegate { Run(sample); });
        Check(sample.Calls.Count==1,"超长响应不应换源");
        intact();
        sample=new SimulatedSource{Change=(f,b)=>new byte[f.Size-1]};
        Expect<FetchFailure>(delegate { Run(sample); });
        Check(sample.Calls.Count==2,"短读应只再试一次");
        intact();
        sample=new SimulatedSource{Failure=n=>new FetchFailure("离线",true)};
        Expect<FetchFailure>(delegate { Run(sample); });
        Check(sample.Calls.Count==2,"离线重试无界");
        intact();
        sample=new SimulatedSource{Failure=n=>new FetchFailure("HTTPS 验证失败",false)};
        Expect<FetchFailure>(delegate { Run(sample); });
        Check(sample.Calls.Count==1,"TLS 验证错误不应换源");
        intact();

        using (var cancel=new CancellationTokenSource())
        {
            sample=new SimulatedSource{Change=(f,b)=>{cancel.Cancel();return b;}};
            Expect<OperationCanceledException>(delegate {
                LocalAssets.Prepare(new Download(sample,null).Fill,cancel.Token,true);
            });
            Check(sample.Calls.Count==1,"取消后继续下载");
            intact();
        }
        sample=new SimulatedSource{Failure=n=>n==1?new FetchFailure("超时",true):null};
        Run(sample);
        Check(sample.Calls.Count==2 && LocalAssets.Ready() && !Directory.Exists(Work),"备用来源未恢复");
        string extra=Path.Combine(Store,"unknown");
        File.WriteAllText(extra,"keep");
        Expect<InvalidDataException>(delegate { Run(sample); });
        Check(File.ReadAllText(extra)=="keep","破坏额外文件");
        File.Delete(extra);
    }
    static void Crash()
    {
        var previous=Path.Combine(Work,"previous");
        var prepared=Path.Combine(Work,"prepared");
        Directory.CreateDirectory(Work);
        File.WriteAllText(Path.Combine(Work,"owner.txt"),"unrecognized",Encoding.ASCII);
        Expect<InvalidDataException>(delegate { LocalAssets.Ready(); });
        Check(File.ReadAllText(Path.Combine(Work,"owner.txt"))=="unrecognized","误清理未知目录");
        File.WriteAllText(Path.Combine(Work,"owner.txt"),"NekoClip resource preparation v2",Encoding.ASCII);
        Directory.CreateDirectory(prepared);
        File.WriteAllText(Path.Combine(prepared,One.Name),"partial");
        Directory.Move(Store,previous);
        Check(LocalAssets.Ready() && !Directory.Exists(Work),"切换中断后未恢复");
        Directory.CreateDirectory(previous);
        File.WriteAllText(Path.Combine(Work,"owner.txt"),"NekoClip resource preparation v2",Encoding.ASCII);
        File.WriteAllText(Path.Combine(previous,One.Name),"obsolete");
        Check(LocalAssets.Ready() && !Directory.Exists(Work),"已完成切换后未回收");
    }
    static void Concurrent()
    {
        Exception caught=null;
        LocalAssets.Prepare(delegate(string from,string to,CancellationToken ct) {
            var worker=new Thread(delegate() {
                try { LocalAssets.Ready(); }
                catch(Exception e) { caught=e; }
            });
            worker.Start();
            Check(worker.Join(5000) && caught is InvalidDataException,"并行启动未被拦截");
            LocalAssets.FromDirectory(from,to);
        },CancellationToken.None);
        Check(LocalAssets.Ready() && !Directory.Exists(Work),"并发测试后目录不完整");
    }
    static int Main()
    {
        Guid folder;
        if (!Guid.TryParseExact(Path.GetFileName(LocalFiles.Home),"N",out folder) || LocalFiles.Exists(App)) return 2;
        try
        {
            Directory.CreateDirectory(App);
            Sources(); Fresh(); Faults(); Crash(); Concurrent();
            LocalAssets.Clean(Store);
            LocalFiles.DropDir(App);
            Console.WriteLine(count);
            return 0;
        }
        catch(Exception ex)
        {
            Console.Error.WriteLine(ex);
            return 1;
        }
    }
}
#endif
