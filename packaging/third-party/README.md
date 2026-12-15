# Windows x64 分发材料核对

在仓库根目录使用 PowerShell 7 运行 `./scripts/collect-notices.ps1`。运行前按锁文件准备好 Windows x64 构建所需的 Cargo 缓存。脚本离线运行，创建独立的 `target/notices-*` 目录，输出目录路径。安装包携带合并后的 `THIRD-PARTY.txt`。保留其余文件的相对位置，便于复核。

- `THIRD-PARTY.txt` 先列包、版本、来源和对应摘要，再附全部去重原文、NSIS 声明、当前 Rust 工具链的 `COPYRIGHT-library.html` 和 `licenses/*.txt`。每段标有原始字节数和 SHA-256。HTML 按普通文本存放，生成前请准备好对应的 Rust 文档组件。
- `THIRD-PARTY.md` 列出各包版本、来源、Cargo 许可声明和对应的原文。
- `manifest.json` 记录原始文件名和 SHA-256。可用 `Get-FileHash` 逐项核对。
- `texts/` 保留原始文件的字节。相同内容只存放一份。

范围为 `flowgo-app` 在 `x86_64-pc-windows-msvc` 的普通依赖、构建依赖和过程宏。清单包括构建期间用到的组件。编译器本体、测试依赖、操作系统组件和其他平台的依赖另行核对。更换目标、锁文件、功能开关或打包内容后应重新生成并检查差异。

## 来源和例外

| 项目 | 对应文件与核对方法 |
|---|---|
| alloc-stdlib 0.2.4 | Cargo 包缺少原文。随附 [LICENSE](alloc-stdlib/LICENSE) 取自[相同上游提交](https://github.com/dropbox/rust-alloc-no-stdlib/blob/ae42d22078b98549e987d2f03d12df7b984fde47/LICENSE)。脚本核对仓库、版本、提交和 Git blob。 |
| AccessKit | 四个 Cargo 包缺少仓库根部的许可文件。[提交 f302622](https://github.com/AccessKit/accesskit/tree/f3026222559c7f5f46d8f25cb7404de68eb149f0) 和 [提交 6d0a5fe](https://github.com/AccessKit/accesskit/tree/6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8) 中三份文件的 Git 对象哈希相同。原文保存在 `accesskit/`。脚本核对包内版本来源、提交和原文哈希。 |
| 拼音 | `pinyin` 0.11.0 使用 [pinyin-data 0.15.0](https://github.com/mozillazg/pinyin-data/tree/v0.15.0)。脚本核对包内字表和上游许可文件的 Git 对象哈希。原文在 `pinyin-data/LICENSE`。发布前还需核对字表所涉数据来源。 |
| 安装与卸载 | 本机 w64devkit 带有修改构建的 NSIS 3.13。安装脚本选用 zlib 压缩，在 `nsis/COPYING` 保存 [v313 上游文件](https://github.com/NSIS-Dev/nsis/blob/a4ba28e60bd9e7c271cd2bfc1558889ce3355653/COPYING)。脚本核对 Git 对象哈希。更换安装工具后应核对版本、压缩组件和插件。 |
| 界面与图标 | 代码通过 CPUI 使用图标。核对 `cpui`、`cpui-icons` 和 `cpui-render` 的 LICENSE、NOTICE 以及其中提到的 Winc 来源。应用使用系统字体，打包时不复制用户机器上的字体、应用图标、预览或截图。 |
| 文案、翻译与协议样例 | 现有中文文案在工作区源文件中，MCP 样例在 `crates/flowgo-mcp/contract.json`。新增翻译、外部素材、客户端标志或协议原文应单独登记来源和授权。 |

脚本发现没有许可声明、找不到原文、遇到未知来源或上游校验不符时会报错。它按文件名收集许可和声明材料，仍需人工核对源文件内声明、数据及素材权属、适用条款和最终包内容。此目录只保存第三方材料，flowGo 自身采用何种许可仍待确定。
