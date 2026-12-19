// SPDX-License-Identifier: GPL-2.0-only
// 适配已由用户在本地展开的 Xcode Restore。只接受已固定的 27B52 清单等价表示。
// 只在临时目录生成对应名称和 XML。原始文件、清单中的有效负载和签名字段均保持不变。
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml;

internal static class Restore
{
    static readonly Dictionary<string,string> Names = new Dictionary<string,string> {
        { "Cryptex1,GenericDmg", "Image.dmg" },
        { "Cryptex1,GenericTrustCache", "Image.dmg.trustcache" },
        { "Cryptex1,CryptexInfoPlist", "Image.dmg.cryptex_info" },
        { "Cryptex1,GenericVolume", "Image.dmg.root_hash" }
    };
    static void Guard(bool valid)
    {
        LocalFiles.Require(valid, "需要本版匹配的 27B52 XML 清单和 Cryptex 资源。");
    }
    static SortedDictionary<string,XmlElement> Map(XmlElement node)
    {
        Guard(node != null && node.Name == "dict");
        var items = node.ChildNodes.OfType<XmlElement>().ToArray();
        Guard(items.Length % 2 == 0);
        var dict = new SortedDictionary<string,XmlElement>(StringComparer.Ordinal);
        for (int i=0;i<items.Length;i+=2)
        {
            Guard(items[i].Name == "key" && items[i].InnerText.Length <= 220);
            string key = items[i].InnerText;
            Guard(!dict.ContainsKey(key));
            dict.Add(key, items[i+1]);
        }
        return dict;
    }
    static string Escape(string value)
    {
        return value.Replace("&","&amp;").Replace("<","&lt;").Replace(">","&gt;");
    }
    static void Serialize(XmlElement node, int depth, StringBuilder xml)
    {
        Guard(depth <= 16 && xml.Length < 2 * 1024 * 1024);
        string pad = new string('\t', depth);
        string tag = node.Name;
        xml.Append(pad).Append('<').Append(tag);
        if (tag == "dict" || tag == "array")
        {
            if(!node.ChildNodes.OfType<XmlElement>().Any()) { xml.Append("/>\n"); return; }
            xml.Append(">\n");
            if (tag == "dict")
            {
                foreach(var pair in Map(node))
                {
                    xml.Append(pad).Append("\t<key>").Append(Escape(pair.Key)).Append("</key>\n");
                    Serialize(pair.Value, depth+1, xml);
                }
            }
            else foreach(var item in node.ChildNodes.OfType<XmlElement>()) Serialize(item, depth+1, xml);
            xml.Append(pad);
        }
        else
        {
            Guard(!node.ChildNodes.OfType<XmlElement>().Any());
            if (tag == "true" || tag == "false")
            {
                Guard(node.InnerText.Length == 0);
                xml.Append("/>\n");
                return;
            }
            if (tag == "data")
            {
                string base64=Convert.ToBase64String(Convert.FromBase64String(node.InnerText));
                int width=Math.Max(16, 76 - depth * 8);
                xml.Append(">\n");
                for(int i=0;i<base64.Length;i+=width)
                    xml.Append(pad).Append(base64, i, Math.Min(width,base64.Length-i)).Append('\n');
                xml.Append(pad);
            }
            else
            {
                Guard(tag=="string" || tag=="integer");
                xml.Append('>').Append(Escape(node.InnerText));
            }
        }
        xml.Append("</").Append(tag).Append(">\n");
    }

    // 路径只从识别的四个 Info.Path 取出，不从其他字段收集文件。校验整份规范化清单后才访问对应文件。
    static Dictionary<string,string> Normalize(string from, string to, ResourceFile manifest)
    {
        LocalFiles.NoLink(from);
        Guard(new FileInfo(from).Length <= 2*1024*1024);
        var options = new XmlReaderSettings {
            DtdProcessing=DtdProcessing.Ignore, XmlResolver=null, MaxCharactersInDocument=2*1024*1024,
            IgnoreComments=true, IgnoreProcessingInstructions=true, IgnoreWhitespace=true
        };
        var doc = new XmlDocument { XmlResolver=null };
        using(var file = new FileStream(from,FileMode.Open,FileAccess.Read,FileShare.Read))
        {
            using(var scan=XmlReader.Create(file,options))
            {
                int count=0;
                while(scan.Read()) Guard(scan.Depth <= 18 && ++count <= 120000);
            }
            file.Position=0;
            using(var xml=XmlReader.Create(file,options)) doc.Load(xml);
        }
        Guard(doc.DocumentElement.Name=="plist");
        var root=doc.DocumentElement.ChildNodes.OfType<XmlElement>().Single();
        var data=Map(root);
        Guard(data["ProductBuildVersion"].InnerText=="27B52");
        var sources=new Dictionary<string,string>();
        foreach(var identity in data["BuildIdentities"].ChildNodes.OfType<XmlElement>())
        {
            var entries=Map(Map(identity)["Manifest"]);
            foreach(var item in Names)
            {
                XmlElement record;
                if(!entries.TryGetValue(item.Key,out record)) continue;
                XmlElement path;
                if(!Map(Map(record)["Info"]).TryGetValue("Path",out path)) continue;
                string old=path.InnerText;
                Guard(path.Name=="string" && old.Length<=180 &&
                    Regex.IsMatch(old,@"\A[A-Za-z0-9_+-][A-Za-z0-9_.+-]*(/[A-Za-z0-9_+-][A-Za-z0-9_.+-]*){0,5}\z") &&
                    !old.Contains(".."));
                if(!sources.ContainsKey(item.Value)) sources.Add(item.Value,old.Replace('/','\\'));
                path.InnerText=item.Value;
            }
        }
        Guard(sources.Count==4);
        var normalized=new StringBuilder(900000);
        normalized.Append("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n")
            .Append("<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n")
            .Append("<plist version=\"1.0\">\n");
        Serialize(root,0,normalized);
        normalized.Append("</plist>\n");
        using(var stream=new MemoryStream(Encoding.UTF8.GetBytes(normalized.ToString()),false))
            manifest.Copy(stream,stream.Length,to);
        return sources;
    }

    internal static void Import(string selection, string dest)
    {
        string dir=selection;
        const string manifestName="BuildManifest.plist", cert="AppleIncRootCertificate.cer";
        if(!File.Exists(Path.Combine(dir,manifestName)))
        {
            string nested=LocalFiles.Exists(Path.Combine(dir,"Restore")) ? "Restore" : "ddi";
            dir=LocalFiles.Local(Path.Combine(dir,nested),true);
        }
        string from=LocalFiles.Local(Path.Combine(dir,manifestName),true);
        ResourceFile manifest=Product.Resources.Single(f=>f.Name==manifestName);
        var paths=new Dictionary<string,string>();
        if(new FileInfo(from).Length!=manifest.Size || LocalFiles.Hash(from,true)!=manifest.Digest)
            paths=Normalize(from,dest,manifest);
        foreach(var item in Product.Resources)
        {
            if(item==manifest && paths.Count>0)continue;
            string name;
            if(!paths.TryGetValue(item.Name,out name))name=item.Name;
            string folder=item.Name==cert && LocalFiles.Exists(Path.Combine(selection,cert)) ? selection : dir;
            string path=LocalFiles.Local(Path.Combine(folder,name),true);
            using(var stream=new FileStream(path,FileMode.Open,FileAccess.Read,FileShare.Read))
                item.Copy(stream,stream.Length,dest);
        }
    }
}
