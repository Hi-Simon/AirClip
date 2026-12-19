# 从源码构建 NekoClip 0.9.4

普通用户可直接下载安装程序。以下内容适用于修改代码、复核测试或自行生成原版 NekoDrop 插件的人。安装器构建和离线测试都不需要 iPhone、Apple 开发资源或 NekoDrop。

## 构建环境

- Windows 11 x64，普通用户的交互桌面。请从 x64 开发者 PowerShell 启动 PowerShell 7.4 或更高版本。
- Git、带 Windows SDK 与 C++ 桌面工具的 Visual Studio，以及 Rust stable MSVC 和 Clippy。本次验证使用 Rust 1.100.1。
- 构建安装程序时还需系统 .NET Framework 4.8 的 x64 C# 编译器和 [NSIS 3.13](https://nsis.sourceforge.io/Download)。选用其 Bin 目录下的 makensis.exe。构建时只用现有工具，不安装服务。
- 若当前终端找不到 cl.exe，可将 `NC_VSDEV` 环境变量指向 Visual Studio 的 `Common7/Tools/Launch-VsDevShell.ps1`。从下述标签或对应源码压缩包的 NekoClip 根目录开始。

```powershell
git clone --branch v0.9.4-desktop.3 --single-branch https://github.com/Hi-Simon/NekoClip.git
Set-Location NekoClip
./build.ps1 -Task Test -FetchDependencies
./build.ps1 -Task Test
./build.ps1 -Task Build
```

第一条测试命令允许下载固定的 Rust 依赖，后两步使用已有缓存。校验 [idevice 0.1.68](https://crates.io/crates/idevice/0.1.68) 原包后，[准备脚本](../scripts/wifi-dependency.ps1)在项目内应用五处握手校验改动并复核文件树，保留 Cargo 缓存中的原始依赖。构建同时执行独立版及插件文件对象测试。

两种入口产物位于 `target/static-094/x86_64-pc-windows-msvc/release/`。文件助手和两个文件对象测试程序位于 `target/files-094/`。程序使用静态运行库，[编译脚本](../standalone/release.ps1)重映射构建机路径。不同的编译器、SDK 及封装时间可能影响产物字节。

## 公开独立安装版

```powershell
./installer/build.ps1 -MakeNSIS 'C:\Tools\nsis-3.13\Bin\makensis.exe'
./installer/test.ps1
./installer/test-download.ps1
```

[构建脚本](../installer/build.ps1)生成图标、固定校验表和引导程序，[NSIS 脚本](../installer/Setup.nsi)从允许的文件清单打包。输出为 `dist/NekoClip-0.9.4-desktop.3-Setup-x64.exe` 及其 SHA-256。安装器只包含独立程序、资源向导、说明与许可，不读开发者映像。安装时用普通用户权限。

[离线验收](../installer/test.ps1)将程序静默安装到 `target/setup-tests/` 内单独生成的空目录，依次核对解包摘要、未提供资源的处理、异常 ZIP、外来文件保护、复装及卸载。可指定 `-ResourceSource` 导入[本机已有材料](LOCAL-RESOURCES.md)，或通过 `-PreviousInstaller` 对照同版本的另一份可信安装构建。验收不启动同步。

[下载逻辑测试](../installer/test-download.ps1)使用六份合成数据，单独编译测试入口，检查地址、响应长度、错误处理、取消、内容摘要、崩溃恢复和互斥。它不会访问真实下载站点或写入安装目录。

需要单独验证[旧版 Cryptex 预下载向导](LOCAL-RESOURCES.md)时，请先确认资源使用权，在空白测试环境运行 `./installer/test.ps1 -Online`。它会访问固定的 GitHub 或 Apple 地址，下载约 17.21 MiB，校验并复测缓存，最后复装和卸载。该参数不能与本地导入或旧版对照参数并用。测试只为本次进程设置隔离目录，不运行客户端。启动器也提供 `--prepare-resources` 命令，在当前安装目录中明确发起下载及修复，退出码 0 表示已就绪，12 表示传输错误，13 表示校验或路径异常，8 表示其他错误。`--verify` 只做本地检查。

### 验证自动选择和下载

日常单测只使用合成数据。要验证两种真实映像，先确认有权使用这些开发资源，指定全新的测试目录，按顺序运行以下命令。第一条测试显式联网下载两类公开文件，合计约 34 MiB，不连接手机或申请签名。后两条在本地验证硬件匹配、请求字段、损坏修复和缓存切换。Cargo 的 `--offline` 只约束依赖解析。

```powershell
$env:NC_ASSET_LAB = Join-Path $PWD 'target/NekoClip-asset-test'
[void][IO.Directory]::CreateDirectory($env:NC_ASSET_LAB)
$tests = @(
    'images::tests::live_pinned_assets',
    'device::personalized::tests::check_catalog_identities_offline',
    'images::tests::verify_routing_and_repair_offline'
)
foreach ($test in $tests) {
    cargo test --locked --offline --manifest-path ./standalone/Cargo.toml --lib -- $test --ignored --exact --test-threads=1
    if ($LASTEXITCODE) { throw $test }
}
```

更新资源时要同时核对[资源表](../tests/Device/ddi/src/catalog.rs)、[旧资源导入表](../scripts/ddi-assets.ps1)、资源向导、回执兼容性与本地校验用例。性能测试另见[测试条件及脚本](PERFORMANCE.md)。

## 完整对应源码

GitHub 自动生成的 Source code 包只包含项目 Git 树。发布页另附 [corresponding-source.zip](https://github.com/Hi-Simon/NekoClip/releases/download/v0.9.4-desktop.3/NekoClip-0.9.4-desktop.3-corresponding-source.zip)，包含同一提交、构建和安装脚本、补丁，以及 Windows x64 使用的 149 个原始依赖源码包。可以将其中的 `third-party/idevice-0.1.68.crate` 放到 `.tools/`。其余源码按 Cargo 的 crate 格式保存，可用 tar 解包审查。完全离线编译还需本机备好 Cargo 索引和缓存、Windows SDK、编译器及 NSIS。

```powershell
# 在对应源码包的 NekoClip 文件夹核验依赖
Get-Content -LiteralPath ./third-party/SHA256SUMS.txt | ForEach-Object {
    $sha, $name = $_ -split '  ', 2
    if ($name -notmatch '^[A-Za-z0-9_+.\-]+\.crate$') { throw '文件名异常' }
    if ((Get-FileHash -LiteralPath "./third-party/$name").Hash -cne $sha) { throw $name }
}
```

要生成分发归档，在完成构建且工作区干净的 Git 仓库运行 `./installer/source.ps1`。脚本按当前提交归档，检查锁文件、Windows 目标依赖与原包摘要，再回读 ZIP 中每一份依赖。发布时逐项选择公开安装器、完整对应源码及二者的校验文件。不要批量上传 dist。

## 仅供本机的插件与便携包

默认打包不再依赖本机已有开发资源。独立版和插件复用同一套设备识别、下载和校验逻辑。

```powershell
./build.ps1 -Task Package
./standalone/package.ps1 -VerifyOnly
```

原版 NekoDrop 3.2.0 中进入「设置 → 插件商店 → 从文件安装」，选择生成的 `.nekoplugin`。传文件时再开启「双向同步文件」和同一次构建的 `NekoClipFiles-0.9.4.exe`。助手绑定插件程序摘要，混用另一次构建会失败。便携包解压后请保留目录结构，用普通用户运行 NekoClipDesktop.exe。插件与独立版各自保存授权，同时仅运行一种同步模式。

### 插件沙箱无法连接资源站点时

本机的普通 Windows 进程下载成功，隔离插件的联网试验出现过 [WinHTTP 12002 超时](https://learn.microsoft.com/en-us/windows/win32/winhttp/error-messages)。这项结果与网络环境有关。若有相同情况，完成上述默认打包后，可为自己的电脑生成含双映像的本机包。只在确认有权使用时选择以下一种方式。

```powershell
# 用普通用户进程按需下载，校验并组装
./standalone/offline-plugin.ps1 -Download
# 或者直接复用上方验收目录中的两套已验证文件
./standalone/offline-plugin.ps1 -Cache "$env:NC_ASSET_LAB/DeveloperImages"
```

额外生成 `dist/NekoClip-0.9.4-LocalImages.nekoplugin`，配套文件助手与普通包一致。额外包只供本人本机使用，包含 Apple 文件，请勿发布、转发或上传。它免去插件首次下载，设备仍可能需要 Apple 个性化签名，不代表手机可以完全离线激活。
