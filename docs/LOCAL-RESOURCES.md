# 准备本地开发资源

适用于独立版 0.9.4 和安装器修订 1。GitHub 的安装包可以直接安装 Windows 程序，**不会附送或下载 Apple 开发者映像**。没有匹配材料时，仍可安装、打开资源向导和卸载，无法开始手机同步。

<p align="center"><img src="resource-guide.png" width="510" alt="首次使用向导可选择开发资源目录或本机完整包"></p>

## 已有完整包

在安装目录打开 `NekoClip.exe`，选择「选择本机完整包」。下列完整包仅在原来就含有 `ddi` 资源的情况下可用，GitHub 的 Source code 及对应源码归档不含这些文件。

| 本机已有的文件 | 向导读取范围 |
| --- | --- |
| `NekoClip-0.9.4-Desktop-x64.zip` | 顶层 `ddi/` 的六个文件 |
| `NekoClip-0.9.4.nekoplugin` | 包内 `ddi/` 的六个文件 |
| `NekoClip-0.9.4-Windows-x64.zip` | 版本目录中的独立版 ZIP 内的六个文件 |
| 已解压的独立版目录 | 选择「选择开发资源目录」，指定 `ddi` 本身或它的上级文件夹 |

向导只读取固定成员，校验后写入安装目录的 `app\ddi`。包内的 EXE、脚本与其他文件不会执行。导入成功后可以保留原包作为备份。

## 首次使用且没有旧包

1. 通过 [Apple 的 Xcode 资源页](https://developer.apple.com/xcode/resources/)查找自己有权使用的开发工具与组件。需要的开发资源构建为 **27B52**，变体为 **Cryptex**。不要根据 iPhone 系统版本号自行猜测镜像版本。一个名称相似的开发磁盘映像可能属于另一种变体。
2. 可从[这个版本的开发工具目录解析说明](https://github.com/doronz88/DeveloperDiskImage/blob/a9ae4c1c47105d195d860badf04c0e2a835b99d8/update_ddi.py)核对目录结构。已有的 Xcode 展开资源通常位于 `/Library/Developer/DeveloperDiskImages/iOS_DDI/Restore/`。原始候选包也可能位于 `/Library/Developer/CoreDevice/CandidateDDIs/iOS_DDI.dmg`。向导支持前者的 XML 文件和目录结构，不能直接读取后者的外层 DMG 或 Xcode 的 XIP 安装档。
3. 从 [Apple PKI](https://www.apple.com/certificateauthority/) 的 Apple Root Certificates 选择 **Apple Inc. Root**，保留文件名 `AppleIncRootCertificate.cer`。不要选 G2、G3 或个人证书。只需保存文件，无需导入系统证书库。
4. 在 Windows 本机的普通文件夹里按下图准备资料，选择包含 `Restore` 与证书的上级目录。资源已整理成下文六个固定名称时，可直接选择它们所在的文件夹。

```text
本地资源/
├─ AppleIncRootCertificate.cer
└─ Restore/
   ├─ BuildManifest.plist
   └─ 保留清单在 Info.Path 中指向的四个原始文件和相对目录
```

**没有现成资源的 Windows 用户请留意。** 项目未确认 Apple 提供可在 Windows 上直接下载并导入的匹配 27B52 完整包。上面的官方入口便于核对资源来源，不保证该历史构建始终可下载。已有匹配材料后，首次无线配对与日常复制仅使用 Windows 和 iPhone。若暂时无法取得自己有权使用的材料，请先停在向导，勿使用陌生人提供的设备配对记录、个性化票据、私钥或来历不明的安装程序。

## 向导如何核验

- [资源选择代码](../installer/Launcher.cs)限制为普通本地文件，拒绝网络路径、重解析点、重复的目标成员和不匹配的长度。它不安装证书，不要求输入 Apple 账户，也不联系设备或签名服务器。
- [Restore 兼容逻辑](../installer/Restore.cs)只处理对应的 XML 清单，禁止外部实体。它在本地副本中为四个 Cryptex 项统一文件名并规范化清单格式。通过完整清单摘要后才按对应本地路径读取数据，所有负载仍须通过原摘要。原目录保持不变。
- 完成导入后，启动器复核程序和资源摘要，再打开独立客户端。只有在客户端明确确认网络及开启配对后，才会进入设备授权流程。开发资源的本地核验不能代替 Apple 的个性化签名和设备端检查。
- 独立版的完整包和标准 `ddi` 目录已经过本机安装测试。原始布局兼容使用同一批材料构造的不同文件名、不同 XML 排版和子目录结构验证，未对多种原始 Xcode 包逐一实测。

## 固定文件摘要

清单与四个开发资源文件采用 SHA-384，根证书采用 SHA-256。下表为整理到 `app\ddi` 后的目标文件。清单中 `Info.Path` 的原始名字、XML 空白和字段顺序不同，原始文件摘要也可能不同。

| 文件 | 字节数 | 摘要 |
| --- | ---: | --- |
| `BuildManifest.plist` | 804097 | `565DF5C2308871121C634151194C626C13C148EE0D6B2F83795386EAABC3C8EFB1079E5ED636470A6FA70E605C293F18` |
| `Image.dmg` | 17239040 | `BFC0F37B6ACED0DAC290B870C7813EB4B2656ACAA3E69238AB6AF24CAEB52581190DD3011F622F61A8F06A31D8AD04A7` |
| `Image.dmg.cryptex_info` | 428 | `852A4CF24B6D4B4BF942C31DA88BCA938F6E5F8B4F661096B80B4411944FA53485F3B2A1CE0F160348BBFA91D9D43B36` |
| `Image.dmg.root_hash` | 229 | `326E563A2AFB2CDB5365F77DC6834B82BCB3982809E8DDA2DF1416C8887DAD295A42D22E28CFBE3703609556CA361B5C` |
| `Image.dmg.trustcache` | 1851 | `B6A8BBADBD2F90A09215FE6CE61E7AE37EAA4C1914098120AE714BFF4095E4A9837C768C925959FBFDB82ADC81C000D1` |
| `AppleIncRootCertificate.cer` | 1215 | `B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024` |

可在安装目录用 PowerShell 核对。运行该命令不会触发配对。

```powershell
Get-ChildItem -File -LiteralPath .\app\ddi | ForEach-Object {
    $algorithm = if ($_.Extension -eq '.cer') { 'SHA256' } else { 'SHA384' }
    Get-FileHash -LiteralPath $_.FullName -Algorithm $algorithm
}
```

若提示资源不匹配，请核对来源、变体、构建号与证书。保留原始资源。不要修改程序的校验值。
