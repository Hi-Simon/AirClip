# 首次使用独立版

**适用于 NekoClip 0.9.4 · Windows x64 安装器修订 2。** 新用户可以在首次打开时下载所需的开发资源。Windows 端无需预先安装 Xcode、搭建编译环境或准备旧版完整包。安装器内不包含 Apple 文件。使用旧版安装器时请先[更新到修订 2](https://github.com/Hi-Simon/NekoClip/releases/tag/v0.9.4-desktop.2)。

<p align="center"><img src="resource-guide.png" width="530" alt="首次使用向导提供同意下载并自动配置、从本机目录导入和从完整包导入三个选项"></p>

## 第一次配对

1. 确认手机运行 **iOS 27.2.1**。本次只更新了 Windows 资源向导，其他系统版本仍会被 0.9.4 客户端拒绝。请先了解[开发者模式的作用和安全影响](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)。若没有开发者模式入口，先解决手机端准备问题，Windows 下载映像不会让手机自动获得该权限。
2. 安装后启动 `NekoClip.exe`。查看「来源与使用说明」，仅在确认有权使用这些资源时点击「同意下载并自动配置」。程序会自动核对约 17.21 MiB 的六项资源，完成后进入主界面。若已准备好完整资源，下次启动会直接打开主界面。
3. 两端保持解锁，连接同一可信 Wi-Fi。确认当前网络可信后打开「配对并同步」。在 iPhone 的「设置 → 开发者 → 配对的电脑」中选择 **NekoClip Desktop (Windows)**，在手机上输入电脑显示的配对码。请勿向他人提供这个号码。
4. 看到已连接后再复制一行普通文字进行首次测试。文件同步可单独启用。手机可能在粘贴之前就请求内容。处理密码、验证码、私人图片或附件前请暂停同步。

**本机准备和设备授权分开进行。** 首次下载会把通用文件保存到安装目录的 `app\ddi`。开启同步后，程序还会按需向 Apple 申请设备个性化签名，并将开发映像临时加载到手机。退出同步时卸载手机上的临时映像不会删除电脑上的通用文件。配对权限超出剪贴板范围，永久撤销时请在手机上移除对应电脑。

## 下载来自哪里

| 文件 | 主来源 | 备用来源 |
| --- | --- | --- |
| 27B52 Cryptex 的清单与四项映像文件 | GitHub 社区项目 [doronz88/DeveloperDiskImage 的固定提交](https://github.com/doronz88/DeveloperDiskImage/tree/a9ae4c1c47105d195d860badf04c0e2a835b99d8/PersonalizedImages/Xcode_iOS_DDI_Cryptex) | [GitHub API](https://docs.github.com/en/rest/git/blobs?apiVersion=2022-11-28) 中相同的五个文件对象 |
| Apple Inc. Root 根证书 | [Apple 开源证书仓库中的固定文件](https://github.com/apple-oss-distributions/security_certificates/blob/686038f6795fcc88f51b86f98f8286dadf678fc1/certificates/roots/B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024.cer) | [Apple PKI](https://www.apple.com/certificateauthority/) 的 Apple Inc. Root |

> [!IMPORTANT]
> 映像由社区仓库托管。项目没有获得向用户授予 Apple 软件使用权的授权。公开下载、文件摘要匹配和设备验证通过均不能证明有使用权。请先核对[适用的 Apple 软件许可](https://www.apple.com/legal/sla/docs/xcode.pdf)及自身授权范围。无法确认时请勿下载或使用。

- [下载程序](../installer/Download.cs)只访问固定 HTTPS 地址，使用 Windows 的 TLS 验证，拒绝重定向。站点会看到 IP 地址及请求的文件。此阶段无需登录 Apple 或 GitHub，不连接手机，不传输设备身份、配对信息或剪贴板内容，根证书仅保存为应用文件。
- 下载遇到连接中断、限流等情况时，每个文件最多尝试一次备用来源。长度或摘要与内置清单不符时不会启用这些内容。完整性检查独立于下载站点。未设置常驻下载服务、定时检查或后台更新。
- 已有资源通过校验时不发起下载。缺失或损坏时只请求需要补齐的文件。新文件放在独立临时目录，全部通过检查后才切换到正式目录。取消或失败时保留原目录。中途异常退出后，再次启动可核对上次操作。
- **网络不可用**　可在网络恢复后点「重试自动配置」，或从本机导入。重试不保证从上次中断的字节继续。遇到 HTTPS 校验提示时请检查系统时间和网络，不要关闭证书验证。
- **有陌生文件或目录**　向导会停止操作。先退出程序，核对目录里的额外文件并自行留存。请勿将个人文件、开发配对记录或私钥放在安装目录中。

## 离线导入

在安装目录打开 `NekoClip.exe`，选择「从完整包导入」。下列完整包仅在原来就含有 `ddi` 资源的情况下可用，GitHub 的 Source code 及对应源码归档不含这些文件。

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
