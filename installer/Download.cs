// SPDX-License-Identifier: GPL-2.0-only
// 只在首次准备或显式修复时使用。来源、提交、长度、摘要都来自本地构建，网络不能修改清单。
using System;
using System.IO;
using System.Net;
using System.Net.Cache;
using System.Threading;

// 使用系统 csc 编译时显式声明运行时目标，避免旧版兼容模式拒绝由 Windows 协商 TLS。
[assembly: System.Runtime.Versioning.TargetFramework(".NETFramework,Version=v4.8")]

internal sealed class PreparationProgress
{
    internal readonly string Detail;
    internal readonly int Percent;
    internal PreparationProgress(string detail, long done, long total)
    {
        Detail = detail;
        Percent = total > 0 ? (int)Math.Min(100, done * 100 / total) : 0;
    }
}

internal sealed class FetchFailure : IOException
{
    internal readonly bool CanRetry;
    internal FetchFailure(string message, bool retry) : base(message) { CanRetry = retry; }
}

// 测试用内存流走相同的复制、长度与摘要检查。正式构建没有自定义地址或跳过检查的开关。
internal interface IAssetTransport
{
    void Read(Uri address, ResourceFile file, CancellationToken token, Action<Stream> consume);
}

internal sealed class PublicHttps : IAssetTransport
{
    internal static bool Transient(int code)
    {
        return code == 403 || code == 404 || code == 408 || code == 429 || (code >= 500 && code <= 599);
    }

    internal static void Validate(int code, long length, string coding, ResourceFile file)
    {
        if (code != 200)
            throw new FetchFailure("下载源返回 HTTP " + code + "。", Transient(code));
        LocalFiles.Require(String.IsNullOrEmpty(coding) || String.Equals(coding, "identity", StringComparison.OrdinalIgnoreCase),
            "下载内容经过额外编码，已停止。请检查网络后重试。");
        if (length >= 0) file.Length(length);
    }

    public void Read(Uri address, ResourceFile file, CancellationToken token, Action<Stream> consume)
    {
        token.ThrowIfCancellationRequested();
        // 使用 Windows 的 TLS 协议选择和 HTTPS 证书验证，不信任正在下载的证书。
        ServicePointManager.SecurityProtocol = SecurityProtocolType.SystemDefault;
        var request = (HttpWebRequest)WebRequest.Create(address);
        request.Method = "GET";
        request.UserAgent = "NekoClip/" + Product.Version + " (Windows x64)";
        request.Accept = address.Host == "api.github.com" ? "application/vnd.github.raw+json" : "*/*";
        request.AllowAutoRedirect = false;
        request.AutomaticDecompression = DecompressionMethods.None;
        request.UseDefaultCredentials = false;
        request.CachePolicy = new RequestCachePolicy(RequestCacheLevel.NoCacheNoStore);
        request.Timeout = 18000;
        request.ReadWriteTimeout = 22000;
        request.MaximumResponseHeadersLength = 32;
        using (token.Register(request.Abort))
        {
            try
            {
                using (var response = (HttpWebResponse)request.GetResponse())
                {
                    Validate((int)response.StatusCode, response.ContentLength, response.ContentEncoding, file);
                    using (var body = response.GetResponseStream()) consume(body);
                }
            }
            catch (WebException ex)
            {
                using (var status = ex.Response as HttpWebResponse)
                {
                    token.ThrowIfCancellationRequested();
                    if (status != null)
                        throw new FetchFailure("下载源返回 HTTP " + (int)status.StatusCode + "。", Transient((int)status.StatusCode));
                    if (ex.Status == WebExceptionStatus.TrustFailure || ex.Status == WebExceptionStatus.SecureChannelFailure)
                        throw new FetchFailure("HTTPS 验证未通过。请检查系统时间和网络。", false);
                    throw new FetchFailure("无法连接下载源或读取超时。", true);
                }
            }
        }
    }
}

internal sealed class Download
{
    const string ImageFolder = "https://raw.githubusercontent.com/doronz88/DeveloperDiskImage/a9ae4c1c47105d195d860badf04c0e2a835b99d8/PersonalizedImages/Xcode_iOS_DDI_Cryptex/";
    const string AppleRoots = "https://raw.githubusercontent.com/apple-oss-distributions/security_certificates/686038f6795fcc88f51b86f98f8286dadf678fc1/certificates/roots/";
    internal const string CertName = "AppleIncRootCertificate.cer";
    readonly IAssetTransport transport;
    readonly Action<PreparationProgress> report;
    readonly long total;
    long done;

    internal Download(IAssetTransport transport, Action<PreparationProgress> report)
    {
        this.transport = transport;
        this.report = report;
        foreach (var f in Product.Resources) total += f.Size;
    }

    internal static Uri Address(ResourceFile file, int attempt)
    {
        LocalFiles.Require(Array.IndexOf(Product.Resources, file) >= 0 && (attempt == 0 || attempt == 1),
                           "下载条目不在内置清单。");
        if (file.Name == CertName)
            return new Uri(attempt == 0 ? AppleRoots + file.Digest + ".cer"
                                         : "https://www.apple.com/appleca/AppleIncRootCertificate.cer");
        return new Uri(attempt == 0 ? ImageFolder + file.Name
                                     : "https://api.github.com/repos/doronz88/DeveloperDiskImage/git/blobs/" + file.Blob);
    }

    void Status(string message, int current)
    {
        if (report != null) report(new PreparationProgress(message, done + current, total));
    }

    static int ReadPart(Stream input, byte[] buffer, int count, CancellationToken token)
    {
        token.ThrowIfCancellationRequested();
        try { return input.Read(buffer, 0, count); }
        catch (IOException)
        {
            token.ThrowIfCancellationRequested();
            throw new FetchFailure("下载被中断。", true);
        }
    }

    void Copy(Stream input, string path, ResourceFile file, string label, CancellationToken token)
    {
        var buffer = new byte[64 * 1024];
        int count = 0;
        // 长度未知的分块响应也只允许读取预定大小，再检查一个字节判定是否超长。
        using (var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        {
            int last = Environment.TickCount;
            while (count < file.Size)
            {
                int got = ReadPart(input, buffer, Math.Min(file.Size - count, buffer.Length), token);
                if (got == 0) throw new FetchFailure("文件接收不完整。", true);
                output.Write(buffer, 0, got);
                count += got;
                int now = Environment.TickCount;
                if (unchecked(now - last) > 90)
                {
                    Status(label, count);
                    last = now;
                }
            }
            LocalFiles.Require(ReadPart(input, buffer, 1, token) == 0, "下载文件超出预期长度，已停止。");
        }
    }

    void Fetch(ResourceFile file, string stage, string label, CancellationToken token)
    {
        string path = Path.Combine(stage, file.Name);
        for (int attempt = 0; attempt != 2; ++attempt)
        {
            token.ThrowIfCancellationRequested();
            string text = (attempt == 0 ? "正在下载  " : "正在使用备用源  ") + label;
            Status(text, 0);
            try
            {
                transport.Read(Address(file, attempt), file, token, delegate(Stream s) { Copy(s, path, file, text, token); });
                token.ThrowIfCancellationRequested();
                file.Verify(stage);
                return;
            }
            catch (FetchFailure ex)
            {
                if (!ex.CanRetry || attempt != 0)
                    throw new FetchFailure(file.Name + "  " + ex.Message + "可重试或从本机导入。", false);
                LocalFiles.DropFile(path);
            }
        }
    }

    internal void Fill(string source, string stage, CancellationToken token)
    {
        int index = 0;
        done = 0;
        foreach (ResourceFile file in Product.Resources)
        {
            token.ThrowIfCancellationRequested();
            string label = (++index) + " / " + Product.Resources.Length + "    " + file.Name;
            Status("正在核对  " + label, 0);
            if (file.Matches(source))
            {
                using (var local = new FileStream(Path.Combine(source, file.Name), FileMode.Open, FileAccess.Read, FileShare.Read))
                    file.Copy(local, local.Length, stage);
            }
            else Fetch(file, stage, label, token);
            done += file.Size;
            Status("已核验  " + label, 0);
        }
    }

    internal static void Prepare(CancellationToken cancel, Action<PreparationProgress> progress)
    {
        using (var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancel))
        {
            timeout.CancelAfter(TimeSpan.FromMinutes(5));
            try
            {
                var download = new Download(new PublicHttps(), progress);
                LocalAssets.Prepare(download.Fill, timeout.Token, true);
            }
            catch (Exception)
            {
                cancel.ThrowIfCancellationRequested();
                if (timeout.IsCancellationRequested)
                    throw new FetchFailure("资源下载超时。请检查网络后重试，或从本机导入。", false);
                throw;
            }
        }
    }
}
