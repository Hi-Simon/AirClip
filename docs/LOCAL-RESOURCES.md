# 先配对，再自动匹配开发映像

适用于 [NekoClip 0.9.4 独立版修订 3](https://github.com/Hi-Simon/NekoClip/releases/tag/v0.9.4-desktop.3) 和从同一份源码构建的插件。Windows 端无需预装 Xcode、开发者映像或旧版完整包。**修订 1、2 里的主程序仍有 iOS 27.2.1 的版本限制，请更新。**

## 第一次配对

1. 在本人 iPhone 上确认可以使用[开发者模式](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)与无线开发配对。开启开发者模式涉及安全确认和重启。若手机没有相应选项，仅在电脑下载映像无法开启这些权限。
2. 安装后用普通 Windows 用户运行 `NekoClip.exe`。直接进入主界面，**此时不下载资源**。两端都解锁并连接同一可信 Wi-Fi。
3. 确认网络可信且有权使用开发资源后，打开「配对并同步」。在 iPhone「设置 → 开发者 → 配对的电脑」选择 **NekoClip Desktop (Windows)**。插件用户选择 **NekoClip (Windows)**。只在手机上输入电脑显示的配对码。开发配对的权限超出剪贴板访问范围。
4. 保持手机解锁，等待版本识别、资源校验及设备端授权。首次可能需要下载约 17 MiB。看到「已连接 iOS …」后，复制一行普通文字验证两个方向。文件同步另行启用。手机可能在粘贴前请求内容，处理敏感信息前请暂停。

## 系统和机型怎样决定映像

NekoClip 先验证原配对、设备身份、解锁和开发者模式，随后向手机查询系统版本、机型和实际公布的服务。已经公布剪贴板服务时，程序先核实服务能力，符合要求就直接使用。该路径不下载、加载或卸载映像。

| 手机或服务状态 | 选择逻辑 | 边界 |
| --- | --- | --- |
| iOS 16 及更早 | 停止 | 当前无线开发方案从 iOS 17 起尝试 |
| iOS 17 至 26.3.x | Personalized | 先只取清单，按机型、主板和芯片匹配，再取其余文件 |
| iOS 26.4 至 26.x | 优先 Personalized | 仅在清单无对应硬件且设备明确支持时，可转用 Cryptex |
| iOS 27 及更新版本 | 具备所需功能时优先 Cryptex | 缺少这组功能时尝试匹配 Personalized。没有按小版本或机型写死上限 |
| 缺少必要服务、签名未获批准或硬件无匹配 | 显示原因，停止当前准备 | 不猜测下载地址，不跳过完整性、设备签名和信任检查 |

**能选出候选映像，不等于真机同步已验证。** 目前的双向真机记录来自早期插件和 iOS 27.2.1。修订 3 在 Windows 完成了系统版本矩阵、真实资源下载、完整性校验、损坏修复和缓存复用测试。当前 Personalized 清单有 51 条 iPhone 硬件记录，45 条通过组件校验和离线请求构造，另 6 条使用早期摘要格式，程序拒绝使用。记录数不代表实测机型数，也不能替代 Apple 签名或设备服务验证。

`27B52` 是开发工具提供的**资源构建号**，手机系统版本由设备另行报告。两套不同的映像均来自这个构建。程序自动选取经过审核的变体，同一变体可以服务多个系统版本。新硬件、协议或签名服务变化仍可能需要新清单或新版本。选择依据可查阅 [pymobiledevice3 挂载说明](https://github.com/doronz88/pymobiledevice3/blob/master/docs/guides/cli-recipes.md)、[Cryptex 兼容性修订](https://github.com/doronz88/pymobiledevice3/pull/1993)、[两种映像的区别](https://github.com/doronz88/DeveloperDiskImage)和[本项目选择代码](../standalone/src/compat.rs)。

## 缓存、签名和卸载

- **通用资源**按当前用户、映像种类及构建号保存。独立版缓存根目录为 `%LOCALAPPDATA%\NekoClip\Desktop\v1\DeveloperImages`。插件使用宿主提供的数据目录，缓存和配对与独立版分开。旧版合法导入的 `app\ddi` 仍可复用。
- **设备签名**由手机及 Apple 决定。应用按需向 Apple 发送签名所需的设备标识和一次性参数。下载站点不接收这些数据。重启手机或系统升级后可能要再次申请签名，缓存有效时无需重新下载映像。
- **停止同步**后保持两端解锁并连接原网络，等本次临时映像卸载复核完毕。遇到待复核提示时保留配对和回执，使用原入口恢复连接。已有的外部映像没有本次加载回执，程序不会接管它。
- **释放空间**时关闭同步并退出软件，仅移除上面提到的 `DeveloperImages` 文件夹即可。下次需要时会重新下载。卸载独立版默认保留用户缓存、设置和配对。永久撤销信任请在 iPhone 的配对列表移除对应电脑。

## 下载来自哪里

| 文件 | 主来源 | 备用来源 |
| --- | --- | --- |
| 27B52 Cryptex 的清单与四项映像文件 | GitHub 社区项目 [doronz88/DeveloperDiskImage 的固定提交](https://github.com/doronz88/DeveloperDiskImage/tree/a9ae4c1c47105d195d860badf04c0e2a835b99d8/PersonalizedImages/Xcode_iOS_DDI_Cryptex) | [GitHub API](https://docs.github.com/en/rest/git/blobs?apiVersion=2022-11-28) 中相同的五个文件对象 |
| 27B52 Personalized 的清单及两项组件 | GitHub 社区项目 [doronz88/DeveloperDiskImage 的固定提交](https://github.com/doronz88/DeveloperDiskImage/tree/a9ae4c1c47105d195d860badf04c0e2a835b99d8/PersonalizedImages/Xcode_iOS_DDI_Personalized) | GitHub API 中相同的三个文件对象 |
| Apple Inc. Root 根证书 | [Apple 开源证书仓库中的固定文件](https://github.com/apple-oss-distributions/security_certificates/blob/686038f6795fcc88f51b86f98f8286dadf678fc1/certificates/roots/B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024.cer) | [Apple PKI](https://www.apple.com/certificateauthority/) 的 Apple Inc. Root |

> [!IMPORTANT]
> 映像由社区仓库托管。项目没有获得向用户授予 Apple 软件使用权的授权。公开下载、文件摘要匹配和设备验证通过均不能证明有使用权。请先核对[适用的 Apple 软件许可](https://www.apple.com/legal/sla/docs/xcode.pdf)及自身授权范围。无法确认时请勿下载或使用。

- [共享资源下载器](../standalone/src/images/https.rs)只访问内置的 HTTPS 来源，使用 Windows 的 TLS 校验并拒绝重定向。站点会看到 IP 地址及所请求的文件。下载不需要 Apple ID 或 GitHub 账户，不传输设备身份、配对记录、票据或剪贴板。根证书只在应用中读取，不导入 Windows 证书库。
- [缓存处理](../standalone/src/images.rs)逐项复核长度和摘要。已有文件有效时不重新下载。遇到超时、连接中断或限流时才尝试一次备用源。新文件在同目录临时写入，核验成功后原子替换。下载中断会保留原文件，重试只补缺失或损坏的项目。没有定时检查和常驻下载进程。
- 若提示无法下载，确认 Windows 能访问 GitHub 资源及 Apple 服务，检查系统时间后重试。不需要关闭 TLS 校验。若提示机型或服务不兼容，重新下载同一份材料通常无效。签名失败时检查设备授权和网络，程序不会将签名失败当作选择另一份映像的依据。

## 可选的离线准备

通常不需要手动准备。两类资源可以按下方摘要离线整理好，分别放在上述用户缓存下的 `Cryptex-27B52` 和 `Personalized-27B52` 子目录。各自包含下方列出的文件及根证书。请勿复制其他电脑或手机的配对文件、个人票据或密钥。

旧版资源向导仅用于预先下载或导入 **Cryptex**。在安装目录运行 `.\NekoClip.exe --guide` 打开。该向导和 `--verify`、`--prepare-resources` 只处理安装目录中的 `app\ddi`，不检查自动选择的用户缓存。仅离线备好映像仍可能需要联网向 Apple 申请设备签名。

<p align="center"><img src="resource-guide.png" width="500" alt="可选的 Cryptex 预下载和导入工具"></p>

选择「从完整包导入」时，下列旧包必须原来就含有 `ddi` 资源。新的安装包、插件和源码归档均不含这些文件。

| 本机已有的文件 | 向导读取范围 |
| --- | --- |
| `NekoClip-0.9.4-Desktop-x64.zip` | 顶层 `ddi/` 的六个文件 |
| `NekoClip-0.9.4.nekoplugin` | 包内 `ddi/` 的六个文件 |
| `NekoClip-0.9.4-Windows-x64.zip` | 版本目录中的独立版 ZIP 内的六个文件 |
| 已解压的独立版目录 | 选择「从本机目录导入」，指定 `ddi` 本身或它的上级文件夹 |

向导只读取固定成员，校验后写入安装目录的 `app\ddi`。包内的 EXE、脚本与其他文件不会执行。导入成功后可以保留原包作为备份。

### 从已获许可的开发工具资源准备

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

Apple 的开发工具入口不保证历史构建可供下载。目录模式只读取你选择的本机材料。请勿使用陌生人提供的设备配对记录、个性化票据、私钥或安装程序。

### 导入时的检查

- [资源选择代码](../installer/Launcher.cs)限制为普通本地文件，拒绝网络路径、重解析点、重复的目标成员和不匹配的长度。它不安装证书，不要求输入 Apple 账户，也不联系设备或签名服务器。
- [Restore 兼容逻辑](../installer/Restore.cs)只处理对应的 XML 清单，禁止外部实体。它在本地副本中为四个 Cryptex 项统一文件名并规范化清单格式。通过完整清单摘要后才按对应本地路径读取数据，所有负载仍须通过原摘要。原目录保持不变。
- 完成导入后，启动器复核程序和资源摘要，再打开独立客户端。只有在客户端明确确认网络及开启配对后，才会进入设备授权流程。开发资源的本地核验不能代替 Apple 的个性化签名和设备端检查。
- 独立版的完整包和标准 `ddi` 目录已经过本机安装测试。原始布局兼容使用同一批材料构造的不同文件名、不同 XML 排版和子目录结构验证，未对多种原始 Xcode 包逐一实测。

## 固定文件摘要

### Personalized 变体

清单和两个组件按 SHA-384 核验，根证书与 Cryptex 表相同。共 17,888,138 字节，约 17.06 MiB。

| 文件 | 字节数 | 摘要 |
| --- | ---: | --- |
| `BuildManifest.plist` | 800656 | `0278FC62BBD688C04E5D2ECE82B358592369461B50FF6E7A1C8BF5699A0A741F0E6F0AA3194AE7BED41F91D8F2ACC5B6` |
| `Image.dmg` | 17084416 | `070DE37B20D5EFED636B4E98CD15C511A5E1A3B2B22408D649F7EBBB62E09964E357DED59B0E3BF2B04599E9A38DF092` |
| `Image.dmg.trustcache` | 1851 | `72C209155ACB3C693F070441B49389A5AF073FF4E4877B6550517BC672306BE5701CDF4659D45DF20F8D948C06B90322` |

### Cryptex 变体


清单与四个开发资源文件采用 SHA-384，根证书采用 SHA-256。下表为整理到 `app\ddi` 后的目标文件。清单中 `Info.Path` 的原始名字、XML 空白和字段顺序不同，原始文件摘要也可能不同。

| 文件 | 字节数 | 摘要 |
| --- | ---: | --- |
| `BuildManifest.plist` | 804097 | `565DF5C2308871121C634151194C626C13C148EE0D6B2F83795386EAABC3C8EFB1079E5ED636470A6FA70E605C293F18` |
| `Image.dmg` | 17239040 | `BFC0F37B6ACED0DAC290B870C7813EB4B2656ACAA3E69238AB6AF24CAEB52581190DD3011F622F61A8F06A31D8AD04A7` |
| `Image.dmg.cryptex_info` | 428 | `852A4CF24B6D4B4BF942C31DA88BCA938F6E5F8B4F661096B80B4411944FA53485F3B2A1CE0F160348BBFA91D9D43B36` |
| `Image.dmg.root_hash` | 229 | `326E563A2AFB2CDB5365F77DC6834B82BCB3982809E8DDA2DF1416C8887DAD295A42D22E28CFBE3703609556CA361B5C` |
| `Image.dmg.trustcache` | 1851 | `B6A8BBADBD2F90A09215FE6CE61E7AE37EAA4C1914098120AE714BFF4095E4A9837C768C925959FBFDB82ADC81C000D1` |
| `AppleIncRootCertificate.cer` | 1215 | `B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024` |

以下示例核对旧版手动导入的 Cryptex 文件。核对自动下载的内容时，请换成相应的用户缓存目录。运行该命令不会触发配对。

```powershell
Get-ChildItem -File -LiteralPath .\app\ddi | ForEach-Object {
    $algorithm = if ($_.Extension -eq '.cer') { 'SHA256' } else { 'SHA384' }
    Get-FileHash -LiteralPath $_.FullName -Algorithm $algorithm
}
```

若提示资源不匹配，请核对来源、变体、构建号与证书。保留原始资源。不要修改程序的校验值。
