# 重建第三方许可目录

以下步骤供发行包维护者使用。应用运行和用户安装均不需要 Python。

1. 在项目根目录用锁文件构建目标平台的 Rust 工作区，并在 `frontend` 目录执行 `npm ci` 和 `npm run build`。收集脚本只读取已安装的依赖，不会联网补齐。
2. 选取与本次构建工具链对应的 Rust 标准库版权 HTML。下例使用 Arch Linux 的安装路径。若是交叉编译，追加 `--target` 及构建所用的目标三元组。
3. 在项目根目录运行以下命令。输出目录必须是新建或空目录。保留脚本旁的 `license-texts` 文件夹，其中包含部分子包缺失的上游许可文本及来源。

```sh
python3 scripts/collect-notices.py notices \
  --std-license /usr/share/licenses/rust/COPYRIGHT-library.html.rustc
```

检查 `notices/INDEX.txt` 和缺失文件报告。遇到缺失或版本不符时先核对对应依赖版本及上游文本，然后选用新的空输出目录重新生成。脚本包括 Rust 的构建依赖、Vue 相关包、Vite、Tauri JS API 和 Lucide。

打包时将生成的完整 `notices/` 放在发行包根目录，与 `LICENSE`、`NOTICE.md` 和 `sproto/` 同级。保留 `sproto/LICENSE` 及 `sproto/LICENSE-drive-native`。生成目录默认由 Git 忽略，使用 `git archive` 制作二进制发行包时要另外复制。用户安装脚本会将这些文件一起安装。
