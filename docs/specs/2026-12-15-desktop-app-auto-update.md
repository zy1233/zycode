# 桌面应用的自动升级（Windows、Linux 与 macOS）

> **状态**（2026-12-30）：已在 1.7.0 发布（2026-12-18）。1.12.0 的 GitHub Release 有 `latest.json` 与 `latest.json.sig`。用户在自己的桌面上从 1.11.0 自动升级到 1.12.0，结果正常（2026-12-30；没有记录是哪个系统，另外两个系统没有检查）。用户已生成密钥，公钥已写进 `nsh.json` 的 `"updater"`，所以从 1.7.0 起，应用检查更新，CI 生成更新包。发布时还要有 GitHub secret `NSH_UPDATER_KEY`（§4.2）；没有它，那一版没有更新。  
> **范围**：`apps/zycode-app`（桌面应用）和它带的 `zycode-daemon`、`zycode-agent`。不含 `zypi`、VS Code 插件和 `pi-rust`。  
> **上级文档**：[路线图](2026-11-25-zycode-refactor-and-roadmap.md) Phase 1 正式交付第 4 项「分发与签名基建」，§7 D7。

## 0. 决策

- 已定，桌面应用要有自动升级（用户，2026-12-15）。
- 已定，Windows、Linux 与 macOS 都要支持。自动升级只用 Ed25519 清单签名，不要求付费证书，与 Apple Developer ID 无关（用户，2026-12-15）。这一条替换了同一天较早的决定「先做 Windows 与 Linux，macOS 后做」。
- 已定，更新源用 `dl.zycode.dev`（用户，2026-12-15）。
- 已定，自动检查默认开启（用户，2026-12-15）。只检查；不在用户没有点按钮时安装。
- 已定，自动升级不算进 Phase 1 的退出门禁（用户，2026-12-15）。
- 已定，不购买 Windows Authenticode 证书（用户，2026-12-15）。
- 已定，签名密钥由用户在自己的机器上用 `nsh keygen` 生成（用户，2026-12-15）。
- 没有定：是否购买 Apple 开发者账号。自动升级不需要它（§8）。

## 1. 目标

1. 三个平台上的桌面应用自己发现新版本，下载，校验，替换，重启：Windows x86_64、Linux x86_64、macOS arm64。
2. 用户不用再去 GitHub Releases 或 `dl.zycode.dev` 手动下载。
3. 升级不打断正在运行的 agent turn，也不丢掉待处理的审批。
4. 只安装用我们的密钥签过名的版本。

不在本文范围内：

- NSH 的 OTA 包（`.nshpkg`，只换 TSX 代码，不换程序）。
- 增量补丁（`nsh update-manifest --previous`）。第一版只下载完整的包。
- macOS x86_64（发布里只有 arm64 的 agent）。
- `zypi` 的自动升级。这一项另有决定：不做（用户，2026-11-02，见 `docs/PLAN/PLAN-RUST-AGENT-RUNTIME-REMOVAL.md` D.7）。本文不改那项决定。

## 2. 开始前的状态（2026-12-15，`ea511bc`）

- 桌面应用从 1.3.0 起以 alpha 版发布：`zycode-desktop-linux-x86_64-<version>.tar.gz`、`zycode-desktop-windows-x86_64-<version>-setup.exe`、`zycode-desktop-macos-arm64-<version>.tar.gz`。用户手动下载。
- 构建：`.github/workflows/desktop-app.yml`。它先运行 `nsh package`，再把 `zycode-daemon` 与 `zycode-agent`（PyInstaller one-folder，带 `_internal/`）复制进应用目录，然后打包。Windows 用 `nsh package` 写出的 `zycode.iss` 重新编译 Inno Setup 安装程序。macOS 在复制之后做 ad-hoc 签名（`codesign --sign -`）并运行 `codesign --verify --deep --strict`。
- 发布：`packaging/desktop/attach_release.sh` 把三个文件传到 GitHub Release，再用固定名字覆盖到 Cloudflare R2（`dl.zycode.dev`，只留最新版）。
- 签名：Windows 没有 Authenticode 签名。macOS 只有 ad-hoc 签名，没有 Developer ID，没有公证。
- `zycode-client` 握手时只比较 `protocol_version`。协议版本相同时，新版应用会继续用旧版 daemon。

## 3. NSH 提供什么

本节的事实来自 `nsh-updater` 0.7.2 的源码（crates.io）和 NSH v0.7.2。项目锁定 NSH v0.7.2，不需要升级。§9 说明哪些行为已经在 Linux 上运行过。

> 2026-12-20 更新：项目改为锁定 NSH v0.9.0。`nsh-updater` 0.9.0 的清单结构（`latest.json`）与 0.7.2 相同；新增的只有 `nsh.json` 的可选项（`source`、`allowHttp`）和安装时暂存目录的命名。所以已安装的 1.7.0（用 0.7.2）可以读 NSH 0.9.0 写的清单。这一点只比对了源码，没有实际运行。

> 2026-12-22 更新：项目改为锁定 NSH v0.10.1。对同一组包和同一个密钥，NSH 0.9.0 与 0.10.1 的 `nsh update-manifest` 写出的 `latest.json` 与 `latest.json.sig` 逐字节相同（在 Linux 上运行过），所以已安装的 1.9.0（用 0.9.0）可以读新的清单。从 0.10.0 起，`nsh package --target macos` 只在有 `--sign` 时签名，所以构建加上 `--sign -`。

| 项 | NSH v0.7.2 的行为 |
|---|---|
| 配置 | `nsh.json` 的 `"updater"`：`url`（自己的主机）与 `publicKey`。`url` 必须有 `publicKey`。`nsh package` 把它写进应用的 `nsh/assets/nsh-updater.json` |
| 清单 | `latest.json`：`id`、`version`、`notes`，`platforms` 按 `<os>-<arch>` 列出包（`linux-x86_64`、`windows-x86_64`、`macos-aarch64`），每个包有 `url`、`sha256`、`size`。`url` 可以是相对的：相对于清单的位置 |
| 签名 | Ed25519。`nsh keygen` 生成密钥对（base64 的 32 字节）。`latest.json.sig` 是 `"nsh-updater-manifest\0"` 加清单字节的签名，base64 |
| 版本比较 | semver。清单的版本不高于运行中的版本时，不提供升级。所以签过名的旧清单不能让应用降级 |
| 平台缺项 | 清单里没有本机平台时，不提供升级（不报错） |
| 包的名字 | `nsh update-manifest` 只接受 `<name>-<version>-<os>-<arch>.tar.gz` 或 `.zip`。包里只能有一个顶层目录 |
| 下载 | 校验大小与 SHA-256 |
| 安装 | 把包解到应用旁边，检查，再替换。Linux 与 macOS：rename 换掉整个目录（macOS 是 `.app`）。Windows：运行中的目录不能 rename，所以逐项 rename；失败时撤销 |
| macOS 检查 | 替换前对新的 `.app` 运行 `codesign --verify --deep --strict`。ad-hoc 签名能通过这个检查（CI 已经对每个构建运行同一条命令） |
| Inno Setup | Windows 上替换时保留卸载程序的文件（`unins000.exe` 等） |
| 安装位置 | `zycode.iss` 有 `PrivilegesRequired=lowest`，默认装到当前用户的目录。装在用户不能写的目录时，`can_install` 为假，应用只能给出下载链接 |
| JS 接口 | `nsh/updater`：`shellInfo`、`checkForUpdate`、`downloadUpdate`、`installAndRestart`、`installOnQuit` |

## 4. 设计与实现

### 4.1 更新源

- `nsh.json`：`"updater": {"url": "https://dl.zycode.dev/desktop/update/latest.json", "publicKey": "<公钥>"}`。
- R2 的 `desktop/update/` 下有：
  - `zycode-<version>-linux-x86_64.tar.gz`（顶层目录 `zycode/`）
  - `zycode-<version>-macos-aarch64.tar.gz`（顶层目录 `zycode.app/`）
  - `zycode-<version>-windows-x86_64.zip`（顶层目录 `zycode/`）
  - `latest.json` 与 `latest.json.sig`
- 清单里的包地址是相对的，所以包与清单在同一个目录。
- 包按版本命名，不覆盖，缓存一年（`immutable`）。正在下载旧版本的客户端不会读到别的文件。
- 先传包，再传 `latest.json.sig`，最后传 `latest.json`。这两个文件用 `Cache-Control: no-cache`。
- 清单与签名不能一起原子地换掉。客户端读到一新一旧时签名不对：自动检查不打扰用户，下次再检查。
- GitHub Release 也附上包、清单与签名，用于核对。应用不从 GitHub 读。

### 4.2 签名密钥（用户做）

1. 在自己的机器上运行 `nsh keygen <名字>`，得到 `<名字>.pub` 与 `<名字>.secret`。
2. 把公钥写进 `apps/zycode-app/nsh.json` 的 `"updater"`（§4.1 的样子）。公钥可以提交。这一步也打开了 CI 的更新包与应用里的检查。已做：公钥 `2xp9OYLdV1QHri3V1iEDmnNHcC2p1PdhCmsDk+9vhRk=`（2026-12-15）。
3. 把 `.secret` 的内容放进 GitHub Actions secret `NSH_UPDATER_KEY`。私钥不能提交，也不能写进日志。只有 `desktop-app.yml` 的 job `update-manifest` 读它（`scripts/tests/test_release_flow.py` 检查这一点）。
4. 把私钥另外离线备份。私钥丢了，已经安装的应用就再也收不到升级，用户只能手动重新安装。私钥泄露时，拿到私钥又能改 `dl.zycode.dev` 的人可以推送任意程序。
5. 换密钥要发一个用旧密钥签名、带新公钥的版本。

### 4.3 发布流水线（已实现）

`desktop-app.yml`：

1. 第一步「Read the update settings of the app」读 `nsh.json`：有没有 `"updater"`，id 与版本。发布时版本必须等于 tag 的版本。
2. 三个构建 job 在复制 daemon 与 agent 之后运行 `packaging/desktop/make_update_archive.py`，把同一个应用目录打成更新包。Linux 用 `dist/linux/zycode`；Windows 用编译安装程序前的 `dist/windows/zycode`；macOS 用签过名的那一个 `.app`（只在 arm64 上）。脚本检查布局（`nsh/app.json` 的 id、`nsh/assets/nsh-updater.json`、应用程序、daemon、agent），保留可执行位与链接，不放 `._*` 文件。没有 `"updater"` 时这一步跳过。
3. 发布时，每个构建把更新包存为 artifact `desktop-update-<target>`。
4. 新 job `update-manifest`（只在发布时）：
   - 没有 `"updater"` 时什么也不做。没有 secret 时给出警告，这一版没有更新。
   - 安装同一个 NSH v0.7.2（SHA-256 校验），运行 `nsh update-manifest`，参数是三个包、`--key`（私钥写进临时文件，用完删除）和 `--notes`（一行：版本号与 GitHub Release 的链接）。
   - 运行 `packaging/desktop/check_update_manifest.py`：用 `nsh.json` 的公钥验证签名（`openssl pkeyutl`），检查 id、版本、三个平台、每个包的名字、大小与 SHA-256，以及目录里没有多余的文件。
   - 存为 artifact `desktop-signed-update`。
   - 这个 job 有 `continue-on-error`：它失败时安装程序仍然上传，只是这一版没有更新。
5. `attach`（desktop-app.yml）与 `attach-desktop`（release.yml）下载 `desktop-signed-update`（没有时跳过），`attach_release.sh` 按 §4.1 上传。App 要找更新而这一版没有签名的更新时，脚本给出警告。
6. `release.yml` 的 job `desktop` 把 secret `NSH_UPDATER_KEY` 传给 `desktop-app.yml`。修复发布（`workflow_dispatch` 带 `tag`）也会重新生成并签名清单。

### 4.4 应用内的流程（已实现）

代码：`apps/zycode-app/src/ade/updater.ts`（状态与流程）、`UpdatePanel.tsx`（提示条与设置卡片）、`App.tsx`、`DesktopChrome.tsx`（菜单项「Check for Updates...」：macOS 在应用菜单，其他平台在 File 菜单）、`SettingsPanel.tsx`。

1. 检查：开发模式以外，连接 daemon 之后启动。第一次检查在 15 秒后，之后每 6 小时一次。设置页有开关「Check automatically」，默认开，存在 NSH Storage 的 `zycode.autoCheckUpdates`。设置卡片写明：一次检查是发往 `dl.zycode.dev` 的一个 HTTPS 请求，不发送用户数据。
2. 自动检查失败时不打扰用户；手动检查失败时显示原因。
3. 提示：有新版本时，窗口上方显示提示条：版本号，按钮「Download」与「Later」。「Later」只隐藏这一个版本的提示。
4. 下载：在后台下载并校验，显示进度。完成后按钮变成「Restart and update」。
5. 安装：先停 daemon（§4.5），再调用 `installAndRestart`。
6. `can_install` 为假时（应用在用户不能写的目录），按钮打开下载页。
7. 第一版不用 `installOnQuit`：退出时没有停 daemon 的时机。

### 4.5 daemon 与 agent（已实现）

桌面应用目录里有 `zycode-daemon` 与 `zycode-agent`，而 daemon 是独立进程，关掉窗口后还会运行。daemon 运行时总有一个预热的 agent 进程。

- Windows：agent 的 `_internal/` 里有已加载的 DLL，替换时 rename 会失败。
- Linux 与 macOS：替换能成功，但旧 daemon 用 `current_exe()` 找 agent；旧目录删掉之后，旧 daemon 再启动 agent 会失败。

所以：

1. 安装前，应用调用 `stopDaemonForUpdate`（`ext/zycode-nshm` 的 `client_bridge.rs`，Rust 函数 `zycode_client::stop_daemon`）。它发送已有的 `zycode/daemon/drain_and_restart`，`force: false`，然后等 daemon 释放 `<home>/daemon/daemon.lock`（最多 10 秒）。daemon 空闲（没有活跃 turn，没有待处理审批）时退出；不空闲时拒绝。
2. daemon 拒绝时，不替换。提示条显示活跃 turn 与待处理审批的数量，按钮「Try again」与「Stop the tasks and update」。后者要按两次，因为正在运行的 turn 会停止。
3. daemon 已排空但没有在时限内退出时，不替换，显示错误。
4. 新版应用连接时，`discover_or_spawn` 用 `ConnectOptions.replace_older_daemon` 比较 `daemon_version`（`MAJOR.MINOR.PATCH`，后缀不算，读不懂的版本不算旧）。运行中的 daemon 比自己旧且空闲时，排空它并启动自己的 daemon；忙时继续用旧的。只在对方比自己旧时排空，所以 VS Code 自带的 daemon 与桌面应用的 daemon 不会互相反复重启。桌面应用打开这个选项；其他客户端不变。
5. 没有新的协议项。

### 4.6 Windows 的其他细节

- 第一次安装仍用 `setup.exe`。没有 Authenticode 签名，SmartScreen 会警告，这一点不变（不购买证书，§0）。应用自己下载的包不经过浏览器；它会不会触发 SmartScreen，没有验证。
- 自动升级后，「设置 › 应用」里显示的版本号仍是安装时的版本（Inno Setup 写的 `DisplayVersion` 没有改）。第一版不改。
- 用户用新的 `setup.exe` 覆盖安装，仍然有效。

### 4.7 Linux 的其他细节

- 用户把 `tar.gz` 解到自己能写的目录（例如 `~/.local/opt/zycode`）时，能自动升级。
- 解到 `/opt` 这类只有 root 能写的目录时，`can_install` 为假，应用只给下载链接。

## 5. 里程碑

| # | 内容 | 谁做 | 状态 |
|---|---|---|---|
| U0 | 生成密钥；公钥写进 `nsh.json`；私钥放进 secret `NSH_UPDATER_KEY` 并离线备份（§4.2） | 用户 | 密钥已生成，公钥已写进 `nsh.json`；secret 与备份由用户确认 |
| U1 | 发布流水线（§4.3） | Claude | 代码已写；CI 上没有运行过 |
| U2 | `zycode-client`：比较 `daemon_version`；停 daemon 并等它退出（§4.5） | Claude | 已写，有测试 |
| U3 | 应用界面（§4.4） | Claude | 已写，有无头测试 |
| U4 | 真机验证：三个平台从 N 升到 N+1（§6） | 用户或有真机的人 | 做了一个平台（1.11.0 → 1.12.0，2026-12-30，没有记录是哪个系统）；另外两个没有做 |
| U5 | 文档：README、`web/`（与 README 一致）、CHANGELOG | Claude | CHANGELOG 已写（Unreleased）；README 与 `web/` 在第一个带更新的版本发布后再改 |

第一个带 `"updater"` 的版本只能做到「能被升级」：用户要先手动装上它，从它的下一版起才能自动升级。

## 6. 真机验收（不是 Phase 1 门禁）

1. Windows：用 `setup.exe` 装版本 N，自动升级到 N+1；升级后 `zycode.exe`、`zycode-daemon.exe`、`zycode-agent.exe` 都是 N+1；卸载入口仍能用。
2. Windows：升级时有 daemon 与预热 agent 在运行：先排空再替换，或者在 daemon 忙时推迟，不留下半新半旧的目录。
3. Linux：从解压到用户目录的 N 自动升级到 N+1；旧 daemon 被换成新 daemon。
4. macOS：从 `~/Applications` 或 `/Applications`（用户能写时）里的 N 自动升级到 N+1；新应用能启动，daemon 与 agent 能运行。
5. 签名错、包的 SHA-256 不对、清单版本不高于当前版本：都不安装。
6. 有活跃 turn 时不替换；turn 结束后能完成升级。
7. 会话文件、`agent.toml`、Project Trust 在升级前后不变（它们在家目录，不在应用目录）。

## 7. 风险

| 风险 | 缓解 |
|---|---|
| Windows 上 `_internal/` 被占用，替换失败 | §4.5 先停 daemon；U4 真机验证 |
| 私钥丢失或泄露 | §4.2 离线备份；secret 只给一个 job |
| 发出一个坏版本 | 不能降级；发一个更高的修复版本。应用启动失败时用户仍可手动安装 |
| macOS：用户直接从「下载」目录运行解压出的应用 | 浏览器下载的文件有 quarantine 属性，macOS 会把这样的应用放到只读的随机路径运行（App Translocation），这时不能替换。安装说明要写「先把 `zycode.app` 移到 `Applications`」。没有验证 |
| 用户在代理或自签名 CA 的网络里，NSH 的 HTTP 栈连不上 | 手动检查时给出原因；代理支持没有验证 |
| NSH 还在 1.0 之前，`nsh-updater` 的接口会变 | 锁定 NSH 版本；升级 NSH 时重跑 U4 |

## 8. macOS

- 自动升级不需要 Apple Developer ID（用户，2026-12-15）。清单签名是我们自己的 Ed25519 密钥。
- 更新包是 CI 里 ad-hoc 签名之后的 `.app`。NSH 替换前运行的 `codesign --verify --deep --strict` 与 CI 的检查相同。
- 应用自己下载的包没有 quarantine 属性，所以替换后的应用启动时，Gatekeeper 预计不会再拦。这一点没有在真机上验证。
- 第一次安装不变：用户下载 `tar.gz`，第一次打开时 macOS 仍然警告（没有 Developer ID，没有公证）。
- 只有 arm64。

## 9. 验证记录（2026-12-15，Linux 容器）

运行过的：

- `cargo test -p zycode-client`（含 `tests/daemon_replace.rs` 7 个测试：锁文件说明 daemon 是否运行；同版本保留；旧版本空闲时替换，忙时保留；没有 daemon 时什么也不做；停空闲的 daemon 并等它退出；忙时不强制就保留）与 `cargo test -p zycode-daemon`；clippy 与 `cargo fmt --check`。
- `nsh check apps/zycode-app`；`nsh test apps/zycode-app`（含 `Updater.test.tsx` 7 个无头测试：没有更新源的构建；检查、下载、停 daemon、安装；daemon 忙时等用户停止任务；「Later」；不能替换时打开下载页；手动检查失败与默认开启的自动检查；保存的关闭选项）。
- `scripts/tests/test_make_update_archive.py`、`test_check_update_manifest.py`、`test_desktop_attach_release.py`、`test_release_flow.py`。
- 一次本地的完整链路，用的是临时密钥：`nsh keygen` → 按 Linux 布局手工搭的 1.6.0 与 1.7.0 应用目录（程序是 shell 脚本，因为容器里没有 GTK 开发库，`nsh package` 不能完成）→ `make_update_archive.py` → `nsh update-manifest` → `check_update_manifest.py`（验证了 NSH 自己写的签名）→ 用 `nsh-updater` 0.7.2 的 `Config::check`、`Download`、`Installation::install`。结果：改过的清单与没有签名的清单被拒绝；清单不列 macOS 时 macOS 得到「没有更新」；1.6.0 换成 1.7.0，可执行位与链接保留；装上 1.7.0 后同一个清单不再提供更新。

没有验证的：

- CI 上的新步骤与 job（下一次发布才会运行）。
- 真正的 `nsh package` 产物上的替换；真机上的应用界面。
- Windows：替换时 `_internal/` 被占用会怎样；应用下载的包会不会触发 SmartScreen；Windows 10 与 11 的差别。
- macOS：ad-hoc 签名的应用替换后能否启动；App Translocation。
- Linux：除这台容器以外的发行版和桌面。
- NSH 的 HTTP 栈是否使用系统代理或 `HTTPS_PROXY`。
- 从 `dl.zycode.dev` 的真实下载（R2 上还没有这些文件）。
- 用户的真实密钥：只检查了公钥是 32 字节的 base64，`nsh check`、`nsh test` 与 `nsh package` 接受这个配置（`nsh package` 写出的 `.nsh-updater.json` 带这个公钥）。用它签名要等第一次发布。
