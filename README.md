<div align="center">
  <img src="assets/pinedock.svg" width="76" alt="PineDock">
  <h1>PineDock</h1>
  <p><strong>Linux 上的 Synology Drive 客户端</strong></p>
  <p>按需浏览、固定离线副本、上传文件和双向同步。桌面与终端共用一个 Rust 引擎。</p>
  <a href="https://github.com/Tribleave/PineDock/actions/workflows/ci.yml"><img alt="Linux CI" src="https://github.com/Tribleave/PineDock/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-6659df"></a>
  <a href="https://github.com/Tribleave/PineDock/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Tribleave/PineDock"></a>
  <p><a href="docs/README.en.md">English</a> · <a href="#快速开始">快速开始</a> · <a href="docs/LINUX.md">发行版依赖</a> · <a href="CHANGELOG.md">更新记录</a> · <a href="CONTRIBUTING.md">参与开发</a></p>
</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/night.png">
  <img src="docs/home.png" alt="PineDock 桌面窗口，文件夹按树形展开，图标区分按需、已缓存和已固定的文件">
</picture>

> [!IMPORTANT]
> **PineDock 0.7.2 默认只读。** 支持个人空间和多个团队文件夹。真实 NAS 已验证单文件按需读取、个人和团队空间的只读挂载。写入及冲突处理使用模拟服务验证。

## 快速开始

在 [GitHub Releases](https://github.com/Tribleave/PineDock/releases/latest) 下载 **[Linux x86_64 完整包](https://github.com/Tribleave/PineDock/releases/download/v0.7.2/PineDock-0.7.2-linux-x86_64.tar.gz)**，其中包含桌面端、终端端和两个 FUSE 桥接库。解压即可运行，无需管理员权限。可用同页的 `SHA256SUMS` 核对下载。

```sh
tar -xzf PineDock-0.7.2-linux-x86_64.tar.gz
cd PineDock-0.7.2-linux-x86_64
./pinedock-linux --doctor
./pinedock-linux --gui
```

桌面需要 GTK 3 和 WebKitGTK 4.1。终端运行 `./pinedock-linux --tui`，不依赖图形桌面。可选的 `./packaging/install.sh` 会添加应用菜单入口和 `~/.local/bin/pinedock`。升级前退出应用并停止旧版后台服务。详见[发行版依赖、安装和卸载](docs/LINUX.md)。

### 第一次连接

已安装官方客户端时，可运行 `./pinedock-linux --gui --import-drive` 开始首次配置。只有一个可用账号时，PineDock 会验证服务器并直接显示密码输入框。发现多个账号时，先选择一个。正常启动时仍由你决定是否导入。

1. **验证服务器**。填入能直连的域名或 IP 和 Drive 端口，默认 `6690`。证书需受系统信任。连接地址与证书域名不同时，在高级设置填写证书域名。当前不支持 QuickConnect 中继。
2. **登录账号**。输入用户名、密码和可选动态验证码。桌面端还可从本机官方客户端导入支持的直连配置。只导入连接元数据，不复用密码或会话。证书或服务器身份不匹配时停止。
3. **选择空间**。一次勾选个人空间和多个团队文件夹。连接模式默认为「只读」。服务器仅授权读取的团队会单独标注。进入后仅列出当前目录，预览、固定、另存或实际读取才会下载内容。下次启动可查看离线副本，联网需重新登录。

<img src="docs/spaces.png" width="840" alt="PineDock 英文版空间选择页，含个人空间、两个团队文件夹和只读模式">

### 多个目录怎样同时使用

- **只读挂载**。点击「挂载到本机」，给每个空间或子目录起独立的本地名称。例如 `~/PineDock/Personal`、`~/PineDock/Studio` 和 `~/PineDock/Research` 可以一起出现在 Files、Dolphin 或 Thunar。修改映射前先卸载。移除映射只影响本机入口。[挂载指南](fuse/README.md)
- **双向同步**。登录时将「连接模式」设为「读写」。每个任务分别绑定远端目录和独立的本机目录。切换浏览空间可继续同步其他空间。打开「同步任务」查看各自的状态。
- **连接与缓存**。同一台 NAS 的空间共享一个引擎、一个连接池和默认 2 GiB 的缓存预算。在登录的高级设置或「偏好设置 → 常规」中将常规连接上限设为 3 至 16。默认 5，文件传输最多占 3，余下 2 个可供目录等请求使用。在线调整下次连接生效，点击「恢复默认值 5」可还原。只修改连接数不会清理缓存。[依据及调度策略](docs/SYNC-DESIGN.md#多空间与连接预算)
- **语言**。点击登录页的语言图标、文字或箭头切换系统默认、简体中文或 English。点 PineDock 标志查看版本，点月亮或太阳切换外观。终端按 `Shift+L`。文件名和团队名称保持原样。

<details>
<summary>从源码构建</summary>

需要 Rust 1.89+、C 编译器和 GNU Make。桌面构建还需要 Node.js 22.12+、npm 和图形开发库。

```sh
git clone https://github.com/Tribleave/PineDock.git
cd PineDock
make all
./pinedock-linux --gui
```

可单独运行 `make tui`、`make desktop` 或 `make fuse`。开发时用 `--demo` 显式打开本地示例库。

</details>

## 上传与双向同步

1. 在可写的 Drive 空间打开一个远端目录。选择「上传文件」可把本地文件放到这里，同名时跳过。演示、离线和只读空间不提供写入选项。
2. 选择「双向同步」，选取一个独立的本地目录。两边的目录内容将按相对路径配对。预览会读取文件信息，必要时还会下载内容进行核对。此时尚未上传或改动两端的文件。
3. 核对路径和数量。默认仅同步一次。勾选「自动同步」可跟踪后续变更。重复上述操作可添加多个任务。每组目录应相互独立，同一端的父子目录不能交给不同任务。

<img src="docs/sync.png" width="760" alt="双向同步预览，包含上传、下载和冲突，自动同步默认关闭">

| 对比结果 | 行为 |
| --- | --- |
| 新增文件或目录 | 复制到另一端，包括空目录 |
| 先前已同步，仅一端修改 | 保留先前的内容，再更新另一端 |
| 首次同名但不同内容、两端同时修改或类型不符 | 跳过并显示冲突，两边原件保留 |
| 一端改名或跨目录移动，身份与内容均可核对 | 按组显示新旧路径。确认后移动原件，整棵未改动的目录可以只执行一次移动 |
| 已配对的文件在一端消失 | 默认保留另一端。可单独勾选「回收」，将原件改成同目录的隐藏名称。回收 NAS 原件前另存本地备份 |
| 写入回执丢失 | 先核对两端，结果不明确时保留冲突，避免重复发送 |

同步会将选中范围内的文件实际下载到本机。只想按需读取时，使用浏览或只读挂载即可。详见[同步范围、失败处理和恢复](docs/SYNC.md)。

## 自动同步与后台运行

PineDock 使用 Linux inotify 监听本地保存，每 30 秒向 Drive 拉取变更事件。平时只核对涉及的目录及其上级，并定期完整检查。一个任务失败会保留错误详情，其他任务仍可运行。打开侧栏的「同步任务」或在终端按 `t` 查看每组目录的监听方式、冲突和运行状态。

<img src="docs/tasks.png" width="760" alt="两组示例任务，显示监听方式、上次检查、传输数量和待核对项">

默认关闭界面后停止同步。需要关闭窗口后继续运行时，先退出原界面，在一个终端启动服务，在另一个终端启动界面并登录。后台功能需要终端版二进制文件。

```sh
./pinedock-linux --daemon
```

```sh
./pinedock-linux --gui   # 或 --tui
./pinedock-linux --status
./pinedock-linux --stop-daemon
```

同一 Linux 用户和数据目录下，桌面或终端会自动接入已运行的服务。退出界面后，已批准的任务继续执行。切换浏览空间不会中断其他空间的任务。重新建立连接或切到离线模式会结束全部任务。服务重启后需重新登录并确认任务。见[后台服务与可选 systemd 配置](docs/SYNC.md#后台服务)。

## 桌面通知与版本检查

在 **偏好设置 → 通知与更新** 里点「发送测试通知」，或在终端按 `n`、`t`。两个界面和后台服务共用设置。

| 提醒 | 默认 | 什么时候出现 |
| --- | --- | --- |
| 任务暂停与冲突 | 开 | 自动任务暂停，或出现新的冲突、改名及回收待核对项。同一未解决路径不会每轮都报 |
| 传输摘要 | 关 | 合并近期上传、下载和移动，只显示数量 |
| 每日检查更新 | 关 | 开启后在程序运行期间每天检查一次 GitHub 正式版。支持手动检查，不自动下载或安装 |

通知经当前用户的桌面服务发送，正文不包含文件名、路径、NAS 地址或账号。没有图形会话也可以正常同步。排查收不到通知时先运行 `./pinedock-linux --doctor`，参阅 [Linux 通知配置](docs/LINUX.md#桌面通知)。

<details>
<summary>查看通知和更新设置</summary>

![通知与更新，默认开启任务暂停和冲突提醒](docs/notifications.png)

</details>

## 大目录和大文件

- **减少重复传输**。在 2,785 个文件的模拟目录中，改名经核对后只执行一次目录移动。再扫描四轮，文件正文上传和下载均为零。
- **实验性差量传输**。已有可信旧版且文件达到 1 MiB 时，可按版本请求补丁。只有当前连接和空间已成功还原兼容补丁，才会发送足够小的上传补丁。格式不兼容时使用完整文件。写入结果不明时停止。
- 在支持所测格式的本机 TLS 模拟端上，8 MiB 文件修改 4 KiB，旧版备份、上传和读回共传输 46,283 字节正文。设备协议、文件内容和本机历史版本都会影响结果。真实 Drive Server 对补丁格式的支持尚待验证。[测试条件和复现方法](docs/SYNC-DESIGN.md#大文件差量传输)

## 按需浏览

点击文件夹展开或收起子目录。使用方向键在树中移动，点击行尾的箭头进入文件夹。拖动表头分隔线调整列宽，双击即可复位。悬停在文件的状态图标上可查看含义。

在线时，文件库每 20 秒检查当前目录和最多三个已展开的分支，依次轮换。切回窗口会检查一次。按 Ctrl R 立即刷新当前目录和全部展开的分支。点「已挂载」查看每个空间的完整本地路径，从右侧图标直接打开文件管理器或终端。

桌面可按文档、图片、代码等类型筛选当前目录。把鼠标移到文件行或用键盘聚焦，即可固定文件或另存副本。打开有几千个文件的代码目录时，PineDock 先读取目录信息。点击预览某个源文件时才下载它。下次打开同一版本，直接读取经过校验的缓存。

0.3 在短时间内复用同一目录的文件信息。在 2,785 项的模拟目录里，列出目录后读取三个不同文件，分页请求从 12 次减少到 3 次。每份下载仍会核对文件标识、版本、大小和内容校验值。[查看测试条件与结果](CHANGELOG.md#回归测试)。

| 文件状态 | 本机内容 | 清理缓存后 |
| --- | --- | --- |
| 按需读取 | 只有文件信息 | 再次打开需要联网 |
| 已缓存 | 有一份本地副本 | 可以释放，按需重新下载 |
| 已固定 | 保留指定版本 | 仍可离线打开 |
| 旧版副本 | 远端发生变化前固定的内容 | 在本机缓存中单独导出或移除 |

<div align="center">
  <img src="docs/preview.png" width="52%" alt="离线图片预览与另存副本">
  <img src="docs/terminal.png" width="46%" alt="Ratatui 终端界面">
</div>

## 常用操作

| 操作 | 桌面 | 终端 |
| --- | --- | --- |
| 搜索当前目录 | Ctrl K | `/` |
| 预览、返回 | 单击文件、Esc | Enter、Esc |
| 刷新 | Ctrl R | `r` |
| 上传文件 | 上传文件 | `u` |
| 双向同步 | 双向同步 → 预览 | `y`，预览后按 `y` 执行一次，或 `t` 后再确认自动同步 |
| 核对改名与回收 | 同步任务 → 核对变更 → 逐项勾选 | `t` 打开任务，`r` 核对，左右键选择，空格勾选，`y` 进入确认 |
| 管理自动任务 | 同步任务 → 停止或停止全部 | `t` 查看，左右键切换，`x` 后确认停止单项，Shift Y 停止全部 |
| 全部文件、已固定、本机缓存 | 左侧文件库 | `1`、`2`、`3` |
| 固定或取消固定 | 点击状态或右键菜单 | `p` |
| 另存新文件 | 更多操作 → 另存副本 | `x` |
| 连接、切换空间、离线 | 左上角连接菜单 | `c`、`s`、`o` |
| 语言、常规连接数 | 偏好设置 → 常规 | `Shift+L`、`Shift+C` |
| 管理挂载目录 | 挂载到本机 | `Shift+M` |
| 挂载或卸载 | 右上角挂载按钮 | `m` |
| 查看活动、调整限额 | 活动记录、偏好设置 | `a`、`l` |
| 通知与更新 | 偏好设置 → 通知与更新 | `n` 打开，`1` 至 `3` 切换，Enter 保存，`t` 测试，`u` 检查版本 |

终端按 `?` 查看完整快捷键。桌面支持浅色与深色、列表和网格视图，终端可预览文本，图片可导出后查看。

## 数据边界

- **按需浏览和只读挂载**首次读取时下载整个文件。文件管理器的缩略图或索引服务也可能触发读取。目录索引默认复用 30 秒，可手动刷新。
- **缓存限额**默认 2 GiB，所有账号共同使用。可查看全局用量和当前空间用量。优先回收较久未使用的普通副本，固定文件可以超过上限。大文件仍需足够的临时磁盘空间。
- **保存位置**为 `$XDG_DATA_HOME/pinedock-v2`，通常是 `~/.local/share/pinedock-v2`。0.7 沿用此前的缓存目录。文件内容没有额外加密。连接信息、用户名、目录索引和本地副本会留在本机，密码和验证码不写入配置。
- **未登记文件**指启动时在缓存对象目录中发现、没有索引记录的普通文件。界面单独显示所有空间合计的字节数，清理时保留，且不计入限额。若原索引丢失，建议先备份数据目录。
- **预览与导出**支持常见图片与 UTF-8 文本，超过 16 MiB 的文件请导出或通过挂载读取。文本预览最多展示前 128 KiB。导出拒绝覆盖已有文件。放入任何同步目录的副本可能被同步程序上传。

## 开发与验证

| 目录 | 用途 |
| --- | --- |
| [core](core/) | Rust 共享引擎、SQLite 索引、内容校验、离线副本和挂载生命周期 |
| [sproto](sproto/) | 基于 Drive Native 的原生读取、条件写入、版本补丁与改名协议 |
| [desktop](desktop/) · [frontend](frontend/) | Tauri 2 窗口与本地 Vue 3、TypeScript 界面 |
| [tui](tui/) | Ratatui 与 Crossterm 终端客户端 |
| [fuse](fuse/) | 可选的 libfuse3 只读桥接层 |

`make test` 使用内置样例、临时目录和本地模拟服务，无需 NAS。测试覆盖目录分页、2,785 个文件的重复刷新、旧版本留存、损坏检测、账号隔离及禁止覆盖导出等场景。执行 `python3 scripts/check-locales.py` 可核对语言包。构建终端后，可用 `make check-connect` 测试首次登录、多空间与离线重启，用 `make check-sync` 运行 [TLS 联调](docs/SYNC-DESIGN.md#大文件差量传输)。用 `make check-notifications` 在独立 D-Bus 上验证提醒，或用 `make check-mount` 在临时目录测试内核挂载。依赖和已测范围见[兼容性说明](docs/LINUX.md)。

欢迎提交 [问题报告](https://github.com/Tribleave/PineDock/issues/new/choose) 或阅读[贡献指南](CONTRIBUTING.md)。涉及凭据或安全问题请使用[私密报告](SECURITY.md)。

## 许可与致谢

PineDock 使用 [MIT 许可](LICENSE)。感谢 [Drive Native](https://github.com/Austrust/drive-native) 和 [sproto](https://github.com/m1guelpf/sproto) 的协议工作。项目由 AI 辅助开发，未获 Synology 官方认证。查看[第三方来源和许可](NOTICE.md)。
