# sproto · PineDock 的只读分支

取自 [Austrust/drive-native 的 crates/sproto](https://github.com/Austrust/drive-native/tree/407cf47dc81a1923fe3b0583be43707fa9ca90b1/crates/sproto)，原始项目为 [m1guelpf/sproto](https://github.com/m1guelpf/sproto/tree/c683cc946a9b999fa0d7e18aabc7a5e657b5a8a6)。两者均以 MIT 许可发布，见 [上游许可](LICENSE-drive-native) 和 [原始许可](LICENSE)。

PineDock 删除远端写操作、研究接口、跳过证书验证的选项及依赖仓库外样本的测试。仅本地测试夹具可用明文回环连接。TLS 后端使用 rustls 和 ring。下载采用 `download_checked`，修改临时文件发布逻辑以拒绝覆盖现有路径，并增加分页和下载保护的本地回归测试。

## 下载时的目录校验

[ReadSession](src/read_session.rs) 为单次登录保存按空间和父目录区分的文件元数据。每次主动列目录都会访问服务器。下载前可以复用从首次请求起不足 25 秒的完整目录记录，读取不会延长有效期。同一目录并发读取首次缺失时，共享一次查询。

每个会话最多保留 32 个目录、32,768 个文件和 8 MiB 的文本字段，总内存还包括索引开销。单个目录超过预算或分页耗时超出有效期时，不保留快照，后续下载会重新列目录。退出登录或切换到新连接会话后不复用旧会话记录。

目录显示可能短暂落后于远端。客户端仍按所选文件 ID 和版本请求内容，严格核对回执的 ID、同步编号、内容版本、长度及哈希。校验失败不会发布文件，也不会自动改为下载其他版本。下载失败后该目录快照失效，下次读取会重新列目录。

运行 `cargo test --locked -p sproto --lib read_session` 可在本机回环地址验证两个目录规模的分页次数、并发读取、过期以及版本变更后的拒收行为。
