# 桌面应用的自动升级（先做 Windows 与 Linux）

> **状态**（2026-12-15）：规划，没有开始。没有代码，没有 CI 改动。  
> **范围**：`apps/zycode-app`（桌面应用）和它带的 `zycode-daemon`、`zycode-agent`。不含 `zypi`、VS Code 插件和 `pi-rust`。  
> **决策**：已定，桌面应用的自动升级先做 Windows 与 Linux；macOS 后做，因为 Apple 开发者账号要付费购买（用户，2026-12-15）。要不要购买 Apple 开发者账号，用户没有定。  
> **上级文档**：[路线图](2026-11-25-zycode-refactor-and-roadmap.md) Phase 1 正式交付第 4 项「分发与签名基建」。

## 1. 目标

1. Windows x86_64 与 Linux x86_64 上的桌面应用自己发现新版本，下载，校验，替换，重启。
2. 用户不用再去 GitHub Releases 或 `dl.zycode.dev` 手动下载。
3. 升级不打断正在运行的 agent turn，也不丢掉待处理的审批。
4. 只安装用我们的密钥签过名的版本。

不在本文范围内：

- macOS 的自动升级（见 §8）。
- NSH 的 OTA 包（`.nshpkg`，只换 TSX 代码，不换程序）。
- 增量补丁（`nsh update-manifest --previous`）。第一版只下载完整的包。
- `zypi` 的自动升级。这一项另有决定：不做（用户，2026-11-02，见 `docs/PLAN/PLAN-RUST-AGENT-RUNTIME-REMOVAL.md` D.7）。本文不改那项决定。

## 2. 现状（2026-12-15，`ea511bc`）

- 桌面应用从 1.3.0 起以 alpha 版发布：`zycode-desktop-linux-x86_64-<version>.tar.gz`、`zycode-desktop-windows-x86_64-<version>-setup.exe`、`zycode-desktop-macos-arm64-<version>.tar.gz`。用户手动下载。
- 构建：`.github/workflows/desktop-app.yml`。它先运行 `nsh package`，再把 `zycode-daemon` 与 `zycode-agent`（PyInstaller one-folder，带 `_internal/`）复制进应用目录，然后打包。
  - Linux：`tar.gz`，顶层是一个目录 `zycode/`。
  - Windows：用 `nsh package` 写出的 `zycode.iss` 重新编译 Inno Setup 安装程序。`nsh package` 产出的便携 `zycode.zip` 被删掉，因为它没有 daemon 与 agent。
- 发布：`packaging/desktop/attach_release.sh` 把三个文件传到 GitHub Release，再用固定名字覆盖到 Cloudflare R2（`dl.zycode.dev`，只留最新版）。
- 签名：Windows 没有 Authenticode 签名。macOS 只有 ad-hoc 签名（`codesign --sign -`），没有 Developer ID，没有公证。
- `apps/zycode-app/nsh.json` 没有 `"updater"` 一项。代码里没有检查更新的逻辑。
- `zycode-client` 握手时只比较 `protocol_version`（`crates/zycode-client/src/discovery.rs` 的 `discover_or_spawn`）。协议版本相同时，新版应用会继续用旧版 daemon。路线图 §3.2.2 第 5 条写了「应用升级带来新版 daemon 二进制时发送 `zycode/daemon/drain_and_restart`」，代码还没有做这一条。

## 3. NSH 提供什么

本节的事实来自 `nsh-updater` 0.7.2 的源码（crates.io）和 NSH v0.7.2 的 `docs/dev/updater.md`、`crates/nsh-cli/src/windows.rs`。这些是读源码得到的，没有运行。项目现在锁定 NSH v0.7.2；`nsh-updater` 0.7.2 已经有下面的全部功能，所以第一版不需要升级 NSH。

| 项 | NSH v0.7.2 的行为 |
|---|---|
| 配置 | `nsh.json` 的 `"updater"`：`github`（`owner/repo`）或 `url`（自己的主机），二选一；`publicKey`；可选 `channels`。`nsh package` 检查它，并把它写进应用的 `assets/nsh-updater.json` |
| 清单 | `latest.json`：`id`、`version`、`notes`，`platforms` 按 `<os>-<arch>` 列出包（`linux-x86_64`、`windows-x86_64`、`macos-aarch64`），每个包有 `url`、`sha256`、`size`。`nsh update-manifest` 生成它 |
| 签名 | Ed25519。`nsh keygen` 生成密钥对。`latest.json.sig` 是清单的分离签名。用 `url` 时必须有 `publicKey`；用 `github` 时，设了 `publicKey` 就拒绝没有签名的清单 |
| 版本比较 | semver。清单的版本不高于运行中的版本时，不提供升级。所以签过名的旧清单不能让应用降级 |
| 平台缺项 | 清单里没有本机平台时，不提供升级（不报错） |
| 包的名字 | `nsh update-manifest` 只接受 `<name>-<version>-<os>-<arch>.tar.gz` 或 `.zip`，例如 `zycode-1.7.0-windows-x86_64.zip` |
| 下载 | 用平台自己的 HTTP 栈，可以断点续传，校验大小与 SHA-256。桌面上 TLS 用 webpki 根证书（NSH issue #914） |
| 安装 | 把包解到应用旁边，检查，再替换。Linux：两次 rename 换掉整个目录。Windows：运行中的目录不能 rename，所以逐项 rename；失败时撤销；还在使用的旧文件在下次启动时删除 |
| Inno Setup | Windows 上替换时保留 Inno Setup 卸载程序的文件（`unins000.exe` 等），所以「设置 › 应用」里的卸载入口仍然能用 |
| 安装位置 | `nsh package` 写的 `zycode.iss` 有 `PrivilegesRequired=lowest`，默认装到当前用户的目录，用户能写，所以能自己替换。装在用户不能写的目录时，`can_install` 为假，应用只能给出下载链接 |
| JS 接口 | `nsh/updater`：`checkForUpdate`、`downloadUpdate`、`installAndRestart`、`installOnQuit`。`nsh-base` 有更新提示组件（`updater_prompt`） |
| 重启 | `installAndRestart`：替换后退出，新版在旧进程退出后启动。`installOnQuit`：现在解包并检查，退出时再替换 |

## 4. 设计

### 4.1 更新源

`nsh.json` 的 `"updater"` 只能有一个默认源。两个选项：

| 选项 | 好处 | 代价 |
|---|---|---|
| A. `url`：`dl.zycode.dev` 上的 `latest.json`（推荐） | 用户已经从 `dl.zycode.dev` 下载应用；能访问它的用户就能升级。R2 已经是「只留最新版」的镜像 | 发布脚本要多传清单、签名和按版本命名的包。R2 的 secret 在 CI 里是可选的：没有配置时，这一版就没有升级 |
| B. `github`：`releases/latest/download/latest.json` | 不用另外上传；GitHub 自己管「最新版」 | 有些地区访问 GitHub 下载慢或不稳定 |

推荐 A。这一项要用户决定（§9 第 1 条）。

选 A 时的规则：

1. 包按版本命名，传到 `desktop/update/zycode-<version>-<os>-<arch>.<ext>`。不覆盖旧版本的包，所以正在下载旧版本的客户端不会读到别的文件。
2. 先传包，再传 `latest.json` 与 `latest.json.sig`。
3. 清单与签名不能一起原子地换掉。客户端读到一新一旧时签名不对：应用记日志，不打扰用户，下次再检查。

### 4.2 签名密钥

1. 用户在自己的机器上运行 `nsh keygen`，得到公钥与私钥。
2. 公钥写进 `apps/zycode-app/nsh.json` 的 `"updater"."publicKey"`。公钥可以提交。
3. 私钥放进 GitHub Actions secret（名字待定，例如 `NSH_UPDATER_KEY`）。私钥不能提交，也不能写进日志。
4. 私钥另外离线备份。私钥丢了，已经安装的应用就再也收不到升级，用户只能手动重新安装。私钥泄露时，拿到私钥又能改 `dl.zycode.dev` 的人可以推送任意程序。
5. 换密钥要发一个用旧密钥签名、带新公钥的版本。

Ed25519 清单签名与 Windows Authenticode、Apple Developer ID 无关。自动升级只要求清单签名，不要求付费证书。

### 4.3 发布流水线

在 `desktop-app.yml` 与 `release.yml` 里：

1. `nsh.json` 加上 `"updater"`，这样 `nsh package` 把 `assets/nsh-updater.json` 写进应用。
2. Linux：在复制 daemon 与 agent 之后，另外打一个 `zycode-<version>-linux-x86_64.tar.gz`（顶层目录 `zycode/`）。内容与现在的 `zycode-desktop-linux-x86_64-<version>.tar.gz` 相同，只是名字不同。
3. Windows：在复制 daemon 与 agent 之后、编译安装程序之前，把应用目录打成 `zycode-<version>-windows-x86_64.zip`（顶层目录 `zycode/`）。安装程序照旧发布，给第一次安装的用户。
4. 在三个平台都构建完之后，用一个 Linux job 运行 `nsh update-manifest`：参数是两个包、`--key`（私钥）、`--notes`（这一版 CHANGELOG 的桌面部分）。清单里不放 macOS（§8）。
5. CI 检查：用公钥验证 `latest.json.sig`；检查每个包只有一个顶层目录，里面有 `zycode` 或 `zycode.exe`、`zycode-daemon`、`zycode-agent`、`assets/nsh-updater.json`。
6. 把包、清单和签名传到 §4.1 选定的源。GitHub Release 也附上这些文件，便于核对。
7. 修复发布（`workflow_dispatch` 带 `tag`）时也要重新生成清单。

### 4.4 应用内的流程

1. 检查：应用启动后检查一次，之后每 6 小时检查一次（建议值，实现时可以改）。设置页有开关「自动检查更新」。检查只发一个 HTTPS 请求到更新源，不发送用户数据；文档要写明这个请求会把用户的 IP 暴露给更新源。
2. 提示：有新版本时显示更新提示：版本号、更新说明，按钮「下载」与「以后」。不在用户没有点按钮时安装。
3. 下载：在后台下载并校验。完成后按钮变成「重启并更新」。
4. 安装前检查 daemon（§4.5）。
5. 安装：用户点「重启并更新」时用 `installAndRestart`。用户直接退出应用时，用 `installOnQuit` 在退出时替换。
6. 失败：显示原因与下载页链接。`can_install` 为假时（例如装在系统目录），只显示下载页链接。

### 4.5 daemon 与 agent

这是 zycode 特有的问题。桌面应用目录里有 `zycode-daemon` 与 `zycode-agent`，而 daemon 是独立进程，关掉窗口后还会运行（路线图 §3.2.2，RM-2）。daemon 运行时总有一个预热的 agent 进程。

- Windows：运行中的 `zycode-daemon.exe` 可以 rename，但 agent 的 `_internal/` 目录里有已加载的 DLL。替换时要 rename 这个目录，预计会失败，整次替换撤销。这一点要在真机上验证（§10）。
- Linux：替换能成功，但旧 daemon 继续运行旧程序。daemon 用 `current_exe()` 找 agent（`crates/zycode-daemon/src/engine.rs`）；旧目录删掉之后，旧 daemon 再启动 agent 会失败。

所以：

1. 替换之前，应用发送 `zycode/daemon/drain_and_restart`，`force: false`。daemon 空闲（没有活跃 turn，没有待处理审批）时退出；不空闲时拒绝。
2. daemon 拒绝时，不替换。提示「agent 任务结束后再更新」，在 turn 结束后再问一次。用户可以选择强制排空，这时要先确认，因为正在运行的 turn 会停止。
3. 新版应用启动后，`discover_or_spawn` 要比较 `daemon_version`：运行中的 daemon 比自己旧时，按上面的规则排空并启动自己的 daemon。只在对方比自己旧时排空，所以 VS Code 自带的 daemon 与桌面应用的 daemon 不会互相反复重启。
4. 这里只用已有的 `zycode/daemon/drain_and_restart`，不加新的协议项。

### 4.6 Windows 的其他细节

- 第一次安装仍用 `setup.exe`。没有 Authenticode 签名时，SmartScreen 会警告，这一点不变。应用自己下载的包不经过浏览器；它会不会触发 SmartScreen，没有验证。
- 自动升级后，「设置 › 应用」里显示的版本号仍是安装时的版本（Inno Setup 写的 `DisplayVersion` 没有改）。可以在升级后由应用改写注册表里的这一项；第一版是否做，实现时定。
- 用户用新的 `setup.exe` 覆盖安装，仍然有效。

### 4.7 Linux 的其他细节

- 用户把 `tar.gz` 解到自己能写的目录（例如 `~/.local/opt/zycode`）时，能自动升级。
- 解到 `/opt` 这类只有 root 能写的目录时，`can_install` 为假，应用只给下载链接。README 的安装说明要写这一点。
- 只有 x86_64。

## 5. 里程碑

| # | 内容 | 谁做 | 验收 |
|---|---|---|---|
| U0 | 生成密钥；私钥放进 GitHub secret 并离线备份；选定更新源（§9） | 用户 | secret 存在；公钥已给出 |
| U1 | 发布流水线：`nsh.json` 的 `"updater"`，两个包，`nsh update-manifest`，签名检查，上传 | Claude / 开发者 | 一次 `workflow_dispatch` 产出能验证的 `latest.json`、`.sig` 和两个包 |
| U2 | `zycode-client`：比较 `daemon_version`，旧 daemon 空闲时排空；升级前的排空检查 | Claude / 开发者 | Rust 单元测试：旧版本空闲时排空，忙时拒绝，新版本不排空 |
| U3 | 应用界面：检查、提示、下载、重启并更新、设置开关、失败提示 | Claude / 开发者 | `nsh test` 无头测试覆盖各个状态 |
| U4 | 真机验证：Windows 10/11 与一台 Linux 桌面，从 N 升到 N+1 | 用户或有真机的人 | 见 §6 |
| U5 | 文档：README 的状态表与安装说明、`web/` 的说明（与 README 一致）、CHANGELOG | Claude / 开发者 | `web/` 与 README 一致 |

U1、U2 可以同时做。U3 依赖 U1 的配置。第一个带自动升级的版本只能做到「能被升级」：用户要先手动装上它，从它的下一版起才能自动升级。

## 6. 退出门禁（Windows 与 Linux）

1. Windows：用 `setup.exe` 装版本 N，自动升级到 N+1；升级后 `zycode.exe`、`zycode-daemon.exe`、`zycode-agent.exe` 都是 N+1；卸载入口仍能用。
2. Windows：升级时有 daemon 与预热 agent 在运行：先排空再替换，或者在 daemon 忙时推迟，不留下半新半旧的目录。
3. Linux：从解压到用户目录的 N 自动升级到 N+1；旧 daemon 被换成新 daemon。
4. 签名错、包的 SHA-256 不对、清单版本不高于当前版本：都不安装。
5. 有活跃 turn 时不替换；turn 结束后能完成升级。
6. 会话文件、`agent.toml`、Project Trust 在升级前后不变（它们在家目录，不在应用目录）。

## 7. 风险

| 风险 | 缓解 |
|---|---|
| Windows 上 `_internal/` 被占用，替换失败 | §4.5 先排空 daemon；U4 真机验证 |
| 私钥丢失或泄露 | §4.2 离线备份；secret 只给发布 job |
| 发出一个坏版本 | 不能降级；发一个更高的修复版本。应用启动失败时用户仍可手动安装 |
| 用户在代理或自签名 CA 的网络里，NSH 的 HTTP 栈连不上 | 失败时给出下载页链接；代理支持没有验证（§10） |
| NSH 还在 1.0 之前，`nsh-updater` 的接口会变 | 锁定 NSH 版本；升级 NSH 时重跑 U4 |

## 8. macOS（推迟）

- 推迟的原因：Apple 开发者账号要付费购买（用户，2026-12-15）。
- 第一版的清单不列 `macos-aarch64`，所以 macOS 版应用检查时得到「没有更新」，不会报错。
- NSH 在 macOS 上用 `codesign --verify --deep --strict` 检查新应用，Gatekeeper 是否接受取决于 Developer ID 签名与公证。只有 ad-hoc 签名时能不能升级，没有验证。
- 有了 Apple Developer ID 之后：在 `desktop-app.yml` 里做 Developer ID 签名与公证，清单加上 `macos-aarch64`，在真机上按 §6 的方法验证。

## 9. 待用户决定

1. 更新源：A（`dl.zycode.dev`，推荐）还是 B（GitHub Releases）。见 §4.1。
2. 自动检查默认开还是关。推荐默认开，只检查，不自动安装。
3. 自动升级（Windows 与 Linux）是否算进 Phase 1 的退出门禁。推荐不算：它不影响 Phase 1 的核心功能。
4. Windows Authenticode 证书要不要买。它也要付费；自动升级不需要它，它只去掉第一次安装时 SmartScreen 的警告。
5. Apple 开发者账号要不要买、什么时候买（§8）。

## 10. 没有验证的事

- 本文所有 NSH 行为都来自读源码，没有在任何平台上运行。
- Windows：替换时 `_internal/` 被占用会怎样；应用下载的包会不会触发 SmartScreen；Windows 10 与 Windows 11 的差别。
- Linux：除 Ubuntu 以外的发行版。
- NSH 的 HTTP 栈是否使用系统代理或 `HTTPS_PROXY`。
- macOS 上只有 ad-hoc 签名时能否升级。
