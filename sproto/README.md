# sproto · PineDock 的只读分支

取自 [Austrust/drive-native 的 crates/sproto](https://github.com/Austrust/drive-native/tree/407cf47dc81a1923fe3b0583be43707fa9ca90b1/crates/sproto)，原始项目为 [m1guelpf/sproto](https://github.com/m1guelpf/sproto/tree/c683cc946a9b999fa0d7e18aabc7a5e657b5a8a6)。两者均以 MIT 许可发布，见 [上游许可](LICENSE-drive-native) 和 [原始许可](LICENSE)。

PineDock 删除远端写操作、研究接口、跳过证书验证的选项及依赖仓库外样本的测试。仅本地测试夹具可用明文回环连接。TLS 后端使用 rustls 和 ring。下载采用 `download_checked`，修改临时文件发布逻辑以拒绝覆盖现有路径，并增加分页和下载保护的本地回归测试。
