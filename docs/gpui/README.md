# EdgeTerm（GPUI 版）开发文档

本目录描述当前 `gpui` 分支（Rust 工作区 `crates/edgeterm-core` + `crates/edgeterm-gpui`）的代码现状，已不再描述旧的 Tauri/React 实现。

| 文档 | 内容 |
| --- | --- |
| [01-architecture.md](01-architecture.md) | 总体架构：技术栈、分层与模块地图、启动流程、线程与事件模型、数据流、持久化与安全、构建测试、设计要点与限制 |
| [02-core-analysis.md](02-core-analysis.md) | `crates/edgeterm-core` 逐模块分析：`AppService`、事件边界、结构化错误、数据模型、`Store`/凭据保险库、各协议会话（SSH/SFTP、FTP、Telnet、串口、本地 PTY）、文件与访问控制、SSH 配置导入、平台辅助 |
| [03-gpui-analysis.md](03-gpui-analysis.md) | `crates/edgeterm-gpui` 逐模块分析：`EdgeTermApp` 状态中心、动作与渲染层、终端视图与查找/语义高亮、tmux 控制模式、Filer 与文件工作区、X/YMODEM、Sender、对话框与显示设置、快捷键/布局（测量驱动网格、停靠夹取、左右独立宽度）/主题/IME/i18n、更新器与崩溃页 |
| [05-input-ime-duplication-cjk-preview-analysis.md](05-input-ime-duplication-cjk-preview-analysis.md) | 非终端输入框叠字与中文 IME 预览不显示问题分析（KeyDown 二次投递、XIM SpotLocation 取位链路） |

## 文档基线

- 分支 / 提交：`gpui` @ `6d5e710`
- 版本：`2.0.2-gpui-oi-io1`（`Cargo.toml` `workspace.package.version`）
- 校验：`cargo test --workspace --locked` 通过（core `127 passed / 2 ignored`，gpui `129 passed`）；`cargo clippy --workspace --all-targets --locked -- -D warnings` 零告警；`edgeterm-gpui` 在 `--force-warn dead_code` 下零告警（全局 `#![allow(dead_code)]` 已移除）。
  （本机 rustfmt 1.11 对既有源码报告的格式差异属于 rustfmt 版本差异；本次同步文档对应死代码/重复实现清理与布局修复后的代码。）
- 文中 `文件:行号` 均相对 crate 的 `src/` 目录（除非写明完整路径）；代码变更后请以类型名/函数名定位并同步更新行号。

## 校验命令

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/check-i18n.py
```
