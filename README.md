<div align="center">
  <img src="assets/pinedock.svg" width="76" alt="PineDock">
  <h1>PineDock</h1>
  <p><strong>Linux 上的 Synology Drive 客户端</strong></p>
  <p>按需浏览、固定离线副本、上传文件和双向同步。桌面与终端共用一个 Rust 引擎。</p>
  <a href="https://github.com/Tribleave/PineDock/actions/workflows/ci.yml"><img alt="Linux CI" src="https://github.com/Tribleave/PineDock/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-6659df"></a>
  <img alt="Development preview" src="https://img.shields.io/badge/status-development_preview-007e76">
  <p><a href="docs/README.en.md">English</a> · <a href="#快速开始">快速开始</a> · <a href="docs/LINUX.md">发行版依赖</a> · <a href="CHANGELOG.md">更新记录</a> · <a href="CONTRIBUTING.md">参与开发</a></p>
</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/night.png">
  <img src="docs/home.png" alt="PineDock 桌面窗口，显示三个示例文件夹和按需、已缓存、已固定三类文件">
</picture>

> [!IMPORTANT]
> **0.5.0 是支持写入的开发预览版。** 浏览和挂载仍只读。确认上传或同步计划会修改已选目录，开启自动同步后无需逐轮确认。真实 NAS 兼容性和内核挂载仍待实机验证。请先用有备份的测试副本，勿与其他同步客户端共用本地目录。

## 上传与双向同步

1. 在可写的 Drive 空间打开一个远端目录。选择「上传文件」可把本地文件放到这里，同名时跳过。演示、离线和只读空间不提供写入选项。
2. 选择「双向同步」，选取一个独立的本地目录。两边的目录内容将按相对路径配对。预览会读取文件信息，必要时还会下载内容进行核对。此时尚未上传或改动两端的文件。
3. 核对路径和数量。默认仅同步一次。勾选「自动同步」可跟踪后续变更。重复上述操作可添加多个任务。每组目录应相互独立，同一端的父子目录不能交给不同任务。

<img src="docs/sync.png" width="760" alt="在合成测试目录中预览一次上传、一次下载及一次冲突，自动同步未勾选">

| 对比结果 | 行为 |
| --- | --- |
| 新增文件或目录 | 复制到另一端，包括空目录 |
| 先前已同步，仅一端修改 | 保留先前的内容，再更新另一端 |
| 首次同名但不同内容、两端同时修改或类型不符 | 跳过并显示冲突，两边原件保留 |
| 已配对的文件在一端消失 | 保留另一端，不传播删除。改名可能在对端新增副本 |

同步会将选中范围内的文件实际下载到本机。只想按需读取时，使用浏览或只读挂载即可。详见[同步范围、失败处理和恢复](docs/SYNC.md)。

## 自动同步与后台运行

PineDock 0.5 使用 Linux inotify 监听本地保存，每 30 秒向 Drive 拉取变更事件。平时只核对涉及的目录及其上级，并定期完整检查。一个任务失败会保留错误详情，其他任务仍可运行。打开侧栏的「同步任务」或在终端按 `t` 查看每组目录的监听方式、冲突和运行状态。

<img src="docs/tasks.png" width="760" alt="后台服务中的两组示例任务，一组运行正常，另一组保留一项编辑冲突">

默认关闭界面后停止同步。需要关闭窗口后继续运行时，先退出原界面，在一个终端启动服务，在另一个终端启动界面并登录。后台功能需要终端版二进制文件。

```sh
./pinedock-linux --daemon
```

```sh
./pinedock-linux --gui   # 或 --tui
./pinedock-linux --status
./pinedock-linux --stop-daemon
```

同一 Linux 用户和数据目录下，桌面或终端会自动接入已运行的服务。退出界面后，已批准的任务继续执行。切换账号或空间会结束全部任务。服务重启后需重新登录并确认任务。见[后台服务与可选 systemd 配置](docs/SYNC.md#后台服务)。

这里的增量指定位变化的目录。文件内容仍整份传输。[查看同步设计、实测与差量传输说明](docs/SYNC-DESIGN.md)。

## 工作方式

打开有几千个文件的代码目录时，PineDock 先读取目录信息。点击预览某个源文件时才下载它。下次打开同一版本，直接读取经过校验的缓存。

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

## 快速开始

### 从源码构建

需要 Linux、Rust 1.89 或更新版、C 编译器和 GNU Make。桌面版另需 Node.js 22.12+、npm、GTK 3 与 WebKitGTK 4.1 的开发包。先查看 [Arch、Debian、Ubuntu 与 Fedora 的安装说明](docs/LINUX.md)。

```sh
git clone https://github.com/Tribleave/PineDock.git
cd PineDock
make tui
./pinedock-linux --tui --demo
```

按 `q` 退出。终端版独立工作，无需 Node.js、图形桌面或 FUSE。

```sh
make desktop
./pinedock-linux --gui --demo
```

需要挂载时执行 `make fuse`。也可以一次执行 `make all` 构建全部组件。已有完整二进制包时可直接在解压目录运行启动器。运行 `./pinedock-linux --doctor` 可离线检查依赖。

### 试一次按需读取

1. 在桌面示例里打开「湖畔清晨.png」，查看文件状态从「按需读取」变成「已缓存」。
2. 点击「固定到本机」，然后在「本机缓存」里清理未固定文件。
3. 退出桌面，启动终端版，按 `2` 查看已固定的文件。两个界面一次只能运行一个。

### 接入 NAS

在桌面点击「连接 NAS」，或在终端按 `c`。输入可直连的域名或 IP、Drive 服务端口（默认 6690）和账号。可配置证书域名与一次性验证码。服务器证书需受系统信任，且与验证域名匹配。

登录后可切换个人或团队空间。重新启动时默认进入上次账号的离线视图。需要刷新远端内容时请重新登录。暂不支持 QuickConnect 中继和自动续期。

如需在 Thunar、Dolphin、Files 中查看，选择「挂载到本机」并保持程序运行。请使用同步目录以外的独立空目录，默认是 `~/PineDock`。详见 [FUSE 挂载指南](fuse/README.md)。

## 常用操作

| 操作 | 桌面 | 终端 |
| --- | --- | --- |
| 搜索当前目录 | Ctrl K | `/` |
| 预览、返回 | 单击文件、Esc | Enter、Esc |
| 刷新 | Ctrl R | `r` |
| 上传文件 | 上传文件 | `u` |
| 双向同步 | 双向同步 → 预览 | `y`，预览后按 `y` 执行一次，或 `t` 后再确认自动同步 |
| 管理自动任务 | 同步任务 → 停止或停止全部 | `t` 查看，左右键切换，`x` 后确认停止单项，Shift Y 停止全部 |
| 全部文件、已固定、本机缓存 | 左侧文件库 | `1`、`2`、`3` |
| 固定或取消固定 | 点击状态或右键菜单 | `p` |
| 另存新文件 | 更多操作 → 另存副本 | `x` |
| 切换空间、离线、演示 | 左上角连接菜单 | `s`、`o`、`d` |
| 挂载或卸载 | 右上角挂载按钮 | `m` |
| 查看活动、调整限额 | 活动记录、偏好设置 | `a`、`l` |

终端按 `?` 查看完整快捷键。桌面支持浅色与深色、列表和网格视图，终端可预览文本，图片可导出后查看。

## 数据边界

- **下载粒度**为整个文件。文件管理器的缩略图或索引服务也可能触发读取。目录索引默认复用 30 秒，可手动刷新。
- **缓存限额**默认 2 GiB，所有账号共同使用。界面中的用量为当前空间。优先回收较久未使用的普通副本，固定文件可以超过上限。大文件仍需足够的临时磁盘空间。
- **保存位置**为 `$XDG_DATA_HOME/pinedock-v2`，通常是 `~/.local/share/pinedock-v2`。0.5 沿用 0.2 至 0.4 的缓存目录。文件内容没有额外加密。连接信息、用户名、目录索引和本地副本会留在本机，密码和验证码不写入配置。
- **未登记文件**指启动时在缓存对象目录中发现、没有索引记录的普通文件。界面单独显示所有空间合计的字节数，清理时保留，且不计入限额。若原索引丢失，建议先备份数据目录。
- **预览与导出**支持常见图片与 UTF-8 文本，超过 16 MiB 的文件请导出或通过挂载读取。文本预览最多展示前 128 KiB。导出拒绝覆盖已有文件。放入任何同步目录的副本可能被同步程序上传。

## 开发与验证

| 目录 | 用途 |
| --- | --- |
| [core](core/) | Rust 共享引擎、SQLite 索引、内容校验、离线副本和挂载生命周期 |
| [sproto](sproto/) | 基于 Drive Native 的原生读取、条件上传和建目录协议 |
| [desktop](desktop/) · [frontend](frontend/) | Tauri 2 窗口与本地 Vue 3、TypeScript 界面 |
| [tui](tui/) | Ratatui 与 Crossterm 终端客户端 |
| [fuse](fuse/) | 可选的 libfuse3 只读桥接层 |

`make test` 使用内置样例、临时目录和本地模拟服务，无需 NAS。测试覆盖目录分页、2,785 个文件的重复刷新、旧版本留存、损坏检测、账号隔离及禁止覆盖导出等场景。不同发行版和真实服务器的测试范围见[兼容性说明](docs/LINUX.md)。

欢迎提交 [问题报告](https://github.com/Tribleave/PineDock/issues/new/choose) 或阅读[贡献指南](CONTRIBUTING.md)。涉及凭据或安全问题请使用[私密报告](SECURITY.md)。

## 许可与致谢

PineDock 使用 [MIT 许可](LICENSE)。感谢 [Drive Native](https://github.com/Austrust/drive-native) 和 [sproto](https://github.com/m1guelpf/sproto) 的协议工作。项目由 AI 辅助开发，未获 Synology 官方认证。查看[第三方来源和许可](NOTICE.md)。
