# Linux 构建与安装

## 运行条件

两个客户端都可以直接从解压目录运行。终端版使用 Ratatui，不依赖 GTK、WebKit、Python 或 Node.js。图形界面使用 Tauri 2，Linux 下需 GTK 3、WebKitGTK 4.1 和可用的图形会话。0.6 的桌面端需要这一组接口，只有 GTK 4 + WebKitGTK 6 的环境需另外安装 4.1。安装了图形依赖也可以在 KDE、XFCE 等桌面使用。建议终端使用 UTF-8、真彩色与中文字体。

| 环境 | 运行或构建方式 | 当前验证情况 |
| --- | --- | --- |
| Arch Linux x86_64 | 使用本机版本或源码构建 | 已在 Xvfb 的 X11 会话测试 Tauri、VTE 下的 Ratatui、临时用户安装与卸载 |
| Ubuntu 24.04 x86_64 | 源码构建或匹配运行库的二进制包 | 配置了 [GitHub Actions](https://github.com/Tribleave/PineDock/actions)，图形会话仍需实机测试 |
| Debian 12 x86_64 | 终端版可在较旧的 glibc 下运行 | 在 Arch 内核上使用 Debian 12 的 glibc 2.36 和 libgcc 运行终端、后台与本机 TLS 联调。完整 Debian 桌面尚待验证 |
| Fedora | 优先在目标系统构建 | 尚未验证完整桌面 |
| ARM64、musl、旧版 glibc | 目标系统自行构建 | 未验证，未提供预编译包 |

本地预编译文件面向 x86_64 和 glibc，构建产物中最高的必需 glibc 符号版本为 2.34。其余动态库也需要兼容。安装前可运行 `uname -m`、`getconf GNU_LIBC_VERSION` 和 `./pinedock-linux --doctor`。启动器需要 Bash 与 GNU coreutils。挂载还需 FUSE 3.12+、fusermount3 及可用的 /dev/fuse。真实内核挂载、Wayland 和真实 NAS 连接均待验证。

## 开发依赖

先准备 Rust 1.89+ 和 Cargo。使用 `rustc -V` 核对，部分稳定版仓库的工具链较旧。构建桌面前端推荐使用 Node.js 24 和 npm。下列命令安装常见开发库，可按需删去挂载或桌面组件。可对照 [Tauri 的 Linux 依赖说明](https://v2.tauri.app/start/prerequisites/) 检查发行版差异。

### Arch Linux

```sh
sudo pacman -S --needed base-devel pkgconf gtk3 webkit2gtk-4.1 librsvg libayatana-appindicator fuse3
```

### Debian 12 与 Ubuntu 24.04

```sh
sudo apt update
sudo apt install build-essential pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev \
  librsvg2-dev libayatana-appindicator3-dev libfuse3-dev fuse3
```

### Fedora

```sh
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config gtk3-devel webkit2gtk4.1-devel \
  librsvg2-devel libappindicator-gtk3-devel fuse3-devel fuse3
```

## 构建与运行

在项目根目录执行。首次构建需获取 Cargo 和 npm 依赖。

```sh
make all
make test
./pinedock-linux --doctor
./pinedock-linux --gui --demo
```

只构建终端用 `make tui`，单独构建桌面用 `make desktop`，可选挂载用 `make fuse`。启动器寻找同目录下 `bin/` 中的程序。它会优先打开桌面，没有图形会话时自动选择终端。退出后再切换界面。

## 安装到当前用户

完整发行包或 `make all` 构建成功后，运行 `./packaging/install.sh`。安装脚本需要 Bash、GNU coreutils 和 findutils，无需 sudo。程序位于 `~/.local/lib/pinedock`，入口位于 `~/.local/bin/pinedock`，桌面菜单和图标遵循 `XDG_DATA_HOME`。已有同名条目时安装会停止。无需修改系统的 Python 或 Node.js 环境。

先退出程序并卸载挂载点，然后用同一个 HOME 和 XDG_DATA_HOME 运行 `~/.local/lib/pinedock/packaging/uninstall.sh`。卸载只尝试删除由安装脚本登记且内容未变的文件，本地缓存、配置、导出副本和另外添加的文件均保留。开发者可运行 `scripts/smoke-install.sh` 在临时目录测试这个过程。
