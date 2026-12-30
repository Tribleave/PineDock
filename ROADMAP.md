# PineDock 更新计划

[正式版下载](https://github.com/Tribleave/PineDock/releases/latest) · [更新记录](CHANGELOG.md) · [验收清单](docs/READINESS.md) · [发布流程](docs/RELEASING.md)

**稳定版 0.9.2** 支持关窗后继续运行、托盘打开本地文件夹、按需挂载、图片与 PDF 预览。重启后台仍会要求登录。预览图片会读取原文件。

每轮只解决一组相关问题。开发期间可以随时提交、合并和在本机验证。目标场景能从头到尾跑通、关键回归通过、升级与回退均可验证后，维护者根据实际收益决定是否发布。遇到数据丢失风险、凭据泄露或大范围无法启动，可以单独安排紧急修复。

## [0.10 · 升级与恢复](https://github.com/Tribleave/PineDock/milestone/1)

这一轮的目标是让已配置好个人和团队目录的人完成一次升级，继续在原来的路径工作。升级会短暂释放挂载。正在写入时保留原服务，等文件关闭后再试。

| 工作 | 目前进度 | 完成标准 |
| --- | --- | --- |
| [登录与按需挂载恢复](https://github.com/Tribleave/PineDock/issues/5) | 实机与隔离测试通过 | 用户自选保持登录。服务重启后只恢复先前挂载的目录。会话过期、服务器变化、权限收回和密钥环不可用时，停止自动连接或提示重新登录。全量任务不自动运行 |
| [断网与订阅恢复](docs/LINUX.md#原地升级) | 已验证启动断网、恢复途中断开和订阅重建 | 网络恢复后无需重启，仅重试登录恢复与读取。密钥环、身份、会话问题单独处理 |
| [草稿隔离与逐份恢复](docs/SYNC.md#找回未提交的修改) | 已验证丢回执、权限变化、冲突、导出与归档 | 确定归属的草稿仅暂停对应挂载。内容一致无需重传，发生冲突能另存两份。归档前复核 |
| [编辑器保存](docs/SYNC.md#按需双向) | 真实应用与回环服务器验证 | GIO、Vim、GNU `sed -i`、VS Code 和 LibreOffice 的指定保存流程只发布最终内容。目标变化时保留双方 |
| [桌面自启动](docs/SYNC.md#登录桌面时启动) | 已覆盖 systemd 和 XDG 注册 | 安装后默认关闭。用户开启后登录桌面时仅启动后台，按保持登录设置恢复挂载。切换开关不影响当前服务，升级保留选择，卸载保留自建启动项 |
| [原地升级与恢复](https://github.com/Tribleave/PineDock/issues/6) | 实机升级、隔离回退通过 | 从上个正式包带配置升级，安装文件被改动、任务在跑、存在草稿或打开文件时保持原安装。测试启动失败后的回退。旧版首次迁移需重新登录 |
| [个人空间根目录写入](https://github.com/Tribleave/PineDock/issues/7) | 已合入 [#10](https://github.com/Tribleave/PineDock/pull/10) | 兼容服务器未提供根文件 ID 的情况。能在专用测试目录完成新建、保存、读回、改名和可恢复删除。遇到身份不确定时拒绝写入 |
| [迁移核对](https://github.com/Tribleave/PineDock/issues/8) | 只读接口已验证 | 比对文件名、ID、长度和内容摘要，不拉取正文。差异或未知项目保留，核对本身不移动文件，不自动清理原客户端 |

每项验证记录区分本地模拟服务、Linux 实际挂载和真实设备。验收进度见[产品清单](docs/READINESS.md)。

## [后续研究 · 按需缩略图](https://github.com/Tribleave/PineDock/issues/9)

先验证群晖 [File Station 缩略图接口](https://global.download.synology.com/download/Document/Software/DeveloperGuide/Package/FileStation/All/enu/Synology_File_Station_API_Guide.pdf#page=59)的授权、空间对应关系和返回流量。Drive 原生连接能否直接拿到缩略图还没有结论。

验收时在有大量照片的目录滚动，记录对应可见项的请求数、实际字节数和缓存变化。离开视口取消排队请求。缩略图不可用时保留文件图标，不能静默下载原图。应用内预览与 Linux 文件管理器预览分别验证。研究完成后再决定是否排入功能版本。

## 暂未排期

- 不断开挂载的服务交接，以及自动下载安装更新。
- 中断的全量任务跨进程续传。
- 独立于文件管理器的系统级缩略图集成。

[提交问题](https://github.com/Tribleave/PineDock/issues/new/choose)时请注明影响范围、文件夹模式与能复现问题的最小步骤。涉及安全的细节请[私密报告](SECURITY.md)。
