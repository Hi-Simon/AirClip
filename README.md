# NekoClip 0.9.4

在同一可信局域网内，用 iPhone 的系统复制与粘贴和 Windows 的 Ctrl+C、Ctrl+V 双向交换内容。Windows 可以运行独立客户端，也可以把 NekoClip 安装到原版 NekoDrop 3.2.0。两种入口共用同一个 Rust 同步引擎。在 iPhone 上无需安装配套 App，也无需 Mac。

**这是供开发者自行构建的源码版。** 0.9.4 会检查 **iOS 27.2.1**，依赖无线开发配对、开发者模式和与设备匹配的临时开发者映像。没有 Apple Handoff 身份。源码、编译和离线测试均不需要手机。使用真机须自备有权使用的开发资源并通过设备验证。

## 适用范围

| 内容 | 0.9.4 行为 |
| --- | --- |
| 纯文字 | 双向传输，保留 Unicode、换行和空白 |
| 富文本 | 从公开 HTML、RTF 和纯文字重建基本样式。备忘录的 Markdown 仅作伴随格式识别 |
| 图片 | 单张 PNG、JPEG 和兼容位图。按像素重建，可能丢失元数据 |
| 文件 | 单独开启后支持 PDF、Office 文档、ZIP、EPUB、部分媒体与文本附件，详见[类型表](standalone/helper/kinds.inc) |
| 使用边界 | 不支持文件夹、跨设备移动、完整实况照片或保证原样还原的复杂图文混排。文件形式的 HEIC、GIF 与直接粘贴图片是不同路径 |

首次配对后，新的复制内容可能覆盖另一端剪贴板。**iPhone 可以在手动粘贴前主动取文件，即使停在主屏幕。** Windows 应用的预览、格式探测也可能提前取数。单条数据受协议、内存余量、解码器和超时约束。应用也可能重新封装附件，重要文件请核对原件。

## 快速构建

准备 Windows x64、Git、PowerShell 7.4 或更新版、Rust stable MSVC（含 Clippy），以及带 C++ 桌面开发工具和 Windows SDK 的 Visual Studio。文件对象测试需要普通用户的 Windows 交互会话，请使用非管理员的 x64 开发者 PowerShell，在仓库根目录运行。

```powershell
# 第一次只获取固定版本的 Rust 依赖，并运行本地检查
./build.ps1 -Task Test -FetchDependencies

# 已有依赖后可断网复测
./build.ps1 -Task Test

# 构建两个入口、同批文件助手，运行文件对象测试
./build.ps1 -Task Build
```

如果当前终端找不到 `cl.exe`，可把 `NC_VSDEV` 环境变量指向 Visual Studio 的 `Common7/Tools/Launch-VsDevShell.ps1`。全离线构建可自行准备 Cargo 缓存及原版 `idevice-0.1.68.crate`，将后者放入 `.tools`。项目在本地展开依赖，应用五处握手校验修改并核对固定文件树。脚本不会更改 Cargo 缓存中的上游源码。

`Build` 生成的程序位于 `target/static-094/x86_64-pc-windows-msvc/release/` 和 `target/files-094/`。这一步不会下载开发者映像、安装插件、读取实际剪贴板或发起设备配对。

### 仅限本人设备的本地打包

仓库不提供 Apple 开发者映像、证书、已签名个性化材料、NekoDrop 本体或网卡驱动。若有权使用与本版匹配的开发资源，将以下六个文件放到仓库根目录下的 `.private/ddi/`。

- `BuildManifest.plist`、`Image.dmg`
- `Image.dmg.cryptex_info`、`Image.dmg.root_hash`、`Image.dmg.trustcache`
- `AppleIncRootCertificate.cer`

[本地校验脚本](scripts/ddi-assets.ps1)和[运行时检查](tests/Device/ddi/src/bundle.rs)固定了适用资源及摘要。文件缺失或不匹配时，请停止打包并核对来源。不要跳过校验。打包命令会把本地资源复制到 `dist/`，**请勿把该目录或安装包推送到公开仓库**。

```powershell
./build.ps1 -Task Package
```

## 连接与使用

1. 让两端连接同一个可信的个人网络，保持解锁。iPhone 需已开启开发者模式，并能看到「设置 → 开发者 → 配对的电脑」。
2. 在下表中选择一种入口。插件与独立版各自保留设置和配对，同时只运行一种同步模式。
3. 开启「配对并同步」，在手机选择对应电脑，在手机输入 Windows 显示的配对码。只在自己的设备间完成配对。
4. 显示连接成功后，先用无隐私样本测试。验证附件时选择支持附件的应用或 Windows 资源管理器，在两分钟内粘贴。记事本只会接收纯文字。

| 入口 | 使用方法 |
| --- | --- |
| 原版 NekoDrop | 从「设置 → 插件商店 → 从文件安装」选择生成的 `.nekoplugin` 文件。同步文件还需开启「双向同步文件」，启动同一次构建生成的 `NekoClipFiles-0.9.4.exe` |
| 独立版 | 解压 `NekoClip-0.9.4-Desktop-x64.zip`，保留完整目录，普通用户运行 `NekoClipDesktop.exe`。确认当前网络后启用。文件功能由内置组件提供 |

## 隐私、授权和停用

- 开发配对的权限范围大于剪贴板同步。首次启用请阅读手机和 Windows 上的提示。签名流程按需向 Apple 提交设备个性化签名所需信息。剪贴板内容走本地设备连接。
- 程序会跳过可识别的私密格式。应用未标记的密码、验证码、链接参数、截图、附件及其元数据仍可能传给对端。处理这类内容前请暂停。
- 暂停或关闭同步后，请保持原网络和两端解锁，等临时映像卸载确认后再退出或升级。若有待复核提示，保留配对和回执，以原入口重开执行恢复。关闭同步时保留配对，永久撤销可在 iPhone 配对列表移除对应电脑。
- 报告问题请提供版本、方向、应用类型、脱敏错误和合成复现步骤。不要提交配对码、设备标识、实际剪贴板内容、日志全量转储或开发资源。

## 代码导航

- [双向会话](standalone/src/session.rs)和[Windows 剪贴板桥接](standalone/src/bridge.rs)
- [富文本筛选](standalone/src/rich.rs)、[格式转换](standalone/src/markup.rs)和[按需取用](standalone/src/demand.rs)
- [文件通道](standalone/src/file_link.rs)和[Windows 文件助手](standalone/helper/)
- [无线开发配对](tests/Device/wifi/src/)、[开发映像校验](tests/Device/ddi/src/)和[恢复流程](transport/wireless/src/recovery.rs)
- [双端模拟](standalone/src/station.rs)和[文件对象测试](standalone/helper/object_tests.cpp)

## 来源与许可

本仓库由 0.9.4 源码归档整理而来，保留正式同步逻辑。公开版调整了目录和构建脚本，省略仅供本地真机诊断的入口、历史报告、设备记录和安装资源。源码采用 [GPL-2.0-only](LICENSE)。第三方许可见[依赖声明](licenses/DEVICE_DEPENDENCIES.txt)、[idevice 许可](licenses/device/idevice.txt)及[使用说明](standalone/NOTICE.txt)。本许可不覆盖 Apple 或其他项目的独立资源。

本项目使用 [idevice 0.1.68](https://crates.io/crates/idevice/0.1.68)，以 [NekoDrop](https://github.com/zheznanohana/nekodrop) 作为可选的原版插件宿主。备忘录格式名称参考 [Pasteboard Viewer](https://github.com/sindresorhus/Pasteboard-Viewer/blob/main/Pasteboard%20Viewer/Pasteboard.swift) 的公开对应关系，未合并其实现。NekoClip 是独立社区项目。
