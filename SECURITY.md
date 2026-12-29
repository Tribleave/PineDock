# 安全问题与私密报告

如果问题涉及证书校验、远端写入、凭据泄露、跨账号访问、缓存破坏或本地文件覆盖，请使用 GitHub 的[私密漏洞报告](https://github.com/Tribleave/PineDock/security/advisories/new)。请说明版本、受影响的模块和可复现的最小场景。请勿提供真实密码、验证码、会话标识、服务器地址、私钥、个人目录或数据库。

当前维护范围为最新发布版和 main 分支。0.7 默认只读，导入官方直连配置不会读取密码或会话字段。0.4 起支持条件上传和文件夹双向同步。使用独立测试目录，保留可恢复的备份。0.6 起支持单次明确确认的改名与回收。回收会改变原件路径，可能影响其他客户端。按需挂载回收时在 NAS 同一目录保留隐藏项，可从 PineDock 还原。此操作不会发出永久删除请求。并发写入保护仍依赖服务器执行版本条件。缓存依靠当前 Linux 用户的文件权限，内容未额外加密。不要与不受信任的人共享同一 Linux 用户会话。不要将挂载点放入现有同步目录。

For sensitive issues, please use [private reporting](https://github.com/Tribleave/PineDock/security/advisories/new). Include the affected revision and a minimal synthetic example. Do not submit real credentials, server locations, private keys or cached data.

## 版本和内容验证

本地历史副本和回收项目也含有完整的明文数据，不受缓存清理或容量限制。实验性差量传输会先核验基准版本和内容，使用临时文件还原并校验完整结果。补丁兼容性尚未在真实设备验证。遇到身份变化、回执不明或读回不一致时，请先停止相关任务并检查两端，参见[核对与恢复](docs/SYNC.md#核对与恢复)。

## 后台服务

从 0.9.2 起桌面端默认启动后台。当前 Linux 用户的同版本客户端可通过数据目录下的 Unix 套接字接入已登录会话。服务和客户端检查对端用户身份，服务不监听网络端口。任何具有同一 Linux 用户权限的进程都在信任范围内。关闭界面后自动任务仍有写入权限。需要结束会话时选择「退出 PineDock」。托盘菜单会显示已挂载的本机文件夹名称。请勿公开粘贴 `--status` 输出，其中可能带有两端目录和冲突文件名。
