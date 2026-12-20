# 从源码构建 Windows x64 独立版

[返回主页](../README.md) · [测试记录](PERFORMANCE.md) · [升级与验签](../standalone/UPDATES.md)

## 准备环境

在普通用户权限的 Visual Studio 开发者 PowerShell 中运行。项目需要 PowerShell 7.4 以上、Git、Rust Stable 的 `x86_64-pc-windows-msvc` 工具链、Clippy、MSVC C++ 桌面组件、Windows SDK 和系统 tar。发布检查使用 Rust 1.100.1 与 PowerShell 7.6.9。只构建应用和测试时不需要 NSIS、iPhone、Apple 映像或任何签名私钥。

使用 [0.9.10 对应源码](https://github.com/Hi-Simon/AirClip/releases/download/v0.9.10/AirClip-0.9.10-Desktop-source.zip) 时，解压后在含有 `build.ps1` 的 `AirClip` 目录执行。也可以直接获取标签。

```powershell
git clone --branch v0.9.10 --depth 1 https://github.com/Hi-Simon/AirClip.git
Set-Location AirClip
rustup target add x86_64-pc-windows-msvc
rustup component add clippy rustfmt
./build.ps1 -Task Test -FetchDependencies
```

首次加 `-FetchDependencies` 允许下载固定的 idevice 源码以及 Cargo.lock 中 Windows 目标所需的依赖。项目会对 idevice 0.1.68 归档校验 SHA-256，在项目内 `.tools` 下创建构建副本并应用[无线连接与发送缓冲区补丁](../scripts/wifi-dependency.ps1)。不要直接修改生成目录。Cargo 缓存、索引和归档准备好后可离线重复构建。

## 构建与回归

```powershell
./build.ps1 -Task Test
./build.ps1 -Task Build
./standalone/desktop-package.ps1 -VerifyOnly
./standalone/check-about.ps1
./standalone/update/check.ps1
```

- `Test` 执行 Clippy、库测试和合成的独立版收发回放。标记为忽略的项目另有条件，例如公开联网、交互式桌面、指定资源或签名发行包。
- `Build` 只构建桌面入口，程序在 `dist/AirClip-0.9.10-Desktop-Auto/AirClip.exe`。请保留同目录的声明和 `licenses`。首次运行前请阅读[使用须知](../standalone/START.txt)。
- `check-about.ps1` 使用隐藏窗口与模拟状态，检查主面板和托盘进入「关于」的路径、窗口尺寸、键盘操作、更新入口、外部链接、四档缩放和 50 轮往返后的资源释放。测试不会打开外部页面或连接手机。
- `check.ps1` 在测试目录创建一次性密钥和两个虚构版本，离线回放更新与回滚。回放程序使用独立的实例锁和模拟设置，可以保留在用的正式版。这个测试不会签发正式更新或连接手机。

图标来自 [AirClip 矢量原稿](airclip.svg)。正式构建在编译机用 PowerShell 7、WPF 和 Windows SDK 的 `rc.exe` 生成九档 ICO、预览 PNG 和版本资源，产物位于 `target/static-0910/art/`。直接执行 `cargo build` 会使用调试图标。运行发行版时无需加载 WPF。发布新版本时一起更新[版本徽章](badges/version.svg)和安装链接。

需要生成安装包时，请使用 NSIS 3.13 官方发行版。在 PowerShell 为 `AIRCLIP_NSIS` 设置其 `Bin\makensis.exe` 的路径，或把该目录加入当前进程的 PATH。脚本核对编译器 SHA-256，不匹配时停止。

```powershell
./build.ps1 -Task Package
./standalone/installer/verify.ps1
```

验证脚本在新的临时子目录运行免注册安装和卸载，不把它加入开始菜单。

在普通 Windows 桌面会话执行 `./standalone/check-tray.ps1 -Rounds 50 -IdleSeconds 120` 可以复核已打包程序的托盘启停和空闲资源。它只使用 `--check-tray` 隔离入口，不读取个人配对、不连接手机，也不启动自动更新计时器。测试期间托盘会短暂出现图标。

## 关于页的可选二维码

普通源码构建没有个人收款资源，「支持作者」不提供展开操作。生成作者版时，只在构建进程中将 `AIRCLIP_SUPPORT_DIR` 设为仓库外的本地目录。目录内需要同时提供 `airclip-wechat.jpg.b64` 和 `airclip-alipay.jpg.b64`，分别是正方形 JPEG 的标准 Base64 文本。建议先移除照片元数据。文件不会被放入 Git，生成的程序包含两张可被提取的公开图片。

运行 `./standalone/check-about.ps1 -View preview` 打开本地交互预览。预览关闭了同步、更新和外链。点击右上角的「关于」在主窗口切换页面，点击「支持作者」展开二维码。按 Esc 收起，再按 Esc 返回。`-View home`、`-View default` 和 `-View expanded-default` 分别用于核对主面板、关于页及展开状态。发布前请核对左右两码的收款方及来源。程序只从自身资源读取，不下载或替换二维码。

## 发行包与来源

- 项目采用 [GPL-2.0-only](../LICENSE) 和[针对 ring 0.17.14 的链接例外](../LINKING-EXCEPTION.txt)。编译时对 Windows 目标依赖与[许可清单](../licenses/DESKTOP_DEPENDENCIES.txt)进行比对。
- 维护者在已提交、无未提交改动的仓库中执行 `./scripts/source.ps1`。它只提取 Git 提交里的文件，并把固定校验值的 Windows 依赖原始 `.crate` 包和 `SHA256SUMS.txt` 附在 `third-party` 下。补丁在脚本中公开。GitHub 默认生成的 Source code 归档只有仓库内容。依赖源码归档不等于完整的离线工具链或 Cargo 索引。
- 更新包签名与安装器分离。只有发布者可以生成已安装客户端会接受的 `.nku`。自行编译不会生成维护者签名，编译路径、工具链和链接元数据等因素可能使本地二进制摘要不同。发行页的校验文件对应公开附件。
- 更新包验签使用[公开验证密钥](../standalone/update/publisher.pub)。[发布与故障恢复](../standalone/UPDATES.md)列出版本、签名和附件要求。禁止提交设备身份、个人配置、映像、私钥、运行历史和本地生成目录。

## 代码位置

| 功能 | 入口 |
| --- | --- |
| 原生窗口、托盘和登录启动 | [desktop.cpp](../standalone/src/desktop.cpp) 和 [desktop.rs](../standalone/src/desktop.rs) |
| 关于、作者和应用图标 | [about.h](../standalone/src/desktop/about.h) 和 [构建工具](../standalone/art) |
| 更新状态、网络、校验与替换 | [update.rs](../standalone/src/desktop/update.rs) 和 [更新模块](../standalone/src/desktop/update) |
| 配对、资源和恢复 | [enroll.rs](../standalone/src/enroll.rs)、[images.rs](../standalone/src/images.rs)、[无线链路](../transport/wireless/src) |
| 文字、内嵌图与附件 | [rich.rs](../standalone/src/rich.rs)、[webarchive.rs](../standalone/src/webarchive.rs)、[文件提供器](../standalone/helper) |
| 测试复用的设备代码 | [设备资源](../tests/Device/ddi/src)、[局域网发现](../tests/Device/wifi/src) |
