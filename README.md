<div align="center">
  <img src="assets/pinedock.svg" width="76" alt="PineDock">
  <h1>PineDock</h1>
  <p><strong>在 Linux 上按需打开 Synology Drive 文件</strong></p>
  <p>桌面浏览图片，终端查看代码。两个界面共用一份离线缓存。</p>
  <a href="https://github.com/Tribleave/PineDock/actions/workflows/ci.yml"><img alt="Linux CI" src="https://github.com/Tribleave/PineDock/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-6659df"></a>
  <img alt="Read-only preview" src="https://img.shields.io/badge/status-read--only_preview-007e76">
  <p><a href="docs/README.en.md">English</a> · <a href="#快速开始">快速开始</a> · <a href="docs/LINUX.md">发行版依赖</a> · <a href="CHANGELOG.md">更新记录</a> · <a href="CONTRIBUTING.md">参与开发</a></p>
</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/night.png">
  <img src="docs/home.png" alt="PineDock 桌面窗口，显示三个示例文件夹和按需、已缓存、已固定三类文件">
</picture>

> [!IMPORTANT]
> **0.3.0 是只读开发预览版。** 本地演示无需账号。真实 NAS 登录和内核挂载仍待实机验证。首次连接建议使用权限受限的测试账号。项目独立于 Synology，不提供上传、远端改名或删除。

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

登录后可切换个人或团队空间。重新启动时默认进入上次账号的离线视图。需要刷新远端内容时请重新登录。暂不支持 QuickConnect 中继、自动续期或双向同步。

如需在 Thunar、Dolphin、Files 中查看，选择「挂载到本机」并保持程序运行。请使用同步目录以外的独立空目录，默认是 `~/PineDock`。详见 [FUSE 挂载指南](fuse/README.md)。

## 常用操作

| 操作 | 桌面 | 终端 |
| --- | --- | --- |
| 搜索当前目录 | Ctrl K | `/` |
| 预览、返回 | 单击文件、Esc | Enter、Esc |
| 刷新 | Ctrl R | `r` |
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
- **保存位置**为 `$XDG_DATA_HOME/pinedock-v2`，通常是 `~/.local/share/pinedock-v2`。0.3 沿用 0.2 的缓存目录。文件内容没有额外加密。连接信息、用户名、目录索引和本地副本会留在本机，密码和验证码不写入配置。
- **未登记文件**指启动时在缓存对象目录中发现、没有索引记录的普通文件。界面单独显示所有空间合计的字节数，清理时保留，且不计入限额。若原索引丢失，建议先备份数据目录。
- **预览与导出**支持常见图片与 UTF-8 文本，超过 16 MiB 的文件请导出或通过挂载读取。文本预览最多展示前 128 KiB。导出拒绝覆盖已有文件，修改副本不会写回 NAS。

## 开发与验证

| 目录 | 用途 |
| --- | --- |
| [core](core/) | Rust 共享引擎、SQLite 索引、内容校验、离线副本和挂载生命周期 |
| [sproto](sproto/) | 基于 Drive Native 的只读协议实现 |
| [desktop](desktop/) · [frontend](frontend/) | Tauri 2 窗口与本地 Vue 3、TypeScript 界面 |
| [tui](tui/) | Ratatui 与 Crossterm 终端客户端 |
| [fuse](fuse/) | 可选的 libfuse3 只读桥接层 |

`make test` 使用内置样例、临时目录和本地模拟服务，无需 NAS。测试覆盖目录分页、2,785 个文件的重复刷新、旧版本留存、损坏检测、账号隔离及禁止覆盖导出等场景。不同发行版和真实服务器的测试范围见[兼容性说明](docs/LINUX.md)。

欢迎提交 [问题报告](https://github.com/Tribleave/PineDock/issues/new/choose) 或阅读[贡献指南](CONTRIBUTING.md)。涉及凭据或安全问题请使用[私密报告](SECURITY.md)。

## 许可与致谢

PineDock 使用 [MIT 许可](LICENSE)。感谢 [Drive Native](https://github.com/Austrust/drive-native) 和 [sproto](https://github.com/m1guelpf/sproto) 的协议工作。项目由 AI 辅助开发，未获 Synology 官方认证。查看[第三方来源和许可](NOTICE.md)。
