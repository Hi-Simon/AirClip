<h1 align="center">NekoClip</h1>

<p align="center"><strong>在 iPhone 上复制，在 Windows 上按 Ctrl+V。反过来也行。</strong></p>
<p align="center">
  <a href="https://github.com/Hi-Simon/NekoClip/releases/download/v0.9.4-desktop.3/NekoClip-0.9.4-desktop.3-Setup-x64.exe"><strong>下载 Windows x64 独立安装版 · 2.03 MiB</strong></a>
  · <a href="https://github.com/Hi-Simon/NekoClip/releases/tag/v0.9.4-desktop.3">发行说明</a>
  · <a href="docs/LOCAL-RESOURCES.md">首次使用</a>
  · <a href="docs/PERFORMANCE.md">性能实测</a>
  · <a href="docs/BUILD.md">从源码构建</a>
</p>

把 iPhone 备忘录里加粗的中文贴进电脑编辑器，把 Windows 截图贴进手机备忘录，或在资源管理器里粘贴手机上的 PDF。两端都用系统原有的复制和粘贴。iPhone 无需装 App、运行快捷指令或打开网页。

> [!IMPORTANT]
> **修订 3 已取消 iOS 27.2.1 的精确版本限制。** iOS 17 及以上可尝试，配对后自动识别系统、机型和开发服务。目前的双向真机记录来自 iOS 27.2.1 的早期插件。其他系统、机型和本次独立构建仍待真机验证。
>
> **首次使用不必自己找映像。** 开启同步后，程序按需选择 Personalized 或 Cryptex，复用有效文件，缺少时下载并校验约 17 MiB。安装包不含 Apple 文件。请先了解开发者模式的安全影响和资源许可。无线开发配对权限超出剪贴板范围。[版本选择、授权及资源来源](docs/LOCAL-RESOURCES.md)

<p align="center">
  <img src="docs/desktop-preview.png" width="360" alt="独立客户端连接示例。可单独开启文件同步、暂停或重连。">
  <br><sub>独立客户端界面示例，用演示数据渲染</sub>
</p>

## 选择一个入口

| | 独立版 | NekoDrop 插件 |
| --- | --- | --- |
| 适合谁 | 只需要跨设备剪贴板 | 已在使用原版 NekoDrop 3.2.0 |
| 怎么安装 | [下载 EXE](https://github.com/Hi-Simon/NekoClip/releases/download/v0.9.4-desktop.3/NekoClip-0.9.4-desktop.3-Setup-x64.exe)，普通用户安装，无需编译 | [本机生成 .nekoplugin](docs/BUILD.md)，从宿主插件商店选「从文件安装」 |
| 日常操作 | 独立窗口与托盘，支持暂停、重连 | 在 NekoDrop 插件设置中开启 |
| 同步文件 | 内置文件组件，开启后按需运行 | 需手动启动同次构建的 NekoClipFiles |
| 密集复制 | 直接响应本机变化事件 | 遵守宿主限速，连续读取相隔至少 1,010 ms |

两者共用 Rust 同步引擎，分别保存设置和配对。同一时间只开一个入口。安装独立版不会改动 NekoDrop、网卡驱动或系统服务，也不会设置开机自启。按需下载资源，不增加常驻下载进程。

## 第一次使用

1. **安装**　下载 [0.9.4 独立安装程序](https://github.com/Hi-Simon/NekoClip/releases/download/v0.9.4-desktop.3/NekoClip-0.9.4-desktop.3-Setup-x64.exe) 和 [SHA-256](https://github.com/Hi-Simon/NekoClip/releases/download/v0.9.4-desktop.3/NekoClip-0.9.4-desktop.3-Setup-x64.exe.sha256)。本版未做 Windows 代码签名，请先核对下载来源与摘要。默认安装到 `%LOCALAPPDATA%\Programs\NekoClip Desktop 0.9.4`。
2. **建立配对**　了解 [Apple 开发者模式](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) 的安全影响，在手机上确认开启。两端解锁、连接同一个可信 Wi-Fi。打开 `NekoClip.exe`，确认网络和资源许可后开启「配对并同步」。在 iPhone「设置 → 开发者 → 配对的电脑」选择 **NekoClip Desktop (Windows)**，只在手机上输入配对码。插件入口显示 **NekoClip (Windows)**。
3. **等待自动配置**　手机已有可用剪贴板服务时直接连接。需要映像时，客户端按设备能力准备并校验相应文件，按需向 Apple 申请个性化签名。连接状态会显示识别到的 iOS 版本。[解决下载或映像问题](docs/LOCAL-RESOURCES.md)
4. **试一次复制**　看到已连接后，在手机复制一行普通文字，到 Windows 记事本按 Ctrl+V。再从电脑复制一张截图，粘贴进手机备忘录。需要附件时单独开启「双向同步文件」。

只用 Windows 和 iPhone 即可无线配对及日常复制。NekoClip 通过受信任的无线开发连接访问系统剪贴板，不使用 Apple Handoff 身份。项目没有云端剪贴板中转，设备个性化签名须联系 Apple。

<details>
<summary>核对安装包、修复和卸载</summary>

在安装包所在目录运行以下 PowerShell 命令。SHA-256 应为 `B6E56FEA4980E35AD3C3422DD26525977232D4E20419E3008286208E769948EE`。摘要用于比对文件内容，不等同于发布者签名。

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath .\NekoClip-0.9.4-desktop.3-Setup-x64.exe
```

先关闭「配对并同步」，保持两端解锁和网络不变，等临时开发者映像卸载复核完成，再从托盘退出。出现待复核提示时先保留配对和回执，用原入口恢复连接。

- **升级和修复**　从修订 1 或 2 更新，先关闭同步并退出，选择原安装目录即可保留已核验的旧资源。配对后仅补齐对应映像缺少或损坏的文件。目录中有额外文件或安装清单不符时会停止。
- **卸载**　运行安装目录下的 `Uninstall.exe`，移除受管理的程序、安装目录中的导入副本和未变更的快捷方式。保留当前用户的资源缓存、设置与配对。要撤销开发信任，请在手机配对列表移除对应电脑。

</details>

## 哪些系统可尝试

| 设备报告的系统 | 常用路径 | 仍需满足 |
| --- | --- | --- |
| iOS 17 至 26.3.x | Personalized | 机型、芯片和主板匹配当前清单 |
| iOS 26.4 至 26.x | 优先 Personalized | 如清单无对应硬件，且设备支持，可改用 Cryptex |
| iOS 27 及更新版本 | 优先设备声明支持的 Cryptex | 缺少相应能力时尝试匹配 Personalized |
| iOS 16 及更早 | 暂不支持 | 当前无线开发路径从 iOS 17 起尝试 |

所有路径都需要获得设备信任、开发者模式和可用的剪贴板服务。映像构建号 `27B52` 与手机系统版本是不同的值。新硬件、系统服务变化或 Apple 签名政策调整仍可能需要更新软件。若插件沙箱下载超时，可尝试[只供本人使用的离线资源包](docs/BUILD.md)。

## 能复制什么

真机记录来自 Windows 11 x64、iPhone 17 Pro Max 与 iOS 27.2.1。表中区分用户反馈、历次插件真机测试及离线实现。本次独立版通过 Windows 空目录安装与启动、旧版升级、导入及卸载测试。共享核心完成两套资源的实际下载、机型清单核对和离线修复测试。

| 内容 | 已验证 | 仍有限制 |
| --- | --- | --- |
| 文字 | 插件双向真机粘贴，保留中文、Emoji、缩进、换行 | 目标应用可能自行调整格式 |
| 富文本 | 0.9.4 用户确认备忘录加粗文字可回到 Windows。0.9.1 电脑发往手机的中文、🍏、粗体、斜体、下划线通过 | 从 HTML、RTF 和纯文字重建常用样式。复杂排版、图文混排及附件组合尚不完整 |
| 截图和图片 | 画图与备忘录双向、Codex 截图发往手机通过 | 单张 PNG、JPEG 和兼容位图按像素重建，可能丢失元数据。来源应用须提供可用格式 |
| PDF | 0.9.1 双向单附件粘贴通过 | 手机备忘录可能重新封装文件。电脑可生成新文件名 |
| 其他文件 | 已实现 [17 类文件](standalone/helper/kinds.inc)，含 DOCX、XLSX、PPTX、ZIP、EPUB、MOV、MP4、MP3、WAV、CSV 和 Markdown | 各应用兼容性及多选文件仍待真机逐项验证。批次最多 1,024 项 |
| HEIC、GIF | 可走文件通道 | 直接复制图片依赖来源提供兼容静态图，不保证动画。未支持完整 Live Photo |
| 目录和剪切 | 当前面向复制 | 暂不支持文件夹或跨设备移动 |

**粘贴时机因方向而异。** 电脑收到手机文件后先登记，应用索取时再取内容，预览也可能触发。iPhone 可能在你粘贴之前就向电脑取文件，即使停在主屏幕。建议两分钟内粘贴。按需条目会过期，断线、锁屏或替换剪贴板会影响再次粘贴。大文件仍受协议、可用内存、解码和超时限制。

## 后台占用和时延

| 测试条件 | 独立版 | 插件版 |
| --- | ---: | ---: |
| 真实进程，关闭同步，末次私有工作集 | 1.94 MiB | 0.86 MiB |
| 各自观察期的总工作集 | 15.76 MiB，结束时 | 7.59 MiB，采样峰值 |
| 关闭同步时平均 CPU，按一个逻辑核 | 0.0000%，90 秒 | 0.0000%，45.31 秒 |
| 模拟连续双向复制，私有工作集中位 / 峰值 | 2.12 / 2.64 MiB | 1.99 / 2.58 MiB |
| 模拟连续复制，文字 / 小图的单核平均 CPU | 0.0625% / 0.4996% | 0.0464% / 0.2317% |
| 离线文字，手机 → 电脑 P50 / P95 | 15.65 / 16.10 ms | 15.49 / 16.07 ms |
| 离线文字，电脑 → 手机 P50 / P95 | 15.63 / 16.10 ms | 984.03 / 993.85 ms |

修订 3 独立客户端 50 次启停，窗口就绪 P50 / P95 为 **120 / 136 ms**，退出后没有残留进程。关闭同步的 90 秒内观测到进程写入 0 字节。其余插件占用和模拟复制来自早期 0.9.4 测量，插件占用不含宿主和独立助手。测量值 0.0000% 表示计时精度内没有可测增量。

**以上同步时延是离线应用循环的耗时。** 每种内容每方向各 100 次，模拟连续复制。未包含无线链路、iOS 调度和实际应用粘贴。真机双向 P95、已连接时的常驻占用、大文件峰值、长时间运行及断线恢复仍待实测。[查看测试设计、图片时延、原始数据和复现方法](docs/PERFORMANCE.md)

## 隐私与后续工作

- 一次绑定一部本人的 iPhone。无线开发配对权限超过剪贴板范围。配对材料由当前 Windows 用户的 DPAPI 保护，停用同步会保留配对。
- 两端解锁后新的复制可能自动覆盖另一端。程序跳过能识别的私密标记。应用未标记的密码、验证码、链接参数、截图及附件内容仍可能同步，处理前请暂停。
- 优先补充更多 iOS 版本的兼容验证、映像加载与重连测试、文件助手按需启动，再完善多次粘贴、多文件与混排支持。
- [反馈问题](https://github.com/Hi-Simon/NekoClip/issues)时请提供版本、方向、应用和无隐私的复现步骤。不要上传原始剪贴板、配对码、设备标识、完整日志或开发资源。

## 源码与许可

[对应源码与依赖](https://github.com/Hi-Simon/NekoClip/releases/download/v0.9.4-desktop.3/NekoClip-0.9.4-desktop.3-corresponding-source.zip) · [构建和测试](docs/BUILD.md) · [会话核心](standalone/src/session.rs) · [富文本](standalone/src/rich.rs) · [文件提供器](standalone/helper/) · [独立安装器](installer/)

自有代码采用 [GPL-2.0-only](LICENSE)，另附仅限 [ring 0.17.14 的链接例外](LINKING-EXCEPTION.txt)。第三方声明见[依赖许可](licenses/DEVICE_DEPENDENCIES.txt)、[idevice 许可](licenses/device/idevice.txt)及[版本说明](standalone/NOTICE.txt)。公开安装器不包含 Apple 开发者映像、证书、NekoDrop 宿主或网卡驱动。

本项目使用 [idevice 0.1.68](https://crates.io/crates/idevice/0.1.68)，可选 [NekoDrop](https://github.com/zheznanohana/nekodrop) 作插件宿主。备忘录类型名称参考 [Pasteboard Viewer 的格式表](https://github.com/sindresorhus/Pasteboard-Viewer/blob/main/Pasteboard%20Viewer/Pasteboard.swift)，未合并其实现。NekoClip 是独立社区项目。
