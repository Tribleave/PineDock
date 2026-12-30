# Linux 构建与安装

## 运行条件

两个客户端都可以直接从解压目录运行。终端版使用 Ratatui，不依赖 GTK、WebKit、Python 或 Node.js。图形界面使用 Tauri 2，Linux 下需 GTK 3、WebKitGTK 4.1 和可用的图形会话。本版桌面端需要这一组接口，只有 GTK 4 + WebKitGTK 6 的环境需另外安装 4.1。安装了图形依赖也可以在 KDE、XFCE 等桌面使用。建议终端使用 UTF-8、真彩色与中文字体。

| 环境 | 运行或构建方式 | 当前验证情况 |
| --- | --- | --- |
| Arch Linux x86_64 | 使用本机版本或源码构建 | 已测 Tauri 的 X11 与嵌套 Wayland 窗口、VTE 下的 Ratatui、Quickshell 与 Xfce 通知、临时用户安装与卸载 |
| Ubuntu 24.04 x86_64 | 源码构建或匹配运行库的二进制包 | [GitHub Actions](https://github.com/Tribleave/PineDock/actions) 已覆盖 WebKitGTK、模拟 NAS 和真实内核 FUSE 只读挂载。完整桌面仍待实测 |
| Debian 12 x86_64 | 终端版可在较旧的 glibc 下运行 | 在 Arch 内核上使用 Debian 12 的 glibc 2.36 和 libgcc 运行终端、后台与本机 TLS 联调。完整 Debian 桌面尚待验证 |
| Fedora | 优先在目标系统构建 | 尚未验证完整桌面 |
| ARM64、musl、旧版 glibc | 目标系统自行构建 | 未验证，未提供预编译包 |

本地预编译文件面向 x86_64 和 glibc，构建产物中最高的必需 glibc 符号版本为 2.34。其余动态库也需要兼容。安装前可运行 `uname -m`、`getconf GNU_LIBC_VERSION` 和 `./pinedock-linux --doctor`。启动器需要 Bash 与 GNU coreutils。挂载还需 FUSE 3.12+、fusermount3 及可用的 /dev/fuse。不同 NAS 型号和 Drive Server 版本的兼容性仍待实测。

### 下载与校验

从 [Releases](https://github.com/Tribleave/PineDock/releases/latest) 下载 `PineDock-0.9.2-linux-x86_64.tar.gz` 和 `SHA256SUMS`，放在同一目录。软件包中已包含两个可执行文件、FUSE 3 桥接库、源码和第三方许可。安装器与终端启动器跟随系统消息语言，应用内可选择简体中文或英文。

```sh
grep '  PineDock-0.9.2-linux-x86_64.tar.gz$' SHA256SUMS | sha256sum -c -
tar -xzf PineDock-0.9.2-linux-x86_64.tar.gz
cd PineDock-0.9.2-linux-x86_64
./pinedock-linux --doctor
./pinedock-linux
```

## 启动器与分屏

安装器把应用菜单的图标指向安装目录中的 SVG，同时保留 hicolor 主题入口。Qt 与 Quickshell 菜单无需依赖主题缓存刷新。

在 Wayland 分屏中，PineDock 按窗口管理器分配的宽度排版。窄窗口下登录页切为单栏，按钮可分行。点击文件库左上角的侧栏按钮切换空间或打开偏好设置，按 Esc 收起。文件名下方显示缓存状态，右侧的「…」提供预览、固定和另存等操作。

首次配置可用 `~/.local/bin/pinedock --gui --import-drive` 读取官方客户端的直连设置。参数只适用于桌面端，已经配置过 PineDock 时沿用原先的启动流程。

## 桌面通知

PineDock 通过用户会话 D-Bus 的 [freedesktop 通知接口](https://specifications.freedesktop.org/notification/latest/protocol.html)发送提醒。X11 和 Wayland 都能使用。先运行 `./pinedock-linux --doctor` 查看桌面和现有通知服务，再到「偏好设置 → 通知与更新」发送测试。终端按 `n` 打开，按 `t` 测试。即使没有安装桌面入口，通知也通过 [image-data](https://specifications.freedesktop.org/notification/latest/icons-and-images.html) 携带 64 × 64 像素的 PineDock 图标。是否展示图像由通知服务决定。

- **Hyprland 和 Caelestia** 可直接使用 [Quickshell 的通知服务](https://quickshell.org/docs/v0.2.1/types/Quickshell.Services.Notifications/NotificationServer/)。如果诊断已显示 `quickshell`，无需另启通知守护进程。勿扰模式或打开的侧栏可能抑制横幅，可在通知历史中查找。独立配置的合成器需要一个实现通用接口的[通知服务](https://wiki.hypr.land/useful-utilities/must-have/)。
- **GNOME、KDE Plasma、Xfce** 使用当前会话的通知服务。先检查系统通知设置和勿扰模式。已测试 Quickshell 和 Xfce，其他桌面依据标准接口适配，尚未逐一实测。
- **后台模式**下由 `--daemon` 所在会话发送，服务与界面请使用同一桌面用户。关闭界面后要继续接收提醒，需保留服务进程。没有会话总线时仍可同步，用 `t` 或 `--status` 查看任务。请勿用 sudo 启动桌面或服务。

发送通知优先使用 `gdbus`，找不到时调用 `notify-send`，任选其一即可。Debian 和 Ubuntu 分别由 `libglib2.0-bin`、`libnotify-bin` 提供。当前版本只推送提示，操作和确认仍在客户端内完成。桌面决定显示时长、声音和历史留存。

默认只提醒自动任务暂停与新的未解决路径。传输摘要开启后合并上传、下载和移动数量，连续变化通常在安静 5 秒后汇总，持续传输时最多累计约 30 秒再发送。同步正忙时提醒可能延迟。通知不包含路径、账号或错误原文，具体原因请在同步任务内查看。

检查版本使用 `curl` 匿名访问 [GitHub 最新正式版接口](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)。默认关闭每日检查，手动检查不会改变开关。开启后程序运行期间每 24 小时检查一次，成功通知过的同一版本不会每天再发。只识别正式版号，忽略预发布版和普通提交。网络故障和访问限制不影响同步。点击发布页才通过 `xdg-open` 打开项目的固定网址，更新由用户自行安装。

### 托盘和后台

桌面启动时自动运行用户后台。关窗后，支持 StatusNotifierItem 的面板会继续显示松树图标。在 Caelestia 的侧栏将指针停在图标上即可选目录。其他桌面的菜单手势取决于面板。点目录时使用 `xdg-open`，未安装该命令时尝试 `gio open`。文件管理器使用系统对 `inode/directory` 的默认关联，可用 `xdg-mime query default inode/directory` 检查。

**开机自启动（0.10 开发版）**　安装后在「偏好设置 → 常规」开启。登录图形桌面时，PineDock 在后台启动。若需同时恢复选中的按需挂载，请开启「保持登录」。[终端命令与启动项位置](SYNC.md#登录桌面时启动)

没有托盘也能从应用菜单再次打开客户端。登录页点 PineDock 标志，文件库点当前空间，均可选择「退出 PineDock」。升级前先保存并关闭正在编辑的文件。桌面端与同一目录的终端程序共同提供后台，请保留完整安装。

### 独立验证

先运行 `make tui`。用 `make check-notifications` 在独立用户总线上测试真实进程，包含关闭界面、合并保存、重复冲突、暂停、版本源异常、无桌面以及备用通知命令。需要 Python 3.9+、PyGObject、OpenSSL 3、dbus-daemon、gdbus 和 notify-send。版本源与 NAS 均为本机测试数据，不向当前桌面发送通知。内核挂载另见[挂载测试](../fuse/README.md#验证范围)。

构建全部组件后，`make check-background` 可在 Xvfb 中验证两处挂载、目录菜单、关窗重开及编辑时拒绝退出。需要内核 FUSE、PyGObject、dbus-daemon、Xvfb、xauth、xwininfo 和 xprop。后两项由 Debian 和 Ubuntu 的 `x11-utils` 提供。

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
./pinedock-linux --gui
```

只构建终端用 `make tui`，单独构建桌面用 `make desktop`，可选挂载用 `make fuse`。启动器寻找同目录下 `bin/` 中的程序。它会优先打开桌面，没有图形会话时自动选择终端。退出后再切换界面。

## 安装到当前用户

完整发行包或 `make all` 构建成功后，运行 `./packaging/install.sh`。安装脚本需要 Bash、GNU coreutils 和 findutils，无需 sudo。程序位于 `~/.local/lib/pinedock`，入口位于 `~/.local/bin/pinedock`，桌面菜单和图标遵循 `XDG_DATA_HOME`。已有同名条目时安装会停止。无需修改系统的 Python 或 Node.js 环境。

先退出程序并卸载挂载点，然后用同一个 HOME 和 XDG_DATA_HOME 运行 `~/.local/lib/pinedock/packaging/uninstall.sh`。卸载只尝试删除由安装脚本登记且内容未变的文件，本地缓存、配置、导出副本和另外添加的文件均保留。开发者可运行 `scripts/smoke-install.sh` 在临时目录测试这个过程。

### 原地升级

从 0.10 开发版开始，在新包所在目录执行以下命令。使用原来的 Linux 账号、HOME 和 XDG_DATA_HOME。安装脚本需要 Python 3.9+。有挂载时还需要 psmisc 提供的 `fuser`。终端界面请先退出，后台和桌面窗口可由安装器接管。

```sh
./packaging/install.sh --upgrade
~/.local/bin/pinedock --version
~/.local/bin/pinedock --status
```

安装器核对清单、应用入口和服务版本。遇到未完成的登录、同步任务、待恢复草稿或挂载文件被占用时，先解决提示的问题再重试。切换期间挂载会短暂断开。此前运行的服务和窗口会重新打开。原本关闭的服务仍然关闭，此时跳过 `--status`。旧版 0.9.0 和 0.9.1 请先退出再升级。直接从解压目录运行的用户应退出旧程序后再从新版目录启动。

**登录恢复**　从 0.9.2 升级后需登录一次。勾选「保持登录」，或登录后到偏好设置中开启。还可在终端按 `Shift+K`。此功能依赖可用的 [Secret Service](https://specifications.freedesktop.org/secret-service/latest-single/) 和 [secret-tool](https://manpages.debian.org/trixie/libsecret-tools/secret-tool.1.en.html)。启动时暂时断网，后台会在 2、5、10、20、40 秒后重试，之后每分钟一次。可以点「立即重连」或在终端按 `r`。密钥环不可用时，先解锁再重连。会话过期需要重新登录。服务器身份变化时，先核对地址和证书。卸载前如需移除保存的会话，先取消保持登录。

**挂载恢复**　只恢复先前启用的按需挂载。若子目录身份改变或本机目录被占用，先核对相应位置。能确定归属的草稿只暂停相应的按需双向目录。记录损坏或无法归属时，先恢复只读挂载。按[恢复步骤](SYNC.md#找回未提交的修改)处理完最后一份草稿后，PineDock 会尝试恢复此前启用的目录。全量同步仍需手动启动。

**回退**　安装器输出上一版保留位置，包含 `app/` 和原有的 `preferences.json`（如有）。若切换后新服务启动失败且没有运行中的服务，安装器会尝试切回原程序。若新服务已在运行，先检查状态，避免两套程序同时访问一个数据目录。需要手动回退时，先退出 PineDock，确认挂载释放，将当前数据目录单独备份，再用当前安装的卸载脚本移除程序。用保留的 `app/packaging/install.sh` 安装前一版。旧程序可能需要重新登录。不要用旧偏好或缓存覆盖当前未提交的修改。

### 升级后重新设置文件夹

连接页会显示当前版本，终端可运行 `pinedock --version` 核对。更新程序会保留已有的目录配置和缓存。若旧配置仍使用共享挂载，先卸载，再进入「文件夹设置」→「重新连接并设置」。登录后按空间选择工作模式和完整本机路径。

0.9 将旧版「双向同步」显示为「全量双向」。登录时不会自动对比。需要按需编辑时，请在「文件夹设置」选择「按需双向」和一个独立的空目录。挂载库和可执行程序必须一同升级。

独立运行的终端客户端收到 SIGTERM 时会正常退出并释放挂载。桌面关窗后由后台服务继续维护挂载。强制结束进程（SIGKILL）无法进行退出清理。
