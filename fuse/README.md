# PineDock 只读挂载

## 运行条件

挂载需要 Linux、可使用的 `/dev/fuse`、`fusermount3` 和 libfuse3 3.12 或更新版本。容器或桌面沙箱仍可能拒绝挂载。FUSE 属于可选组件，缺少它时仍可在桌面或终端应用内浏览和读取文件。

桌面版和终端版共用 Rust 核心。核心从当前可执行文件所在的目录加载 `pinedock-fuse.so`，失败时再尝试 `pinedock-fuse3.so`。发行包把两个桥接库和两个可执行文件放在同一个 `bin` 目录中。桥接库分别链接 Arch 的 `libfuse3.so.4` 和 Debian 12 的 `libfuse3.so.3`。0.2 使用带独立回调上下文的 `pd_mount_v2` 接口，不能混用旧版库。

## 本机构建

在项目根目录运行 `./fuse/build.sh`，默认输出 `bin/pinedock-fuse.so`。也可以将完整输出路径作为第一个参数。编译需要 C 编译器、pkg-config 和对应的开发头文件。Arch 可安装 `base-devel fuse3`，Debian 12 可安装 `build-essential pkg-config libfuse3-dev fuse3`，Fedora 可安装 `gcc pkgconf-pkg-config fuse3-devel fuse3`。其他架构请在本机构建。

使用 Cargo 从其他目录运行时，可把环境变量 `PINEDOCK_BIN` 设置为包含桥接库的可信目录的绝对路径，例如在项目根目录执行 `export PINEDOCK_BIN="$PWD/bin"`。请勿指向共享可写目录。

## 行为与限制

使用当前用户拥有的空目录，缓存目录与挂载点应相互独立。挂载只允许当前用户读取，禁用执行、写入和符号链接。列目录与查看属性只查询元数据，首次读取会获取整个文件。缩略图、索引服务和预览工具也会触发读取。名称必须是有效的 UTF-8，每个名称最长 255 字节。

切换空间前请先卸载。卸载时会等待正在执行的回调结束。异常退出后，如目录仍挂载，可用 `fusermount3 -u "/实际挂载目录"` 清理。

## 验证范围

在项目根目录运行 `cargo test --locked -p pinedock-core mount::tests`，用临时数据检查中文目录、非法路径、元数据、按需读取、偏移、释放和非空目录保护。开发时另对两种桥接库运行了临时 C 和 Rust 联合测试，验证了原生回调与拒写行为。开发环境的内核挂载操作受到限制，尚未验证真实挂载及卸载全过程。
