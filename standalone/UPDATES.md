# AirClip 独立版自动更新

## 安装独立版

从[正式发布页](https://github.com/Hi-Simon/AirClip/releases/latest)下载 `AirClip-0.9.9-Desktop-Setup-x64.exe`。默认安装到 `%LOCALAPPDATA%\Programs\AirClip`。从开始菜单打开「AirClip 独立版」或运行安装目录里的 `AirClip.exe`。安装时无需下载源代码或手动打开 `.nku`。

**从 0.9.8 升级**　已在运行旧版时，从右上角「更新」或托盘「版本与更新」检查并下载，等就绪后重启安装。无需卸载或重新配对。升级后，作者、更新、反馈、许可和支持入口都在「关于」中。

**0.9.11 独立版**支持保留已确认的开发者映像。升级时会断开剪贴板连接，更新程序只检查本机记录，不要求手机在线。重新启动后，只有同步开启且两端解锁、可信网络就绪时才核实手机。手机重启或映像已消失会触发按需重载。

需要重新安装时，从托盘退出，再用 Windows「已安装的应用」卸载。存在映像记录时请在同一可信网络解锁手机。无法完成核实时保留本机安装与配对。旧版通过自动更新切换后，使用 Windows 中的卸载入口可执行新版清理。直接运行旧安装目录中的旧卸载器可能跳过清理。0.9.10 及更早版本首次升级仍按旧版规则处理。

## 核对下载

在[发行页](https://github.com/Hi-Simon/AirClip/releases/tag/v0.9.9)下载对应的 .sha256 文件，与安装包放在同一文件夹。打开这个目录的 PowerShell，核对下载是否完整。

~~~powershell
$name = 'AirClip-0.9.9-Desktop-Setup-x64.exe'
$expected = (Get-Content -LiteralPath "$name.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $name -Algorithm SHA256).Hash -ne $expected) {
    throw '安装包摘要不一致，请勿运行'
}
'安装包 SHA-256 匹配'
~~~

同一发行页的校验文件用于核对下载内容。应用内更新还会用内置公钥验证签名，手动下载的安装包没有 Windows Authenticode 签名。

## 日常使用

| 入口或状态 | 程序行为 |
|---|---|
| 主窗口右上角「关于」、托盘右键「关于 AirClip」 | 查看安装版本、最近状态、是否自动检查，以及下载和重启入口 |
| 自动检查并下载更新（默认开） | 程序启动约 18 秒后检查是否到期。成功检查后 24 小时内不重复请求，失败后约 2 小时再试。运行期间按两小时的窗口计时器判断是否到期。关机或应用退出期间不检查 |
| 检查更新 | 忽略检查间隔，只下载高于当前版本的正式包。若有更新，下载完成后可稍后安装 |
| 重启安装 | 先完成文件粘贴。停止设备会话，保留已确认的映像和配对，再切换版本 |
| 已就绪 | 保持自动更新开启时，下次启动在加载同步核心前安装。通过登录项启动时回到托盘。不会为了下载完成而强制中断正在进行的同步 |
| 关闭自动更新 | 停止后续自动请求和自动安装。已在执行的网络调用到达取消点后停止，已下载的有效包仍可手动安装 |
| 映像加载中断或记录无法验证 | 推迟安装。回到可信网络，开启同步，解锁 iPhone 等待核实。请保留配对与回执 |

更新请求使用 [GitHub 正式发布链接](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases)。检查入口为 [Hi-Simon/AirClip 的最新发布](https://github.com/Hi-Simon/AirClip/releases/latest)，无需登录或令牌。GitHub 可见正常 HTTPS 请求的来源 IP、客户端标识、路径及所需的版本和平台。请求不携带配对文件、手机标识、剪贴板、Windows 用户名或局域网名称。检查不依赖手机连接。

## 安装与恢复

```mermaid
flowchart LR
    A[检查版本] --> B{高于本机}
    B -->|否| C[继续运行]
    B -->|是| D[下载临时包并验签]
    D --> E[登记待更新文件]
    E --> F{启动或确认重启}
    F -->|记录未确认| C
    F -->|可安全退出| G[临时更新进程再次验签]
    G --> H[解压校验并备份旧文件]
    H --> I[逐项替换 主程序最后]
    I --> J{新程序自检}
    J -->|通过| K[重启新版]
    J -->|失败| L[逆序恢复并启动旧版]
```

- 常驻部分使用主窗口计时器。只在检查和下载时短暂创建一条工作线程，窗口未运行时没有计划任务、服务或守护程序。临时更新副本独占应用实例，只在安装时运行。新版本以隐藏自检模式创建原生窗口并返回版本码，期间不加载用户配置或连接手机。
- 全新安装使用 `%LOCALAPPDATA%\AirClip\Desktop\v1`。同一 Windows 用户已有独立版配置时沿用原数据目录，不搬移配对文件。单独的 `updates-v1.cfg` 只存更新开关和下次检查时间。更新检查不需要解密设备身份。卸载保留用户数据。
- 更新临时文件只出现在安装目录下带有所有权标记的 `.airclip-update`。只使用预定的文件名。程序拒绝目录链接、远程盘、移动盘、缺损发行目录和不认识的暂存文件。程序目录应由当前账户控制。
- 下载不完整、签名或版本不一致时保留旧程序。安装时先验证和解压，再备份，最后使用同一卷内的逐文件改名。替换失败或自检失败会尝试恢复已替换的全部成员，并阻止同一失败版本反复自动重启。确认磁盘空间、权限或占用问题解决后可再手动检查。
- 多文件替换无法提供整目录断电原子性。若遇突然断电、回滚受阻或提示无法恢复，请保留 `.airclip-update` 中的 `old-*`，将经过核对的完整发行包安装到新目录。不要删除个人数据或使用其他人的配对。程序只复核自检范围，无法保证日后运行或手机互通没有回归。
- 更新包仅更换主程序、请先阅读、许可证、声明和三份依赖许可。安装器、卸载器、签名密钥、Apple 映像和驱动都不在自动更新包内。若未来改变安装布局或签名信任根，需要兼容过渡或重新手动安装。

## 维护者发布步骤

1. 在 `standalone/Cargo.toml` 更新三段版本号及锁文件，更新面向用户的说明和历史。版本的每段范围为 0 到 999，不能有多余的前导零。验证脚本、安装器和输出文件名采用清单中的版本。请沿用既有公钥。
2. 按 [构建和验证说明](../docs/BUILD.md) 完成主体、安装器和源码构建。普通贡献者可以构建、执行离线更新实验和复核包，不需要维护者私钥。
3. 使用维护者的原 Windows 用户在仓库工作区运行以下命令。签名前检查发布目录、依赖和二进制，确认准备公开的源码对应同一版。更新包只在本地生成。

```powershell
& ./standalone/update/sign.ps1
& ./standalone/update/sign.ps1 -VerifyOnly
cargo test --offline --locked --manifest-path ./standalone/Cargo.toml --lib -- --exact desktop::update::tests::signed_release_matches_every_packaged_file --ignored
```

4. 发布到同一 GitHub 仓库时，先创建草稿并上传签名更新包、安装器、相应源码以及三份校验文件。示例标签为 `v0.9.9`，对应更新附件必须准确命名为 `AirClip-0.9.9-Desktop-x64.nku`。核对后再发布为 Latest 正式版。GitHub 自动生成的源码归档或单独的 Setup 无法触发更新。客户端只接受形如 `v主版本.次版本.修订号` 的正式标签。
5. 在对应版本的构建目录运行以下联网验证。第一项获取最新发布及安装包校验文件，第二项核对同版本不重复下载，再使用临时目录模拟较低版本下载更新，验签后逐字节比对本地包。两项均不执行网络下载的程序。

```powershell
cargo test --offline --locked --manifest-path ./standalone/Cargo.toml --lib -- --exact desktop::update::github::tests::public_github --ignored --nocapture
cargo test --offline --locked --manifest-path ./standalone/Cargo.toml --lib -- --exact desktop::update::tests::published_update_matches_local_bundle --ignored --nocapture
```

## 信任与维护

- 仅允许公开仓库的规范标签。下载地址由程序按版本生成。WinHTTP 保持系统 TLS 证书检查，禁止自动跳转、身份验证和 Cookie，只允许 HTTPS 跳转到列出的 GitHub 附件域名。遇到未识别的镜像、新域名或跳转则停止。
- 更新包以 `AirClip/desktop/windows-x64/stable/1` 加换行开头，接三个小端 32 位版本字段、压缩长度、压缩体 SHA-256、七个成员各自的长度和 SHA-256。头部签名采用 ECDSA P-256、SHA-256 和 [P1363 固定宽度格式](https://learn.microsoft.com/en-us/dotnet/api/system.security.cryptography.dsasignatureformat)。随后是 64 字节签名及 zlib 数据。程序用 ring 复核，先验签和压缩体摘要，再按固定顺序限长解压。包与展开成员总量各不超过 32 MiB，此限制只针对程序更新。
- 公钥位于 [publisher.pub](update/publisher.pub)。维护者私钥由 [Windows 当前用户 DPAPI](https://learn.microsoft.com/en-us/dotnet/api/system.security.cryptography.protecteddata.protect) 保护，单独保存在项目之外的本机用户目录中。请勿把该目录放进仓库、构建包或公开附件。其他同用户进程也可能访问密钥，应保护本机账户和构建环境。私钥不可用时不能继续签发旧客户端信任的包。只复制该加密文件到另一账户不足以恢复身份。
- `issuer.ps1 -Initialize` 只用于创建全新项目身份，检测到公钥或密钥文件时拒绝覆盖。常规发布不运行初始化。签名用于程序内验包，不代表 Windows Authenticode 代码签名。首次安装仍需独立确认分发来源。
- 实现见 [协调与偏好](src/desktop/update.rs)、[GitHub 请求](src/desktop/update/github.rs)、[签名和解压](src/desktop/update/package.rs)、[文件保护](src/desktop/update/storage.rs)、[替换与回滚](src/desktop/update/install.rs)。[离线跨进程验证](update/check.ps1) 使用一次性密钥和本地 HTTP 响应替身，无法给正式版本发行更新。
