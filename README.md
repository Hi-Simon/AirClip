<p align="center">
  <img src="docs/airclip.svg" width="120" height="120" alt="AirClip 图标">
</p>

<h1 align="center">AirClip · 无线剪贴板</h1>

<p align="center"><strong>一端复制，两端都能粘贴。</strong></p>

<p align="center">在 iPhone 和 Windows 之间双向复制文字、图片和文件，手机无需安装 App。</p>

<p align="center">
  <a href="https://github.com/Hi-Simon/AirClip/releases/latest"><img src="docs/badges/version.svg" alt="最新版本 v0.9.11"></a>&nbsp;<a href="#第一次使用"><img src="docs/badges/windows.svg" alt="Windows x64"></a>
  <a href="LICENSE"><img src="docs/badges/license.svg" alt="许可证 GPL-2.0-only"></a>&nbsp;<a href="docs/BUILD.md"><img src="docs/badges/native.svg" alt="Rust + C++ · Win32"></a>
  <a href="#支持作者"><img src="docs/badges/support.svg" alt="支持作者"></a>
</p>

<p align="center">
  <a href="https://github.com/Hi-Simon/AirClip/releases/download/v0.9.11/AirClip-0.9.11-Desktop-Setup-x64.exe"><strong>下载 Windows 版</strong></a>&thinsp;·&thinsp;<a href="#第一次使用">使用指南</a>&thinsp;·
  <a href="https://github.com/Hi-Simon/AirClip/releases">更新记录</a>&thinsp;·&thinsp;<a href="https://github.com/Hi-Simon/AirClip/issues">反馈</a>
</p>

AirClip 是一款开源的 Windows 剪贴板工具。在 iPhone 备忘录里复制一段图文，回到电脑按 **Ctrl+V** 就能粘贴到富文本编辑器。反过来，在资源管理器里选中 PDF 按 **Ctrl+C**，就能把它粘贴到手机备忘录。一次复制可以粘贴多次。

AirClip 在电脑的系统托盘里运行。首次完成无线开发配对后，两端解锁并接入同一可信局域网，就能自动重连。无需 Mac、快捷指令、NekoDrop 或额外网卡。

<p align="center">
  <img src="docs/clipboard-flow.svg" width="860" alt="iPhone 与 Windows 双向同步文字、图片和文件。手机长按复制或粘贴，电脑使用 Ctrl+C 或 Ctrl+V。">
</p>

- **局域网直连**　只与一部已配对的 iPhone 同步。锁屏时暂停，解锁并回到可信网络后尝试重连。连接前的剪贴板内容不会补发。
- **轻量运行**　平时收在系统托盘，文件功能按需在进程内启动。无需额外服务、计划任务或常驻更新器。[查看实测数据](#性能与验证)
- **单窗口操作**　从主面板或托盘进「关于」，查看版本和更新状态，点左上角箭头或按 Alt + ← 返回。打开关于页不会中断同步。
- **签名更新**　默认每天检查一次 GitHub，下载并验签后在下次启动时安装。可在「关于」中关闭自动更新或手动检查。

> [!IMPORTANT]
> AirClip 通过 iPhone 的无线开发配对和临时开发者映像工作。它不使用 Apple Handoff。**开发配对授权范围超过剪贴板**，开启开发者模式会降低设备的部分安全保护。请只配对自己的电脑和手机，先阅读 [Apple 开发者模式说明](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) 和[使用须知](standalone/START.txt)。

## 第一次使用

**环境**　Windows x64，当前实测平台为 Windows 11。一部具备开发者模式和无线开发配对入口的 iPhone。程序按 iOS 17 及以上的服务能力选择资源，已实测的组合为 iPhone 17 Pro Max 与 iOS 27.2.1。其他版本、机型和应用组合仍需验证。

1. 在电脑运行 [0.9.11 安装包](https://github.com/Hi-Simon/AirClip/releases/download/v0.9.11/AirClip-0.9.11-Desktop-Setup-x64.exe)，从开始菜单打开 **AirClip 独立版**。使用当前 Windows 用户即可。
2. 将两端解锁，连接同一个可信 Wi-Fi。手机在「设置 → 隐私与安全性 → 开发者模式」开启并按系统提示重启、确认。如果没有该入口，须先按 Apple 的设备准备流程处理，安装电脑端不能保证显示该开关。
3. 在电脑点击「开启同步并配对」，核对网络。在 iPhone「设置 → 开发者 → 配对的电脑」选择 **AirClip (Windows)**。只在手机上输入电脑显示的六位码。
4. 首次准备需要联网。程序根据设备能力选取开发资源，缺少时约下载 17 MiB，核验后缓存。按需向 Apple 申请设备个性化签名并临时挂载映像。看到「已连接」后再复制。
5. 先用一行无隐私的文字测试两个方向。需要附件时再开启「双向同步文件」。如果希望随 Windows 登录恢复，在面板单独开启「登录时启动」。

> [!WARNING]
> 手机可能在你手动粘贴前就取走文件。Windows 的预览或应用查询也可能触发取用。密码、验证码和截图若没有私密标记，仍可能同步。处理敏感内容前请暂停同步。请勿在公开反馈中发送配对码、配对文件或含私人信息的日志。

## 可以复制什么

| 内容 | 怎么用 | 已知边界 |
| --- | --- | --- |
| 文字、富文本和图文混排 | 复制中文、Emoji、常见 HTML 与 RTF 样式、可定位的内嵌图片 | 记事本只接收纯文字。备忘录可能把图片排在单独一行。不会联网取图 |
| 图片和动图 | PNG、JPEG、位图，来源提供原格式时支持 GIF、HEIC、HEIF | 只读位图的应用可能只看到首帧。HEIF 预览依赖解码器 |
| PDF、Office 和媒体附件 | 电脑在资源管理器复制，手机在可接收附件的应用粘贴。反向在电脑可写目录按 Ctrl+V | 电脑生成接收文件名。备忘录可能重新封装 PDF，或将 CSV 粘为文字 |
| 多选、文件夹和 ZIP | 多选支持的文件，文件夹会打包为 ZIP。回传 ZIP 建议从 iPhone「文件」App 复制 | 不自动解压。仅有本机路径或私有笔记对象时会跳过。多选含不支持项会跳过整批 |
| 剪切与重复粘贴 | Windows Ctrl+X 跨端只提供副本，本机仍可执行移动。同一份内容可以连续粘贴 | 手机粘贴不会删除电脑源文件。按需取用期间须保持连接、解锁及来源可用 |

附件类型、目录深度、单批数量和协议容量见[格式清单](standalone/START.txt)。成对照片与 MOV 或 LIVP 可作为素材处理，尚不能保证「照片」自动还原为实况。大文件仍受应用超时、内存和系统缓存影响。

## 安装与自动更新

首次安装请下载 **[Windows x64 安装包 · 2.43 MiB](https://github.com/Hi-Simon/AirClip/releases/download/v0.9.11/AirClip-0.9.11-Desktop-Setup-x64.exe)**。程序默认每天检查一次 GitHub，下载后验签，下次启动时安装。点击主窗口右上角「关于」或右键托盘选择「关于 AirClip」，即可检查更新、设置自动更新或重启安装。从 0.9.11 起，更新时保留已确认的开发者映像。

**已安装 0.9.10 或 0.9.9**　旧版升级前可能需要最后一次关闭同步并等待映像清理完成。　打开「关于」，点「检查更新」。看到「重启安装」后先完成正在进行的粘贴，再点它升级。保留现有独立版配对、可信网络和开关设置。

**已安装 0.9.8**　使用原版右上角的「更新」或托盘「版本与更新」即可升级，配对和设置会保留。升级后，更新入口移到「关于」。

`.nku` 供程序自动下载和校验，首次安装无需打开它。安装程序没有 Windows Authenticode 签名，建议核对[发行页](https://github.com/Hi-Simon/AirClip/releases/tag/v0.9.11)的 SHA-256。详见[校验与故障恢复](standalone/UPDATES.md)。

本项目只发行 Windows 独立版。插件暂停维护，两种入口共用同步核心。请避免同时运行两个入口。

## 性能与验证

| 场景 | 结果 | 测试方法 |
| --- | --- | --- |
| 隔离托盘空闲 | 私有工作集从 2.11 MiB 到 1.32 MiB，进程写入 0 字节 | 0.9.11 观察 60 秒，未加载手机会话或更新计时器 |
| 托盘启动 | P95 为 260 毫秒，退出后无残留进程 | 0.9.11 隔离模式连续启停 10 轮 |
| 真机已连接 | 私有工作集中位数约 4.95–4.97 MiB | 0.9.6 在同一部 iPhone 上测了三段，每段约 61 秒 |
| 文字处理 | 双向 P95 均低于 17 毫秒 | 0.9.6 模拟连接，每方向 100 次，不含手机和无线网络等待 |

真机曾验证双向文字、图文和 PDF 重复粘贴，以及 ZIP 回传、解锁恢复。0.9.11 通过了 193 项常规测试、隔离安装与卸载验证和离线更新回放。手机重启后映像自动恢复和新版照片复制仍待真机复测。无线端到端延迟仍缺少足够样本。详情见[性能与兼容性记录](docs/PERFORMANCE.md)。

## 数据和授权

- 剪贴板通过两端的局域网连接传输。首次开发资源获取、Apple 个性化签名及 GitHub 更新检查会访问外部服务。安装包不内置 Apple 映像。详见[数据与依赖说明](standalone/NOTICE.txt)。
- 配对和同步设置由 Windows 当前用户保护。暂停、关闭同步或退出程序均保留配对和开发者映像。恢复时会核实映像，确认已消失后按需重新加载。要释放映像，请在托盘选择「解除 iPhone 配对…」或通过 Windows 卸载 AirClip。永久撤销请在手机的配对列表移除电脑。卸载保留用户数据。
- [源码下载](https://github.com/Hi-Simon/AirClip/releases/download/v0.9.11/AirClip-0.9.11-Desktop-source.zip) 包含本项目和 Windows 构建使用的锁定依赖源码。[构建说明](docs/BUILD.md) 提供离线测试和安装包构建步骤。
- 项目采用 [GPL-2.0-only](LICENSE)，附[仅适用于 ring 0.17.14 的链接例外](LINKING-EXCEPTION.txt)。[第三方许可与来源](licenses/DESKTOP_DEPENDENCIES.txt)。

## 支持作者

由 [@Hi-Simon](https://github.com/Hi-Simon) 开发和维护。你可以给项目点 Star，或在 [Issues](https://github.com/Hi-Simon/AirClip/issues) 说明设备型号、系统版本和能复现问题的操作。请使用不含个人信息的样本。

点击主窗口右上角的「关于」，再点「支持作者」，微信和支付宝二维码会在原位展开。再次点击或按 Esc 收起，点左上角的返回箭头回到同步面板。二维码随正式安装包提供，只在点击后加载。支持完全自愿，不影响任何功能。
