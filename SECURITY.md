# 安全问题与私密报告

如果问题涉及证书校验、远端写入、凭据泄露、跨账号访问、缓存破坏或本地文件覆盖，请使用 GitHub 的[私密漏洞报告](https://github.com/Tribleave/PineDock/security/advisories/new)。请说明版本、受影响的模块和可复现的最小场景。请勿提供真实密码、验证码、会话标识、服务器地址、私钥、个人目录或数据库。

当前维护范围是 main 分支的开发预览版。0.4 起支持条件上传和文件夹双向同步。使用独立测试目录，保留可恢复的备份。该版本不传播删除，无法保护其他客户端写入的文件。缓存依靠当前 Linux 用户的文件权限，内容未额外加密。不要与不受信任的人共享同一 Linux 用户会话。不要将挂载点放入现有同步目录。

For sensitive issues, please use [private reporting](https://github.com/Tribleave/PineDock/security/advisories/new). Include the affected revision and a minimal synthetic example. Do not submit real credentials, server locations, private keys or cached data.
