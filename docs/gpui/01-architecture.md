# EdgeTerm（GPUI 重构版）架构总览

> 版本：`2.0.2-gpui-oi-io1`（`Cargo.toml` 的 `workspace.package.version`）
> 分支 / 提交：`gpui` @ `6d5e710`（2026-12-27）
> 代码范围：纯 Rust 工作区 `crates/edgeterm-core`（协议/会话/存储/文件核心）与 `crates/edgeterm-gpui`（GPUI 界面）
> 配套文档：[02-core-analysis.md](02-core-analysis.md)（核心层详解）、[03-gpui-analysis.md](03-gpui-analysis.md)（界面层详解）
> 校验状态：`cargo test --workspace` 通过（core 127 passed / 2 ignored，gpui 129 passed）；文档中所有 `文件:行号` 引用均对应当前提交代码（含死代码清理与布局修复后的版本）。

---

## 1. 项目定位与技术栈

EdgeTerm 是一个终端 / SSH / Telnet / SFTP / FTP / 串口客户端。与旧 Tauri + React + xterm.js 版本不同，当前代码是一次纯 Rust 重写：界面由 GPUI 直接绘制，终端仿真、协议栈、文件操作和配置持久化全部位于 Rust 工作区中，不存在 WebView、JS 运行时或 IPC JSON 边界。

工作区结构（`Cargo.toml`）：

| 成员 | 定位 | 依赖要点 |
| --- | --- | --- |
| `crates/edgeterm-core` | 与 UI 无关的核心：会话、协议、存储、文件系统、错误模型 | `russh 0.67`（经 `[patch.crates-io]` 使用 `vendor/russh`）、`russh-sftp 4.0`、`suppaftp =13.1.0`、`portable-pty 0.9`、`serialport 4`、`tokio 1`、`ring 0.17`、`encoding_rs`、`fontdb 0.24`、`ttf-parser 0.25`、`parking_lot 0.13`、`async-channel 2`、`serde`/`serde_json`、`uuid`、`chrono`、`dirs`、`libc`（Unix）、`windows-sys`（Windows：文件系统/注册表/驱动器）、`core-foundation*`（macOS） |
| `crates/edgeterm-gpui` | GPUI 桌面外壳：窗口、状态、渲染、输入、终端视图、文件面板、对话框、i18n | `gpui 0.3`、`gpui_platform 0.3`（x11/wayland）、`vt100 0.18`、`regex`/`fancy-regex`、`zmodem2 0.8`、`base64`；并依赖 `edgeterm-core` |

其它关键点：

- `rust-toolchain.toml` 固定 stable 通道（需要支持 `edition = "2024"`），组件含 `rustfmt`、`clippy`。
- Release 配置 `codegen-units = 1`、`lto = true`、`opt-level = "s"`、`panic = "abort"`（`Cargo.toml`）。
- 图标资源：`crates/edgeterm-gpui/assets/icons/` 下 533 个 PNG，经 `file_icons::IconAssets` 作为 GPUI `AssetSource` 嵌入。
- 本地化：`crates/edgeterm-gpui/locales/zh-CN.json`（1379 条 message），以及可选的用户自定义 `i18n/` 目录。
- 外围：`scripts/`（`check.sh`、`check-i18n.py`、三平台打包脚本）、`.github/workflows/`（CI / release）、`flatpak/`、`docs/`（官网静态页，非开发文档）。

---

## 2. 分层架构

```
┌─────────────────────────────────────────────────────────────────────────┐
│ crates/edgeterm-gpui (bin: edgeterm)                                    │
│                                                                         │
│  main.rs ──▶ EdgeTermApp (state.rs) ◀── 渲染 ui*.rs / 对话框 / 面板      │
│                  │  ▲                                                   │
│                  │  │ CoreEvent（async_channel，容量 2048）             │
│       调用方法   │  └───────────────────────────────────────┐           │
│                  ▼                                           │           │
│  domain 模块：terminal / find / history / semantic /        │           │
│  serialx / tmux* / xmodem / zmodem / sender / files /       │           │
│  file_selection / file_icons / remote_edit / updater /      │           │
│  settings / shortcuts / layout / panel_dock / theme /       │           │
│  interaction / ime / i18n / osc52 / ai_tools / crash_report │           │
└──────────────────────────────┬──────────────────────────────┴───────────┘
                               │ Arc<AppService>（core 唯一 UI 入口）
┌──────────────────────────────▼──────────────────────────────────────────┐
│ crates/edgeterm-core                                                     │
│                                                                         │
│  app.rs  AppService：profiles/groups、会话生命周期、文件系统、传输、     │
│          导入导出、字体、外观……（异步方法直接返回 Result）              │
│  host.rs CoreEvent / ChannelHost（EventSink + ProgressSink 边界，背压）  │
│                                                                         │
│  store.rs（配置/凭据/后台写线程）  error.rs（ErrorCode 结构化错误）      │
│  model.rs（共享数据模型）          session/（各协议会话实现）            │
│  fs_local / local_scope / transfer_access / transfer_io                  │
│  ssh_config / fonts / graphics_compat / nvidia_quirk / logging           │
└──────────────────────────────┬──────────────────────────────────────────┘
                               │ tokio runtime（edgeterm-core 线程池）
         ┌─────────────────────┼──────────────────────┬──────────────────┐
         ▼                     ▼                      ▼                  ▼
      SSH/SFTP              FTP                  Telnet / 串口      本地 PTY
   (russh + tokio)    (阻塞线程 + suppaftp)    (tokio / owner 线程) (portable-pty)
```

设计不变量（由代码结构与注释明确）：

1. **core 不依赖任何 GUI 框架**（`crates/edgeterm-core/src/lib.rs:1-5`）。它只通过 `session::EventSink` / `ProgressSink` 两个 trait 向外汇报输出、状态、认证挑战和传输进度（`crates/edgeterm-core/src/session/mod.rs:40-62`），宿主实现位于 `crates/edgeterm-core/src/host.rs`。
2. **UI 只通过 `AppService` 和两个共享管理员访问 core**：GPUI 层持有一份 `service.store`（用于 `flush()`、`flush` 之外的少量直接访问）与 `service` 其他字段，但所有业务操作都走 `AppService` 上的方法。`AppService` 公开字段包括 `sessions`、`store`、`auth_prompts`、`host_key_changes`、`transfers`、`ssh_transports`、`transfer_access`、`local_scope`（`crates/edgeterm-core/src/app.rs:84-94`）。
3. **事件传递使用有界队列 + 背压**：`AppService::new` 建立容量 `EVENT_QUEUE_CAPACITY = 2048` 的 `async_channel`（`app.rs:42-44, 98-112`）；`ChannelHost::send` 在队列满时 `send_blocking` 而不是丢弃或无限堆积（`host.rs:44-56`）。
4. **会话输出先聚合再上报**：每个会话的 `OutputPump` 攒批，最大 64 KiB，读循环空闲时最多等 `OUTPUT_FLUSH_DELAY = 8ms` 再 flush（`session/mod.rs:25-29, 349-385`）；GPUI 侧再按最多 256 条事件一批应用（`crates/edgeterm-gpui/src/state.rs:1782-1813`）。
5. **所有本地持久化写盘都在专用后台线程**：`Store` 的 `Writer` 线程（`store.rs:1422-1510`）与 GPUI 设置的单写线程（`settings.rs:22-58`），通过 owner-only 临时文件 + rename 原子替换（`store.rs:1519`，`write_owner_only`）。

---

## 3. 模块地图

### 3.1 `crates/edgeterm-core/src/`

| 文件 | 职责（详见 02-core-analysis.md） |
| --- | --- |
| `lib.rs` | 导出 15 个模块；`nvidia_quirk` 仅 Linux/Unix 测试启用（`lib.rs:16-17`） |
| `app.rs` | `AppService`：唯一 UI 入口；全局 tokio runtime（`runtime()`，`app.rs:72`） |
| `host.rs` | `CoreEvent`（Output/State/AuthPrompt/Progress）、`ChannelHost`、`EventProgress` |
| `error.rs` | `ErrorKind`、`ErrorCode`（结构化错误码 + 英文模板/本地化键 + 参数）、`AppError`、`classify_message` |
| `model.rs` | `SessionProfile`/`SessionGroup`/`SessionInfo`/`AppData` 等序列化模型与 `split_command_line` |
| `store.rs` | 配置目录与便携模式、凭据保险库（HKDF + ChaCha20-Poly1305）、原子写入、损坏隔离、导入合并、外观/窗口记忆 |
| `session/mod.rs` | `EventSink`/`ProgressSink`、`SessionCommand`/`SessionHandle`/`SessionManager`、`SftpRequest`、`OutputPump`、公共辅助 |
| `session/ssh.rs` | SSH/SFTP：算法与 legacy 兼容、TOFU 主机密钥、认证与 keyboard-interactive、ProxyJump、共享传输、SFTP 请求实现 |
| `session/ftp.rs` | FTP：被动模式、编码探测、MLSD/LIST/NLST 降级、统一的 `SftpRequest` 实现 |
| `session/telnet.rs` | Telnet NVT 协议、本地行编辑/回显、NAWS/TTYPE、AutoLogin |
| `session/serial.rs` | 串口枚举、owner 线程读写与命令处理 |
| `session/local.rs` | 本地 PTY shell（login shell 规则、环境变量、命令队列、输出聚合） |
| `session/transfer.rs` | SFTP/FTP 共用的安全落盘、临时文件/备份/提交、上传计划、取消与进度节流 |
| `session/recording.rs` | 会话原始输出录制（文件名、原子独占创建、写线程与刷盘确认） |
| `session/auth.rs` | keyboard-interactive 挑战注册/等待/回答/超时 |
| `session/host_keys.rs` | 主机密钥变更待决策登记（TTL 10 分钟、最多 16 条） |
| `session/encoding.rs` | 终端编码解析与输入编码 |
| `session/locale.rs` | 本地 shell / SSH 的 `LANG` 选择 |
| `session/cwd.rs` | 本地/远端 shell 当前工作目录查询、主机名 |
| `fs_local.rs` | 本地文件枚举/操作、递归删除、可取消复制、拖拽暂存目录、权限重试 |
| `local_scope.rs` | Filer 展示过的目录白名单（写操作边界） |
| `transfer_access.rs` | ZMODEM/XMODEM 可用本地路径授权（文件/目录、读/写、最多 256 条） |
| `transfer_io.rs` | ZMODEM/XMODEM 分块磁盘 I/O（1 MiB 分块） |
| `ssh_config.rs` | OpenSSH `~/.ssh/config` 解析、预览与导入（含 ProxyJump 链） |
| `fonts.rs` | 系统字体枚举（名称、等宽、Nerd 符号能力）、Linux monospace 族 |
| `graphics_compat.rs` | 图形兼容模式环境变量注入与恢复 |
| `nvidia_quirk.rs` | Linux Wayland + NVIDIA 专有驱动崩溃组合规避 |
| `logging.rs` | 日志文件（1 MiB 轮转一份）与 panic hook 安装 |

### 3.2 `crates/edgeterm-gpui/src/`

| 文件 | 职责（详见 03-gpui-analysis.md） |
| --- | --- |
| `main.rs` | 入口：panic hook、日志、`AppService::new`、`Settings::load`、创建窗口与 `EdgeTermApp` |
| `state.rs` | `EdgeTermApp` 全部 UI 状态、会话/窗格/布局、窗口几何持久化、对话框与菜单模型、事件泵、core 事件应用、键盘分发 |
| `actions.rs` | 不绑定单一对话框的菜单动作：导入导出、Display 设置应用、更新、快捷键录制、profile/group CRUD、设置开关等 |
| `ui.rs` | 根渲染：菜单栏/菜单面板、Session 面板树、背景图、workspace 框架、右键菜单、崩溃页、`Render for EdgeTermApp` |
| `ui_dock.rs` | 停靠面板区域、分隔条与面板拖拽预览 |
| `ui_terminal.rs` | 工作区/分割布局/标签条/标签动画/终端渲染/gutter/查找覆盖/tmux 工作区 |
| `ui_files.rs` | Filer 面板与双栏文件工作区渲染、传输页脚、右键菜单 |
| `ui_sender.rs` | Sender 面板、紧凑条、头部、more 弹层 |
| `ui_dialogs.rs` | 全部模态对话框与剪贴板确认渲染 |
| `ui_settings.rs` | Display 设置、更新、快捷键、About、Message、SSH 配置导入对话框 |
| `dialogs.rs` | 对话框状态操作与按键路由：Session 表单、认证、确认、粘贴警告、提交、关闭逻辑 |
| `files.rs` | 文件浏览器操作：本地/远端加载、导航、建/删/改名、下载上传、拖入拖出、批量冲突、传输登记 |
| `file_selection.rs` | 文件列表选择模式、点击/范围选择、type-to-select、排序、批量冲突与替换提示 |
| `file_icons.rs` | Material Icon Theme 风格映射表（文件/扩展名/文件夹名 + 亮色变体）与 `IconAssets` |
| `terminal.rs` | `TerminalView`（vt100）、流式编码解码、OSC 解析（OSC 7/9/133/1337/3008/52 前缀）、选区、复制、查找缓冲、鼠标/历史辅助 |
| `find.rs` | 终端缓冲查找匹配引擎（大小写/整词/正则/范围） |
| `history.rs` | 命令历史镜像与补全建议排序 |
| `terminal_prompt.rs` | shell/bare/Windows/REPL/设备提示符识别 |
| `semantic.rs` | WindTerm 风格语义着色规则与行分类（带缓存） |
| `serialx.rs` | serialX 主题的语义高亮（`serialx_line`） |
| `osc52.rs` | OSC 52 剪贴板写入解析与扫描器（跨块） |
| `ai_tools.rs` | AI CLI 会话命令识别（claude/codex/gemini 等） |
| `tmux_protocol.rs` | tmux 控制模式 `DCS 1000p` 字节分帧、pane 标题重写、布局解析 |
| `tmux_client.rs` | tmux 控制模式命令客户端（请求/批处理/响应分发/超时） |
| `tmux.rs` | `TmuxSession`：窗格/窗口/布局同步、模式恢复、命令封装、语言上下文 |
| `xmodem.rs` | XMODEM / XMODEM-CRC / XMODEM-1K 协议与 `XmodemController` |
| `zmodem.rs` | ZMODEM 会话（基于 `zmodem2`）与 `ZmodemController` |
| `transfer.rs` | 终端传输公共设施：`TransferEvent`、分块文件读写桥、进度/字节格式化 |
| `remote_edit.rs` | 远端文件在本地应用中打开的副本监视与回写 |
| `sender.rs` | Sender 发送引擎、定时重复、作用域、保存/编辑/分页、右键菜单 |
| `settings.rs` | `Settings` 结构、默认值/夹取、异步写线程、导入导出字段映射 |
| `shortcuts.rs` | 可配置快捷键：`KeyChord`、命令表、默认绑定、序列化与冲突校验 |
| `layout.rs` | 窗格分割树（比例尺寸）、规范化、`pane_pixels` 像素尺寸计算（无间隙均分）、增删拆分、`SPLITTER_PX`（接缝透明命中区）/`MIN_PANE_PX` |
| `panel_dock.rs` | 面板与停靠槽模型（序列化、归一化） |
| `theme.rs` | 四套主题（Dark/Light/serialX Dark/serialX Light）与调色板 |
| `interaction.rs` | 指针拖拽状态机：面板停靠/分隔条/标签页拖放与自动滚动 |
| `ime.rs` | 文本输入法接入（`EntityInputHandler` 转发与 preedit） |
| `i18n.rs` | 本地化注册表、系统语言检测、诊断文本/结构化错误本地化、`LanguageContext` |
| `crash_report.rs` | panic 报告写入与崩溃页内容、最近错误记录、panic hook 安装 |
| `updater.rs` | GitHub Releases 检查/下载/安装/重启（裸二进制、AppImage、.deb、.msi） |

---

## 4. 启动流程

`crates/edgeterm-gpui/src/main.rs:57-154`（文件顶部 `main.rs:4` 的 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` 让 Windows 发布构建以 GUI 子系统启动，避免先弹出控制台窗口；调试构建保留控制台输出）：

1. `crash_report::install_panic_hook()`（`main.rs:58`）与 `edgeterm_core::logging::install()`（`main.rs:59`）。
2. `let (service, events) = AppService::new();`（`main.rs:60`）——加载 `Store`、创建容量 2048 的事件队列；随后 `Settings::load()`（`main.rs:61`，读取 `config_dir()/gpui-settings.json` 并初始化 i18n 目录）；读取上次窗口几何 `service.startup_window()`（`main.rs:62`）。
3. `application().with_assets(file_icons::IconAssets).run(...)`（`main.rs:64`）打开窗口：
   - 恢复上次窗口大小（宽/高下限 800×500；`maximized` 时以 `WindowBounds::Maximized(restore_bounds)` 打开），首次默认 1300×820，`WindowBackgroundAppearance::Opaque`，`app_id = "edgeterm"`（`main.rs:68-91`）。
   - 非 macOS 设置 `TitlebarOptions::appears_transparent = true` 并请求 `WindowDecorations::Client`：Windows 依据 `appears_transparent` 隐藏系统标题栏（不再出现系统标题栏及其重复控制按钮），由应用自绘标题栏与窗口按钮；macOS 保留原生标题栏与系统红绿灯（`main.rs:92-105`）。
4. 在窗口回调里构造 `EdgeTermApp::new(service, events, settings, window, cx)`（`main.rs:108-117`），并聚焦其 `focus` handle。
5. `on_window_should_close`（`main.rs:123-152`）：
   - 若存在 `Connected`/`Connecting` 会话且 `quit_confirm` 开启且未处于 `quitting`，打开 `Dialog::ConfirmQuit` 并阻止关闭；
   - 否则在返回 `true`（放行退出）前同步执行 `app.persist_window_geometry(window)`、`app.service.store.flush()` 与 `Settings::flush()`，保证队列中的写盘任务落盘。

`EdgeTermApp::new`（`state.rs:1455-1642`）初始化顺序：

- 读取 `service.list_profiles()`、`list_session_groups()`、`list_sender_commands()`、`list_serial_ports()`、`recovery_warnings()`、系统 monospace 字体与最多 2 个符号回退字体（`state.rs:1476-1496`）；
- 背景图路径失效时自动清空该设置并保存（`state.rs:1500-1504`）；
- 按 `suggestions_enabled` 载入命令历史（`state.rs:1504-1507`）；
- 创建 transfer / remote-edit 事件通道与 `RemoteEdits`（`state.rs:1508-1510`）；
- 构造根窗格 `pane-1`、初始布局 `LayoutNode::leaf`（`state.rs:1520-1523`）；
- 注册窗口尺寸监听 `observe_window_bounds` 并记录初始几何（`state.rs:1616-1620`）；
- 载入本地 home 目录到 Filer（`state.rs:1620-1622`）；
- 启动后台循环：core 事件泵（`start_event_pump`）、传输事件泵、远程编辑事件泵、崩溃监视、光标闪烁（530ms）、活动动画（33ms/100ms 自适应），并在 1.5s 后自动检查更新（`state.rs:1628-1639`）。

---

## 5. 运行时与并发模型

### 5.1 线程与任务总览

| 执行体 | 归属 | 说明 |
| --- | --- | --- |
| GPUI 主线程 / 前台执行器 | `edgeterm-gpui` | 渲染、输入、状态变更；`EdgeTermApp` 的所有 `&mut self` 动作都在这里 |
| tokio 多线程 runtime `edgeterm-core` | `core::app::runtime()`（`app.rs:72-81`） | SSH/SFTP、FTP 连接、Telnet、cwd 查询、本地文件异步操作的公共 runtime；`AppService` 的 `async fn` 在其上轮询 |
| 兜底 runtime `edgeterm-session` | `session::spawn_detached`（`session/mod.rs:82-116`） | 当 `SharedTransport` 等被在没有 runtime 的线程（如 UI 事件循环）丢弃时，仍能异步发送 disconnect |
| 每会话任务/线程 | `session/*` | SSH/Telnet/SSH-SFTP 为 tokio 任务；本地 shell 为 PTY 读取线程 + 输出聚合线程 + 命令队列线程（`session/local.rs:48-130` 注释）；串口为阻塞 owner 线程（返回值用于关闭时 join）；FTP 连接在 `spawn_blocking` 完成，随后启动 owner 线程（`session/ftp.rs:188`，`app.rs:334-349`） |
| `edgeterm-store` 线程 | `store::Writer`（`store.rs:1434-1510`） | 串行执行所有 store 文件写盘与 `flush` 屏障；线程起不来时回退为调用方直写 |
| `edgeterm-settings` 线程 | `settings.rs:22-58` | 串行写 `gpui-settings.json`；`Settings::flush()` 通过屏障等待 |
| `edgeterm-open` 回收线程 | `app.rs:46-66` `spawn_detached` | 打开文件/URL/外部程序时不等待子进程，由回收线程 `wait()` 防止僵尸；Windows 下为 `cmd /C start` 等启动器加 `CREATE_NO_WINDOW`，避免弹出控制台窗口 |
| 其它短线程 | `fs_local` 拖拽清理、录制写线程等 | 见 02-core-analysis.md |

### 5.2 事件传递与背压

1. 会话读循环把字节写入 `OutputPump::push`（`session/mod.rs:368-376`）：同时喂给 `Recorder`（若开启录制）并追加到 64 KiB 缓冲，达到阈值立即 `flush()`；读循环空闲时等待 `OUTPUT_FLUSH_DELAY`（8ms）后 flush（本地 `session/local.rs:128-150`，SSH `session/ssh.rs:2017-2050`，Telnet `session/telnet.rs:704-780`，串口读超时即空闲 `session/serial.rs:105-115`）。
2. `ChannelHost` 把一次 flush 转成 `CoreEvent::Output { id, data }`；`ChannelHost::send` 对满队列执行阻塞发送（`host.rs:33-57`），从而把压力传回读循环（TCP/PTY 流控），而不是丢数据或无限涨内存。
3. GPUI 的 `start_event_pump`（`state.rs:1782-1813`）`recv().await` 后连续 `try_recv` 直到 256 条，然后在**一次** `this.update(cx, ...)` 中逐条 `handle_core_event` 并只 `cx.notify()` 一次。
4. `handle_core_event`（`state.rs:3110-3212`）：
   - `Output`：若 tmux 控制模式可见则原样交给终端；否则若 XMODEM 活跃则 `xmodem.consume`；否则经 `zmodem.consume` 过滤出属于终端的字节，再交给 `feed_session_output`（页面不可见时也照常写入缓冲，仅影响绘制成本）。
   - `State`：`connected`/`closed`/`error` 更新 `ConnState`、写入结束/错误提示行、清理活动状态、断开 tmux、提示会话对话框连接成功/失败。
   - `AuthPrompt` → 打开认证对话框；`Progress` → 更新对应传输进度。

### 5.3 输入路径

- 普通文本：`EdgeTermApp::write_session_input`（`state.rs:3214-3229`）——tmux 可见时路由到活动 pane，否则 `AppService::write_session` → `SessionManager::write_text`（按会话编码编码、4 MiB 上限、`try_send` 到容量 256 的命令队列，`session/mod.rs:267-302`）。
- 二进制协议数据（X/YMODEM）：`write_session_bytes` → `SessionManager::write_confirmed`（`session/mod.rs:304-314`），等待 owner 真正写入并 flush 后回复，提供背压。
- resize：`AppService::resize_session` → `SessionCommand::Resize`（`app.rs:522-525`）。
- 写入失败不会静默：`SessionManager::dispatch` 对满队列返回 `retry` 错误（"session … is busy; the command was not queued"），UI 侧以 toast/错误文本提示。

### 5.4 文件与传输

- 远端文件系统统一抽象：`SftpRequest::{Home, List, Canonicalize, Mkdir, CreateFile, Remove, Rename, Download, DownloadDirectory, Upload, UploadDirectory}` 与 `SftpResponse`（`session/mod.rs:118-180`）；SSH 由 russh-sftp 实现，FTP 由 suppaftp 实现。
- 进度通过 `ProgressSink`（`AppService` 创建带 transfer id 的 `EventProgress`，`app.rs:114-120`、`host.rs:95-113`）回到 `CoreEvent::Progress`；SFTP/FTP 侧由 `ProgressReporter` 节流到 50ms 一次（`session/transfer.rs:330-368`）。
- 传输可取消：`Transfers` 管理活动传输的 `CancelFlag`（`session/transfer.rs:376-475`），复制在分块之间检查并清理半成品/回滚备份。
- ZMODEM/XMODEM 的本地磁盘 I/O 不经 WebView，而是经 `AppService` 的 `zmodem_*` 方法（`app.rs:859-877`）在 `transfer_io.rs` 中以 1 MiB 分块、基于 `TransferAccess` 授权路径完成。

### 5.5 定时器与后台循环（GPUI）

| 循环/定时器 | 位置 | 说明 |
| --- | --- | --- |
| core 事件泵 | `state.rs:1782` | 见上，批量 256 |
| 传输事件泵 | `state.rs:3363` | 消费 `TransferEvent`（notices、终端字节、ZMODEM 文件选择/保存路径、XMODEM 请求） |
| 远程编辑事件泵 | `state.rs:3317` | 消费 `RemoteEditEvent`，更新 toast/通知 |
| 崩溃监视 | `state.rs:3302` | 检查待展示的崩溃报告 |
| 光标闪烁 | `state.rs:1866-1895` | 530ms 周期；仅当有可见终端且设置开启时切换 `cursor_visible`，空窗口不重绘 |
| 活动动画 | `state.rs:1833-1855` | 有后台标签运行/完成粒子时 33ms tick，否则 100ms 低频轮询 |
| 启动更新检查 | `state.rs:1634-1639` | 启动 1.5s 后触发 `start_update_check(false)` |
| 窗口几何保存 | `state.rs:2804` / `2831` | `observe_window_bounds` 触发 `note_window_geometry`，尺寸变化后 400ms 防抖写入 `appearance.json`；退出前由 `persist_window_geometry` 立即落盘 |

---

## 6. 数据与安全

### 6.1 持久化文件

配置目录由 `store::config_dir()` 决定：便携模式下为可执行文件旁的 `data/`（`portable_data_dir`，`store.rs:1396`），否则 `dirs::config_dir()/EdgeTerm`（`store.rs:1408`）。文件与职责：

| 文件 | 写入方 | 内容 |
| --- | --- | --- |
| `sessions.json` | core `Store` | 公开 `SessionProfile` 列表（不含密码/口令） |
| `credentials.json` | core `Store` | 加密凭据信封（`encrypted/kdf/cipher/salt/nonce/ciphertext`）或旧明文映射（加载时迁移封印） |
| `session_groups.json` | core `Store` | `SessionGroup` 列表 |
| `sender_commands.json` | core `Store` | `SavedCommand`（上限 1000） |
| `command_history.json` | core `Store` | `CommandHistoryEntry`（上限 5000，单条 500 字符） |
| `appearance.json` | core `Store` | 启动主题、图形兼容开关、窗口几何 |
| `gpui-settings.json` | gpui `Settings` | 全部界面/终端/快捷键/面板/发送器等设置（`settings.rs:151-245`） |
| `backgrounds/` | core | 背景图副本（≤ 8 MiB，png/jpg/jpeg/webp/gif/bmp） |
| `i18n/`（可选） | 用户 | `config.json` 与 `<lang>.json` 自定义语言包/覆盖（`i18n.rs:1-13`） |

所有写入共用 `write_owner_only`：同目录生成 `.edgeterm-<pid>-<serial>.tmp`、Unix 0600、写完 `sync` 后 rename（`store.rs:1516-1545`）。加载时无法解析的文件会被改名隔离为 `.corrupt-<stamp>` 并记录恢复警告；存在未恢复的恢复警告时写操作被 `ensure_recovery_writes_allowed` 拒绝，避免空内存默认值覆盖原文件（`store.rs:824-880, 1254-1300`）。

### 6.2 凭据保险库

- 密钥材料：`EdgeTerm\0{machine_id}\0{username}`（`store.rs:102-116`）；HKDF-SHA256 + 文件内 16 字节随机盐 → 32 字节密钥；ChaCha20-Poly1305 + 12 字节 nonce（`store.rs:59-97`）。
- 每次重新加密使用新盐（`VaultKey::fresh`）；文件跨机器/跨账户无法解密；同用户同机器上的进程可重新派生密钥（文档注释明确其边界，`store.rs:66-71`）。
- 加载旧版把密码写在 `sessions.json` 里的档案时，会抽取到内存凭据表并重写 `sessions.json` 与加密凭据（`store.rs:258-295`）。
- `list_profiles`、导出、预览均经 `redact_profile` 剥离秘密（`store.rs:695-720, 1063`）。

### 6.3 访问控制摘要

| 机制 | 保护对象 | 位置 |
| --- | --- | --- |
| `TransferAccess` | ZMODEM/XMODEM 本地读写；仅来自原生对话框/系统拖入授权；最多 256 条；文件精确、目录递归、区分读写 | `transfer_access.rs:18-130` |
| `LocalScope` | Filer 本地写操作（建/删/改名/复制目标）；仅允许 `local_list` 展示过的目录 | `local_scope.rs:40-160`、`app.rs:544-548` |
| `checked_absolute` / 扩展名校验 | 数据导入导出路径（绝对、无 `..`、`.edgeterm`、≤ 64 MiB） | `app.rs:188-243`、`store.rs:1016-1040` |
| 路径净化与符号链接拒绝 | 远端文件名 → 本地子路径、上传计划、目录遍历；递归删除拒绝根且不跟随符号链接 | `session/transfer.rs:25-80, 206-330`、`fs_local.rs:350-428` |
| 主机密钥变更一次性 id | 接受变更时从后端登记中取回握手所见的公钥 | `session/host_keys.rs:16-64`、`app.rs:471-478` |
| 认证挑战一次性/超时 | keyboard-interactive 回答一次性、180s 超时、不落盘 | `session/auth.rs:26-92` |
| 本地作用域内临时目录 | 远程编辑与拖拽暂存目录私有权限（Unix 0700）并拒绝符号链接 | `fs_local.rs:634-697`（GPUI 侧远程编辑路径） |

### 6.4 错误模型与本地化

- core 返回 `AppError`（`error.rs:546-623`），携带 `Kind`（`Retry`/`Cancelled`/`Protocol`/`Environment`/`Other`）、`ErrorCode`（见 02 文档）、有序参数和英文消息；`Display` 只输出消息文本，便于跨越异步任务/通道。
- `ErrorCode::template()` 给出英文模板（同时作为本地化键），`classify_message` 可把丢失类型后的消息重新识别回结构化错误码（`error.rs:234, 675-680`）。
- GPUI 侧 `i18n::localize_app_error` / `localize_diagnostic_text` 将结构化错误按模板 + 参数本地化；`EdgeTermApp::error_text` 统一走这条路径（`i18n.rs:527-585`，`state.rs:1658-1662`）。
- 少量操作系统/第三方库原始错误保持 `ErrorCode::External`，按原样展示。
- 界面文案全部经 `tr`/`tr_args`/`tr_format`/`t` 查表；`scripts/check-i18n.py` 在 CI 中校验所有字面量键在各语言包中存在、占位符一致且无重复键。

---

## 7. 构建、测试与质量门禁

- 常用命令（README 与 `scripts/check.sh`）：`cargo test --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo fmt --all --check`、`python3 scripts/check-i18n.py`。
- CI（`.github/workflows/ci.yml`）在 Ubuntu 22.04 上安装 X11/Wayland/字体等系统依赖，依次运行翻译键检查 → 格式 → clippy（`-D warnings`）→ `cargo check --workspace --all-targets --locked` → `cargo test --workspace --locked`。
- 当前测试规模：core **127 passed / 2 ignored**，gpui **129 passed**（`cargo test --workspace`，2026-12-27 本机）。单元测试就近放在各模块 `#[cfg(test)] mod tests` 中；`edgeterm-core/src/tests/mod.rs` 只放公共测试构造函数 `profile(kind)`。
- **没有端到端 GUI 自动化测试**：GPUI 窗口需要图形会话；终端缓冲、tmux 协议、X/ZMODEM、文件选择等纯逻辑通过无头单元测试覆盖。

---

## 8. 设计要点与限制

1. **纯 Rust 单进程**：去掉了 Tauri/WebView 的 JSON IPC、安全边界和前端 JS 运行时；代价是 GPUI 自绘所有控件（菜单、下拉、滚动条、文本输入与 IME 都需要自行实现，见 `ime.rs`、`ui.rs` 的 `ClickExt` 等）。
2. **背压链完整**：命令队列（256）→ 会话命令 `try_send`（满则报错给 UI）→ 输出泵（64 KiB / 8ms）→ 事件队列（2048，满则阻塞生产者）→ UI 批量 256 条处理。二进制写入走 `WriteConfirmed` 逐块确认，避免队列堆积。
3. **UI 线程不做阻塞 I/O**：store 与 settings 各有写线程，导出/导入 `read_app_data` 之外的文件操作在 `app.rs` 中通过 `spawn_blocking`/异步 I/O 执行；Filer 的本地浏览在 GPUI 侧通过后台任务加载（`files.rs:194-265` 的 `run_local_side_op`）。
4. **错误结构化**：核心层已完成从自由文本到 `ErrorCode` 模板 + 参数的迁移；但 `AppError` 仍以消息字符串作为 `Display`，第三方/OS 错误保留 `External`，这部分不会被本地化。
5. **死代码已清理**：`main.rs` 的全局 `#![allow(dead_code)]` 已移除，不可达的旧 Settings 对话框、重复实现与未接线辅助 API 已删除；`--force-warn dead_code` 对 gpui 主程序为零告警（core 仅 Linux 平台条件使用的 `fonts.rs::parse_fc_family` 在该平台正常使用）。
6. **平台差异**：Windows 暂不支持本地 shell 的 cwd 查询（`error.rs` 的 `CwdUnsupportedWindows`）；macOS 保留系统窗口按钮、无自绘按钮；Linux 有 NVIDIA/图形兼容规避逻辑（`graphics_compat.rs`、`nvidia_quirk.rs`）。
7. **文档时效**：本文与配套文档基于 `gpui @ 6d5e710` 代码与 `cargo test` 结果生成；GPUI 层在最近提交中仍在快速演进（例如 i18n 的 `ui_language` 刚改为 `Option` 以跟随系统语言），改动后行号可能漂移，请以函数名/类型名定位为准。
