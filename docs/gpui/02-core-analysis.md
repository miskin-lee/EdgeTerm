# EdgeTerm 核心层分析（crates/edgeterm-core）

> 对应提交：`gpui @ 6d5e710`；版本 `2.0.2-gpui-oi-io1`
> 范围：`crates/edgeterm-core/src/**`（不含测试模块内部，测试在各模块 `#[cfg(test)]` 中）
> 引用约定：路径相对 `crates/edgeterm-core/src/`；`session/xxx.rs` 指 `session/` 子目录。

---

## 1. 分层与模块关系

```
            ┌──────────────────────────────┐
            │ app.rs  AppService           │  唯一 UI 入口（同步/异步方法）
            └──────┬───────────────┬───────┘
                   │               │
      ┌────────────▼────┐   ┌──────▼─────────────┐
      │ store.rs        │   │ session/mod.rs     │
      │ 配置/凭据/写线程 │   │ EventSink/Manager   │
      └─────────────────┘   └──────┬─────────────┘
                                   │
        ┌──────────────┬───────────┼────────────┬─────────────┐
        ▼              ▼           ▼            ▼             ▼
   session/ssh    session/ftp   session/telnet  serial    session/local
        │              │
        └──────┬───────┘
               ▼
      session/transfer.rs（安全落盘/临时文件/备份/进度）
      session/recording.rs、auth.rs、host_keys.rs、encoding.rs、
      locale.rs、cwd.rs

  支撑模块：error.rs（结构化错误）、model.rs（数据模型）、host.rs（事件边界）、
  fs_local.rs / local_scope.rs / transfer_access.rs / transfer_io.rs（本地文件）、
  ssh_config.rs（~/.ssh/config 导入）、fonts.rs、graphics_compat.rs、
  nvidia_quirk.rs、logging.rs。
```

`lib.rs:7-22` 导出上述模块；`nvidia_quirk` 仅在 `linux` 或 `all(test, unix)` 下编译（`lib.rs:16-17`）。

---

## 2. `app.rs` — AppService（唯一 UI 入口）

### 2.1 结构与运行时

- 常量：`MAX_APP_DATA_BYTES = 64 MiB`、`MAX_BACKGROUND_BYTES = 8 MiB`、`EVENT_QUEUE_CAPACITY = 2048`（`app.rs:40-44`）。
- `runtime()`（`app.rs:75-84`）：进程级 tokio 多线程 runtime（线程名前缀 `edgeterm-core`），SSH/SFTP/FTP/Telnet 及需要 `spawn_blocking` 的文件操作共用。
- `spawn_detached`（`app.rs:50-69`）：`Command::spawn` 后交给 `edgeterm-open` 线程 `wait()`，打开路径/URL/外部应用不阻塞调用方；Windows 下先给命令加上 `CREATE_NO_WINDOW`，避免无控制台的 GUI 进程通过 `cmd /C start` 打开文件/URL 时弹出控制台窗口。
- `AppService` 字段（`app.rs:87-97`）：`sessions: SessionManager`、`store: Store`、`auth_prompts: AuthPrompts`、`host_key_changes: HostKeyChanges`、`transfers: Transfers`、`ssh_transports: SshTransports`、`transfer_access: TransferAccess`、`local_scope: LocalScope`、`host: ChannelHost`。
- `AppService::new()`（`app.rs:101-115`）：创建有界事件通道并载入 `Store::load()`，返回 `(Arc<Self>, Receiver<CoreEvent>)`。
- `event_sink()` / `progress(transfer)`（`app.rs:117-123`）分别返回 `Arc<dyn EventSink>` 与带 transfer id 的 `Arc<dyn ProgressSink>`。

### 2.2 公开 API 分组

| 分组 | 方法（`app.rs` 行号） | 说明 |
| --- | --- | --- |
| 档案/分组 | `list_profiles`(119)、`recovery_warnings`(123)、`save_profile`(127)、`duplicate_profile`(131)、`delete_profile`(135)、`list_session_groups`(139)、`save_session_group`(143)、`delete_session_group`(147) | 透传 `Store`，返回 `Result` |
| Sender/历史 | `list_sender_commands`(153)、`save_sender_command`(157)、`delete_sender_command`(161)、`list_command_history`(165)、`record_command`(169)、`delete_command_history`(173)、`clear_command_history`(177) | 透传 `Store` |
| 数据导入导出 | `export_session_data`(183)、`export_settings_data`(198)、`read_app_data`(217)、`import_app_data`(231) | 仅接受 `.edgeterm` 绝对路径无 `..`；导出不含秘密；`export_settings_data` 只写 `settings`；`read_app_data` 有界读取（≤64 MiB）、校验 `app`/`format` 并剥离凭据；`import_app_data` 拒绝空会话数据 |
| SSH 配置导入 | `default_ssh_config_path`(242)、`read_ssh_config`(244)、`import_ssh_config`(254) | 经 `ssh_config::{preview, parse_file, import}`，`Context::from_environment()` |
| 会话 | `open_session`(270)、`accept_host_key`(466)、`answer_auth_prompt`(475)、`close_session`(479)、`list_sessions`(500)、`write_session`(504)、`write_session_bytes`(508)、`resize_session`(512)、`session_cwd`(517) | 见 2.3 |
| 配置查询 | `default_recording_dir`(521)、`list_serial_ports`(525) | |
| 本地文件 | `local_home`(531)、`local_hostname`(535)、`local_list`(539)、`local_parent`(545)、`local_mkdir`(549)、`local_create_file`(554)、`local_is_directory`(559)、`open_local_path`(563)、`open_with_dialog`(581)、`open_url`(600)、`open_local_with_app`(618)、`local_rename`(635)、`local_remove`(641)、`local_copy_into`(655) | `local_list` 会把结果目录登记进 `LocalScope`；写操作先 `require_entry`/`require_dir`；`open_*` 用 `spawn_detached` |
| 远端文件 | `sftp_home`(670)、`sftp_list`(674)、`sftp_canonicalize`(678)、`sftp_mkdir`(686)、`sftp_create_file`(691)、`sftp_rename`(698)、`sftp_remove`(705)、`sftp_download`(729)、`sftp_upload`(756)、`sftp_download_directory`(784)、`sftp_upload_directory`(812)、`cancel_transfer`(839)、`grant_transfer_path`(845) | 组装 `SftpRequest`；下载/上传及目录传输方法以 `checked_absolute` 校验本地路径，并要求 `LocalScope` 允许或 `TransferAccess` 已授权（`app.rs:737-846`）；`sftp_remove` 只作用于远端路径 |
| ZMODEM/XMODEM 磁盘 | `zmodem_file_info`(849)、`zmodem_read_chunk`(853)、`zmodem_create_file`(857)、`zmodem_write_chunk`(861)、`zmodem_finish_file`(865) | 经 `transfer_io`，只接受 `TransferAccess` 已授权路径 |
| 字体/外观 | `list_system_fonts`(871)、`system_monospace_family`(875)、`save_startup_theme`(881)、`save_startup_compatibility_mode`(885)、`save_background_image`(889)、`background_image_path`(933)、`read_background_image`(943)、`delete_background_image`(959) | 背景图校验格式/大小、复制到配置目录并清理未引用的旧副本 |
| 工具 | `progress_callback`(1045)、`block_on`(1052) | `block_on` 供 UI 层在非 async 上下文中执行 core future |

### 2.3 `open_session` / `start_session` 流程

`open_session`（`app.rs:277-296`）调用 `start_session`（`app.rs:297-472`）并在非取消错误时写日志：

1. **会话 id 与连接取消登记**：id 为空则生成 UUID；`ssh_transports.begin_connect(&id)` 返回 `ActiveConnect`，若已取消立即返回 `ConnectionClosed` 风格错误（`app.rs:306-316`）。
2. **档案解析与密码合并**：`profile.id` 非空时从 `store.get` 取出已保存档案并 `merge_secrets`（Dialog 新输入的非空密码/口令覆盖旧值，否则沿用已存值）；否则使用内联 profile（快速连接）（`app.rs:317-324`）。
3. **命令通道**：`tokio_mpsc::channel(COMMAND_QUEUE=256)`；`make_info` 生成 `SessionInfo`；录制器按 `profile.record` 按需创建（SSH/SFTP 在握手成功后创建，避免认证失败留下空文件）（`app.rs:325-333, 425`）。
4. **按协议启动**（`app.rs:336-462`）：
   - `Ftp`：`spawn_blocking(ftp::connect)` 后 `ftp::spawn` 启动 owner 线程，并保留控制 socket 克隆用于关闭时 `shutdown` 唤醒阻塞读；
   - `Local`：`local::spawn(..., cols, rows)` 启动 PTY 线程；
   - `Serial`：`serial::spawn` 返回 owner 线程 `JoinHandle`；
   - `Telnet`：`telnet::connect().await` 后 `telnet::spawn`，附加 `AutoLogin::new(&profile, now)`；
   - `Ssh`：优先尝试 `reuse_session_id` 对应的 `SshTransports::get` → `connect_on` 复用已认证传输；否则 `AuthPrompter::ui(...)` + `ssh::connect(profile, jump_chain, prompter, cancel, cols, rows)`；返回 `HostKeyChanged` 时注册一次性 id 并直接返回 `OpenSessionOutcome::HostKeyChanged`；成功后 `ssh_transports.register(&id, ...)` 再 `ssh::spawn`；
   - `Sftp`：同样支持复用（`connect_sftp_on`）或 `ssh::connect_sftp`（新认证），`ssh::spawn_sftp` 无终端界面。
5. **登记会话**：`sessions.insert(SessionHandle { info, tx, encoding: terminal_encoding(&profile), owner_thread, close_cancel, close_socket })`，返回 `Connected { info }`（`app.rs:463-471`）。

`close_session(id, cancel_pending)`（`app.rs:492-511`）：撤销连接中状态并注销 SSH 传输映射 → 移除 `SessionHandle` → 置位 `close_cancel` → 若是 FTP 则 `close_socket.shutdown(Both)` → 发送 `SessionCommand::Close` 并丢弃发送端 → 串口会话 `join` owner 线程并处理 panic 错误。

`accept_host_key(id)`（`app.rs:479-486`）：`host_key_changes.peek(id)`（过期/未知返回错误）→ `ssh::accept_host_key(host, port, public_key)` 重写 `known_hosts` → 成功后 `forget(id)`。

---

## 3. `host.rs` — 宿主事件边界

- `CoreEvent`（`host.rs:15-31`）：
  - `Output { id, data: Vec<u8> }`（来自 `EventSink::output`，保证非空）；
  - `State { id, state: String, message: Option<String> }`；
  - `AuthPrompt(AuthPrompt)`；
  - `Progress { transfer: Option<String>, progress: TransferProgress }`。
- `ChannelHost`（`host.rs:35-57`）：包装 `async_channel::Sender<CoreEvent>`；`send` 先判关闭，再 `try_send`，队列满时 `send_blocking`，实现背压且不丢事件。
- `impl EventSink for ChannelHost`（`host.rs:59-81`）：`output` 忽略空字节；`auth_prompt` 返回是否成功入队（false 表示 sink 已不可达，认证应放弃）。
- `CallbackProgress`（`host.rs:85-91`）：把进度转发给回调；`EventProgress`（`host.rs:95-113`）：带 `transfer` id 转发到 `CoreEvent::Progress`。

---

## 4. `error.rs` — 结构化错误模型

- `ErrorKind`（`error.rs:8-20`）：`Retry` / `Cancelled` / `Protocol` / `Environment` / `Other`。调用方（尤其 UI）可据此区分“可重试”“用户取消”“协议拒绝”“环境失败”。
- `ErrorCode`（`error.rs:29` 起，约 150 个变体）：EdgeTerm 自身产生的稳定错误标识，覆盖背景图、数据文件、SFTP/FTP、主机密钥、认证、cwd、跳板链、分组、凭据保险库、存储写线程、传输、已知主机解析、SSH 握手、录制、串口等类别；`External` 表示 OS 或第三方库原始错误。
- `ErrorCode::template()`（`error.rs:234` 起）：每个变体对应英文模板与本地化键，`{name}` 占位符按 `AppError::params` 顺序填充，例如 `"connection for {id} was closed"`、`"EdgeTerm data file is larger than {size} MiB"`。
- `AppError`（`error.rs:548-608`）字段：`message`、`kind`、`code`、`params`；构造器 `new` / `cancelled` / `retry`（556/567/578）都会调用 `classify_message` 尝试归类；访问器 `kind()`/`code()`/`params()`/`message()`。
- `Display` 只输出 `message`（`error.rs:610-614`），`Serialize` 输出字符串（`618-622`），便于错误穿过通道后仍携带文本。
- `From` 映射（`error.rs:631-671`）：`io::Error` → `Environment`；`russh::Error`、`russh::keys::Error`、`russh_sftp` 错误、`suppaftp::FtpError`、`serialport::Error` → `Protocol`；解析/JSON → `Other`；`String`/`&str` → `new`。
- `classify_message(message) -> (ErrorCode, Vec<String>)`（`error.rs:675-680`）：先查静态消息表（`static_code`，682 起），再查带参数的动态解析；无法识别返回 `(External, [])`。这是 UI 层 `localize_diagnostic_text` 能把“字符串化后的错误”还原为本地化错误的基础。

---

## 5. `model.rs` — 共享数据模型

- 枚举：
  - `SessionKind { Local, Ssh, Ftp, Sftp, Serial, Telnet }`（`model.rs:5`）
  - `Theme { Dark, Light, SerialxDark, SerialxLight }`（`model.rs:19`，kebab-case，用于启动背景色）
  - `AuthKind { Password(默认), PublicKey, Agent }`（`model.rs:37`）
  - `OpenSessionOutcome::Connected{info}` / `HostKeyChanged{change}`（`model.rs:361`）
  - `LineEnding { None, Lf, Crlf }`（`model.rs:368`）
  - `CommandScope`：`Global` / `Kind{kind}` / `Group{id}` / `Profile{id}`（`model.rs:395`）
- `SessionProfile`（`model.rs:48-170`）：发出/存储用档案，字段涵盖身份与外观、终端文本（`encoding`/`locale`/`backspace`/`record`/`record_dir`/`confirm_close`）、本地（`shell`/`cwd`）、网络（`host`/`port`/`username`/`auth`/`password`/`private_key_path`/`passphrase`）、SSH（`jump_profile_id`/`legacy_compat`/`auto_sftp`）、串口（`port_name`/`baud_rate`/`data_bits`/`stop_bits`/`parity`/`flow_control`）。秘密字段在 Store 层被抽离到凭据保险库，不在公开列表/导出中出现。
  - `MAX_JUMP_HOPS = 8`（`model.rs:172`）
  - 辅助：`is_ssh_transport`(177)、`fold_legacy_compat`(186，旧 `legacyAlgorithms`/`lenientKeyEncoding` 字段折叠)、`auto_sftp_enabled`(210，缺省开，旧兼容档案缺省关)、`shell_command_line`(217)、`address`(227)、`protocol`(258)。
- 其它类型：`SessionGroup`(274)、`SessionInfo`(287，含 `supports_remote_files`)、`HostKeyChange`(304)、`AuthPromptField`/`AuthPrompt`(329/342)、`CommandHistoryEntry`(377)、`SavedCommand`(412)、`AppData`(449)、`DataSummary`(468)、`RemoteEditPath`(479)、`LocalCopySummary`(488)、`FileEntry`(497)、`DirListing`(512)、`ZmodemFileInfo`(522)、`SerialPortDesc`(531)。
- 常量：`APP_DATA_APP = "EdgeTerm"`、`APP_DATA_FORMAT = 3`、`APP_DATA_EXTENSION = "edgeterm"`（`model.rs:430-440`）。
- `split_command_line(line, windows)`（`model.rs:547-611`）：把 Shell 字段拆为 argv——空白分词、双引号分组并保留 `""` 空参数；Unix 额外支持单引号、双引号内转义和未引用反斜杠；Windows 反斜杠作路径字符；未闭合引号返回错误。
- `default_shell()`（`model.rs:613-622`）：Windows 取 `COMSPEC` 或 `powershell.exe`；其它取 `SHELL` 或 `/bin/bash`。

---

## 6. `store.rs` — 存储、凭据与持久化

### 6.1 文件布局与常量

- 路径辅助：`credentials_path_for`(1373)、`groups_path_for`(1377)、`sender_commands_path_for`(1381)、`command_history_path_for`(1385)、`appearance_path_for`(1389)；`portable_data_dir()`(1398) 检查可执行文件旁 `data/`；`config_dir()`(1410) 返回便携目录或 `dirs::config_dir()/EdgeTerm`。
- 上限：`MAX_SAVED_COMMANDS = 1000`、`MAX_COMMAND_HISTORY = 5000`、`MAX_HISTORY_COMMAND_LEN = 500`（`store.rs:20-22`）。
- 文件：`sessions.json`、`credentials.json`、`session_groups.json`、`sender_commands.json`、`command_history.json`、`appearance.json`（后者的 `Appearance`/`WindowGeometry` 定义在 892/910）；背景图副本位于配置目录 `backgrounds/`（由 `app.rs:897-977` 管理）。

### 6.2 凭据保险库

- 磁盘信封 `EncryptedCredentials`（`store.rs:42-50`）：`encrypted: true`、`kdf: "hkdf-sha256"`、`cipher: "chacha20-poly1305"`、`salt`、`nonce`、`ciphertext`；`CredentialsFile` 以 `#[serde(untagged)]` 兼容旧明文 `HashMap<String, StoredSecrets>`（`store.rs:52-57`）。
- `VaultKey`（`store.rs:72-97`）：`from_salt` 用 HKDF-SHA256 从 `machine_key_material()` 提取并以 `VAULT_INFO = b"EdgeTerm credentials.json v1"` 扩展出 32 字节密钥；`fresh()` 每次生成 16 字节随机盐（系统 RNG 失败直接 panic，因为无熵时 SSH 等也不可用）。
- `machine_key_material()`（`store.rs:102-116`）：`EdgeTerm\0{machine_id}\0{USER|USERNAME}`，进程内缓存。`machine_id()` 按平台实现（macOS `ioreg`、Windows 注册表、Linux `/etc/machine-id` 系列），取不到时退化为只绑定用户名并记错误日志。
- 安全边界：仅保护静态文件；同一账户下的进程可重新派生密钥（注释 `store.rs:66-71`）。

### 6.3 加载、迁移与恢复

`Store::load_from(path)`（`store.rs:222-299`）：

1. 通过 `read_json_or_recover` 读取 `sessions.json`、`credentials.json`、分组、Sender、历史；JSON 损坏时原文件改名隔离并写入 `recovery_warnings`（隔离命名在 `store.rs:1256-1302` 附近）。
2. 凭据加载：
   - `Encrypted` 信封 → `open_credentials` 解密；失败（换机器/换账户/损坏）则记日志、隔离 `credentials.json`、以空表和 `VaultKey::fresh()` 继续运行；
   - 旧明文 `Plain` → 立即标记 `reseal`，随后重写为加密信封；
   - 不存在 → 空表 + `fresh`。
3. 遍历档案：调用 `fold_legacy_compat()`；把旧版内嵌的 `password`/`passphrase` 迁移进内存凭据表并清空字段。
4. 若发生迁移或重新封印，立即 `store.persist()` 尽力落盘。

写盘前检查：`persist` / `persist_credentials` / `persist_groups` / `persist_sender_commands` / `persist_command_history`（`store.rs:826-882`）都先调用 `ensure_recovery_writes_allowed`，存在未处理的恢复警告时拒绝写入。

### 6.4 原子写入与后台写线程

- `Writer`（`store.rs:1424-1512`）：持有 `mpsc::Sender<WriteJob>` 与线程 `edgeterm-store`；`WriteJob::Write{path, contents}` 由线程调用 `write_owner_only`，`WriteJob::Flush(done)` 作为退出屏障。`write()` 在序列化（调用方，持锁取快照）之后把字符串入队；线程不可用时回退为当前线程直写。`Drop` 先关闭队列排空任务再 `join`。`Store::flush()`（`store.rs:822-824`）等待屏障。
- `write_owner_only(path, contents)`（`store.rs:1518-1547`）：生成同目录 `.edgeterm-<pid>-<serial>.tmp`，写入（Unix 0600）并刷盘后 `rename` 覆盖；失败时删除临时文件。`staging_path` 只用进程号 + 原子序号命名，避免文件名过长。
- 外观文件 `appearance.json` 通过 `read_appearance`/`write_appearance`（`store.rs:1005-1015`）与 `APPEARANCE_LOCK`（923）单独序列化，提供 `startup_theme()`/`startup_compatibility_mode()`/`startup_window()`（928/938/948）及保存函数（933/943/953）。

### 6.5 业务校验与导入合并

- `save`（`store.rs:367-425`）：生成 id、`fold_legacy_compat`、校验跳板链（存在性、循环、≤ `MAX_JUMP_HOPS`）、校验 `group_id` 类别匹配，更新档案与凭据并持久化。
- `jump_chain`（`store.rs:335-365`）：递归解析跳板链并拒绝循环/缺失/非 SSH 传输类型。
- `duplicate`（`store.rs:432`）：复制档案与秘密，名称用 `(copy)` / `(copy N)` 去重（`copy_name`，1042）。
- `delete`（`store.rs:457`）：删除档案、其凭据、以及 `profile` 作用域的 Sender 命令。
- 分组：`save_group`(483) 校验非空名称、不可改类别、父组存在且类别一致、禁止自环/移入子树；`delete_group`(533) 级联删除子树，把组内档案移到被删组的父组（`group_category`/`same_group_category` 在 1076/1084）。
- Sender：`save_sender_command`(591) 校验非空、生成 id、上限 1000；`delete_sender_command`(613)。
- 历史：`record_command`(633) 裁剪长度 ≤ 500、按 `(command, host)` 合并计数与 `last_used`、超 5000 按 LRU 淘汰；`delete_command_history`(676)、`clear_command_history`(688)。
- 导出/导入：`snapshot`(697) 生成不含秘密的 `AppData`；`validate_app_data`(1025) 校验 `app`、`format` 在 1..=3；`redact_profile`(1065) 清空秘密；`import_data`(723-821) 合并分组（保类别、清无效父组、断环）、档案（redact、fold、清无效 `group_id`、秘密不迁移）、Sender 命令（scope 解析、按 id 替换、上限计入 `skipped_sender_commands`），最后依次持久化。
- `is_data_file_path`(1018)：扩展名为 `.edgeterm`。

---

## 7. `session/mod.rs` — 会话抽象与公共设施

### 7.1 接口与常量

- `OUTPUT_FLUSH_DELAY = 8ms`（`session/mod.rs:25-29`）：读循环空闲时的输出聚合上限。
- `EventSink`（45-56）：`output(id, bytes)`、`state(id, state, message)`、`auth_prompt(&AuthPrompt) -> bool`。
- `ProgressSink`（60-62）：`send(TransferProgress)`；`no_progress()`（65）返回丢弃实现。
- `spawn_detached(future)`（82-98）：优先在当前 tokio runtime 上 spawn；无 runtime 时用进程级单 worker 兜底 runtime `edgeterm-session`（104-116）；建不起来就记错误日志。

### 7.2 命令与会话句柄

- `SftpRequest`（118-173）：`Home`、`List`、`Canonicalize`、`Mkdir`、`CreateFile`（不覆盖已有）、`Remove{is_dir, recursive, progress, cancel}`、`Rename`、`Download`、`DownloadDirectory`、`Upload`、`UploadDirectory`（复制类请求都携带 `progress: Arc<dyn ProgressSink>` 与 `CancelFlag`）。
- `SftpResponse`（176-180）：`Listing(DirListing)` / `Path(String)` / `Done`。
- `TransferProgress`（184-187）：`{ transferred: u64, total: u64 }`（camelCase）。
- `SessionCommand`（189-212）：`Write(Vec<u8>)`、`WriteConfirmed{data, reply}`、`Resize{cols, rows}`、`Sftp{request, reply}`、`QueryCwd{reply}`、`Close`。
- `SessionHandle`（214-228）：`info`、`tx`（命令发送端）、`encoding: &'static Encoding`、`owner_thread: Option<JoinHandle<()>>`（串口）、`close_cancel: Arc<CancelFlag>`、`close_socket: Option<TcpStream>`（FTP）。
- 上限：`COMMAND_QUEUE = 256`（233）、`MAX_WRITE_BYTES = 4 * 1024 * 1024`（237）。

### 7.3 `SessionManager`

`SessionManager`（240-331）用 `Mutex<HashMap<String, SessionHandle>>` 保护所有会话：

- `insert` / `remove` / `list` / `send` / `write_text` / `handle` / `dispatch`；
- `dispatch` 使用 `try_send`，满队列返回 `retry` 错误（"session … is busy; the command was not queued"），已关闭返回 "session … has terminated"——任何输入都不会被静默丢弃（289-302）；
- `write_text` 用会话编码编码输入，超过 `MAX_WRITE_BYTES` 拒绝（267-278）；
- `write_confirmed`（308）走 oneshot 等待真正写入并 flush 后返回；
- `sftp`（317）与 `query_cwd`（325）轮次往返，会话提前关闭时返回明确错误。

### 7.4 输出泵与公共辅助

- `emit_state(sink, id, state, message)`（341-343）：会话自行上报状态；前端主动 `close_session` 不会回发 `closed`，避免旧会话的迟到事件被误判为新会话断开（注释 335-340）。
- `OutputPump`（349-385）：`MAX = 64 * 1024` 常量（357）；`push` 同步写录制器、累加缓冲并在达到上限时 flush；`flush` 发送 `EventSink::output`。drop 泵时 `Recorder` 随之关闭。
- `reject_unsupported(cmd, kind)`（391-413）：为不支持的命令类型（SFTP/QueryCwd/WriteConfirmed）回复明确错误。
- `join_remote(base, name)`（416-427）、`sort_entries`（429-435，目录优先再按名称忽略大小写）、`make_info`（437-458，`supports_remote_files`：SSH 看 `auto_sftp_enabled()`，FTP/SFTP 为 true）。

---

## 8. 会话协议与辅助模块

### 8.1 `session/encoding.rs`、`locale.rs`、`cwd.rs`

- 编码（120 行）：`terminal_encoding(profile)`(14) 取 profile 的 `encoding`；`resolve(label)`(22) 用 WHATWG 注册表解析，未知/UTF-16 回退 UTF-8；`encode_input(encoding, text)`(32) 编码键盘/粘贴文本，不可映射字符按 `?`。
- Locale（321 行）：`local_shell_lang(profile)`(23) 与 `ssh_lang(profile)`(33) 决定 `LANG`；显式配置优先；自动模式根据候选列表（`posix_candidates`，98）选出 UTF-8 locale，平台默认值在 `default_utf8_locale`（145/162/169 分平台）。
- cwd（288 行）：本地 shell 通过 `local_shell_cwd`(20/57) 查询 pty 前台/子进程 cwd（`process_cwd`，68/103/114 分平台）；`local_hostname`(123/136)；SSH 使用 `REMOTE_CWD_SCRIPT`（157）在新 exec 通道中按 `SSH_CONNECTION` 定位同连接 shell，输出带 `REMOTE_CWD_MARKER = "EDGETERM-CWD "`（143），由 `parse_remote_cwd`(176) 解析。Windows 本地查询不支持。

### 8.2 `session/auth.rs` 与 `session/host_keys.rs`

- 认证挑战（237 行）：`ANSWER_TIMEOUT = 180s`（26）；`Challenge`（30）、`AuthPrompts`（44，供 `AppService::answer_auth_prompt` 使用）、`AuthPrompter`（92，供 SSH 认证流程提问/等待）。`PromptRegistration` 在 Drop 时清理未决提示（48-60）。
- 主机密钥变更（130 行）：`HostKeyChanges`（28），`TTL = 10min`（19）、`MAX_PENDING = 16`（23）；`register/peek/forget` 管理一次性 id，使 UI 只能接受后端当时看见的密钥。

### 8.3 `session/local.rs`

- `LOGIN_SHELLS` 列表（14）与 `login_flag(argv, macos)`（33）：仅 macOS、单程序命令且属于已知 shell 时追加 `-l`（解决 Dock/Finder 启动缺少 PATH 的问题）；Linux 不追加。
- `spawn`（48 起）：
  - 用 `portable-pty` 打开原生 PTY，初始尺寸直接采用前端 `cols`×`rows`（首屏提示符即按最终网格排版）；
  - 执行 `profile.shell_command_line()` 拆分命令，cwd 缺省为主目录，注入 `TERM`/`COLORTERM`/`TERM_PROGRAM`/`LANG` 等环境，并恢复图形兼容注入的环境变量（`graphics_compat`/`nvidia_quirk`）；
  - 三条线程：PTY 读取线程、输出聚合线程（`recv_timeout(OUTPUT_FLUSH_DELAY)`，`local.rs:128-150`）、命令队列线程；支持 `Write`/`WriteConfirmed`/`Resize`/`QueryCwd`/`Close`，SFTP 由 `reject_unsupported` 拒绝；
  - 退出时发送 `closed` 与退出状态，录制器随输出泵关闭。

### 8.4 `session/serial.rs`

- `list_ports()`（14）：`serialport::available_ports()`，归类 `usb`/`bluetooth`/`pci`/`unknown`，USB 拼接厂商+产品描述。
- `spawn()`（48）：校验 `port_name`（缺失报 `SerialMissingPort` 文案）、baud 缺省 115200、数据位/停止位/校验/流控按 profile；返回 owner 线程句柄。
- `run_owner_loop`（137）：独占串口句柄，读超时约 10ms 以兼顾问命令响应（尤其 XMODEM 块写）；超时视为空闲并 flush 输出泵；处理 `Write`/`WriteConfirmed`（写并 flush 后回复）/`Close`，其余命令 `reject_unsupported`。关闭时由 `close_session` join，确保设备句柄释放后再返回。

### 8.5 `session/telnet.rs`

- NVT 协议层 `Telnet`（93、127、475）：解析 IAC/WILL/WONT/DO/DONT、`SB…SE` 子协商（上限 `MAX_SUBNEGOTIATION = 256`），应答 `ECHO`/`SGA`/`TTYPE`/`NAWS`/`BINARY`；采用 RFC 1143 的 Q-method 去重（常量区 `38-70`）。
- 行为：仅在默认端口 23 主动发起协商，其它端口保持被动但应答服务器；服务器未接管回显前本地行编辑并整行 CRLF 发送；终端类型 `xterm-256color`；resize 以 NAWS 上报（文件头注释 `telnet.rs:1-20`）。
- `AutoLogin`（513）：连接后 `LOGIN_WINDOW = 60s` 内，在登录提示行（`login_prompt`，601）自动键入用户名/密码；输入按 Telnet 规则转义并直接写 socket，不经过本地回显。
- `connect`（669）：15s 连接超时；`spawn`（687）：单任务拥有 socket，输出经 `OutputPump` 聚合（`telnet.rs:704-780`），每次换行/标题重写等都在此完成。

### 8.6 `session/ssh.rs`（约 2947 行实现 + 测试）

**算法与配置**（常量 `42-146`，`client_config` 151）：

- `KEX_ORDER`（65-77）现代优先含 `MLKEM768X25519_SHA256`、`CURVE25519`、NIST ECDH、GEX/DH 组；`LEGACY_KEX`（93）= DH_G14_SHA1 / DH_GEX_SHA1 / DH_G1_SHA1；`KEX_EXTENSIONS`（97）；`CIPHER_ORDER`（103）含 ChaCha20-Poly1305、AES-GCM/CTR；`LEGACY_CIPHERS`（113）AES-CBC；`MAC_ORDER`（119）与 `LEGACY_MACS`（127）。
- 时间与次数：`HANDSHAKE_TIMEOUT = 120s`、`AUTH_REPLY_TIMEOUT = 120s`、`CHANNEL_OPEN_TIMEOUT = 60s`、`CHANNEL_CLOSE_TIMEOUT = 2s`、`CHANNEL_WRITE_TIMEOUT = 30s`（139-146）、`MAX_AUTH_ROUNDS = 16`、`PASSWORD_ATTEMPTS = 3`、`SFTP_SUBSYSTEM_TIMEOUT = 5s`、`SFTP_HEALTH_INTERVAL = 5s`（42-56）、`GEX_MIN_GROUP_BITS = 2048`（132）。
- `handshake_failure`（216）：把 russh 错误翻译为可操作提示，列出服务器实际算法；若服务器只提供 legacy 集合则提示开启兼容模式。
- `client_config(profile)`（151）：按 `legacy_compat` 追加快照算法并启用宽松主机密钥编码；`pty_terminal_type`（1356）：legacy 档案请求 `xterm`，否则 `xterm-256color`。

**主机密钥（TOFU + 变更拒绝）**：

- `known_hosts_file()`（334）、`verify_host_key`/`verify_host_identity`（345/365）处理已知/未知/不匹配与证书校验；`KNOWN_HOSTS_LOCK`（506）串行化 check-then-learn；`read_known_host_entries`（525）~解析函数（612-718）支持 `@revoked` 等标记并报告无法校验/不可写；`describe_host_key_change`（785）生成 `HostKeyChange`。
- `replace_host_key`（719）与公开 `accept_host_key(host, port, public_key)`（775）在用户接受后替换 `known_hosts` 中对应主机记录（保留其它主机模式语义）。

**连接、认证、跳板与复用**：

- `SharedTransport`（826）：封装已认证 `Handle`、跳板 `Hops` 与 `Endpoint { username, host, port, jump_profile_id }`；`carries`（864）判断能否承载另一 profile；`Drop`（885-902）在最后一个使用者释放时异步 disconnect 并关闭跳板。
- `SshConnection`（903，带 `transport()`）；`SftpConnection`（1053）；`SshTransports`（926）：`register`(958)/`forget`(964)/`begin_connect`(971)/`finish_connect`(994)/`cancel_connect`(1006)/`get`(1020)，配合 `ActiveConnect`（934-952）提供连接取消令牌。
- `connect_handle`（1099）→ `connect_hop`（1158）：逐跳 TCP+握手+认证，后续跳通过上一跳的 `direct-tcpip` 通道连接；`run_cancellable`（1145）包装取消。
- `connect`（1298）：新建共享传输后 `open_shell`；`connect_on`（1327）：复用已认证传输，仅开新 channel（复制标签页不重复 MFA）。
- `open_shell`（1366）：开 session channel、请求 PTY（列宽按前端 `cols`/`rows`）、设置环境（`COLORTERM`/`TERM_PROGRAM`/LANG）、启动 shell；由 `spawn`（1979）驱动命令队列与读循环（`ssh.rs:2017-2050` 的聚合刷新）。`wait_channel_success`（1432）等待通道确认。
- `authenticate` / `authenticate_inner`（1508/1538）：先 `none` 认证（获取可用方法并支持无密码设备）；按 `AuthKind` 执行 `password_method`（1645，最多 3 次并支持复用输入密码）、加载私钥（含 `expand_tilde`、`best_supported_rsa_hash`）、`authenticate_agent`（1892）；若服务器要求 `keyboard-interactive` 则进入 `keyboard_interactive`（1792，最多 16 轮，经 `AuthPrompter` 向 UI 提问）；`auth_failure`（1759）按认证方式生成错误。
- `remote_cwd`（2242）与 `REMOTE_CWD_SCRIPT` 配合查询工作目录（超时 `REMOTE_CWD_TIMEOUT`，2230）。

**SFTP 实现**：

- `connect_sftp`/`connect_sftp_on`（1466/1491）；`spawn_sftp`（2168）为纯 SFTP 会话（无终端），带 5s 健康检查，传输断开时上报。
- `ensure_sftp`（2284）/`ensure_sftp_shared`（2332）：懒加载 SFTP 子系统，带 `SFTP_SUBSYSTEM_TIMEOUT`。
- `run_sftp`（2340）将 `SftpRequest` 映射到 russh-sftp：Home/List/Canonicalize/Mkdir/CreateFile/Rename；`remove_remote_tree`（2494，拒绝远端根、不跟随符号链接、上报进度、响应 cancel）；`download_file`(2461)/`download_directory`(2542)/`upload_file`(2703)/`upload_directory`(2737)/`ensure_remote_directory`(2791)/`copy_local_file`(2785 后)/`copy_in_chunks`(2918)；进度经 `report_transfer_progress`(2945) 节流。
- 文件传输安全统一走 `session/transfer.rs`。

### 8.7 `session/ftp.rs`

- 常量：`CONNECT_TIMEOUT = 15s`、`IO_TIMEOUT = 60s`、进度间隔 50ms、块 1 MiB、编码标记 UTF8/GBK（`ftp.rs:25-30`）。
- `FtpConnection`（32）、`connect`（44）：逐地址尝试连接（`connect_control`，110）、被动模式（`connect_data`，137，IPv6 用 EPSV）；`FtpEncoding`（148，`impl Encoding`）实现首个非 ASCII 字节判 UTF-8/GBK 的粘性编码探测；`configure_socket`（179）设置超时与 `TCP_NODELAY`。
- `spawn`（188）：在阻塞线程顺序处理命令；`run_ftp`（250）实现 `SftpRequest` 委托（`canonicalize`，363；`remove_remote_tree`，377/393；`list_directory`，434）。
- 目录列表降级：`list_directory` 优先 MLSD（`parse_listing`，490；`entry_from_file`，515），遇 `mlsd_unsupported`（481）永久降级 LIST，再失败用 `list_names`（539，NLST + CWD 探测）。
- 传输：`download_file`(591)/`download_directory`(617)/`copy_remote_file`(710)/`upload_file`(755)/`upload_directory`(780)/`ensure_remote_directory`(816)/`copy_local_file`(830)/`copy_in_chunks`(929)；进度 `report_transfer_progress`(954)。安全落盘、临时名与备份复用 `session/transfer.rs`。

### 8.8 `session/transfer.rs`

- `TRANSFER_PROGRESS_INTERVAL = 50ms`（20）。
- 路径与目标安全：`safe_local_child(parent, name)`（25，拒绝 `/`、`\`、NUL、`.`、`..` 等）；`ensure_local_directory`（48）；`validate_local_file_target`（69，只允许新建或覆盖普通文件）；`temporary_target`（88）；`LocalCommit`（110-166，下载先写临时文件，提交时备份旧文件、原子替换、失败回滚、成功后清备份）；`backup_path`（173）。
- 远端临时名与保护：`remote_temporary_target`（184）、`remote_backup_target`（201）、`is_remote_filesystem_root`（211）。
- 上传计划：`UploadJob`/`UploadPlan`（239/247）、`plan_local_upload`（259）：远端目录父先子后、跳过符号链接目录与非普通文件、文件名须有效 UTF-8、总大小溢出报错。
- `ProgressReporter`（335-373）：最多每 `TRANSFER_PROGRESS_INTERVAL` 回调一次，首尾强制上报。
- 取消与登记：`TRANSFER_CANCELLED` 常量（374）、`CancelFlag`（381-429）、`Transfers`（426-460，按 id 保存活动取消标记）、`ActiveTransfer`（462-475，Drop 自动清理登记）。

### 8.9 `session/recording.rs`

- 常量：扩展名 `log`、stem 最长 `MAX_STEM_CHARS = 64`、同秒文件上限 `MAX_SAME_SECOND = 1000`（`recording.rs:39-45`）。
- `default_dir()`（51）：profile 未指定录制目录时的默认位置（便携模式 `data/recordings` 或文档目录下 EdgeTerm Recordings）。
- `Recorder`（63-153）：`start` 创建文件与写线程；`write` 提交批次并等待刷新确认（保证异常退出前已读输出落盘）；`Drop` 排空并写尾行、join 写线程。
- `Writer`（155-205）与 `create_file`（213）：文件名清洗 + 时间戳，Unix 0600 独占创建，同秒冲突追加序号直至上限。

### 8.10 `ssh_config.rs`

- `MAX_INCLUDE_DEPTH = 16`（17）、`DEFAULT_IDENTITIES = ["id_ed25519", "id_ecdsa", "id_rsa"]`（20）。
- 类型：`SshConfigEntry`（25）、`SshConfigPreview`（49）、`SshImportSummary`（56）、`Context`（73，环境相关路径/用户/home 信息，`from_environment` 88，`default_config_path` 111）。
- 解析：`Parser`（180）、关键字/参数拆分（296/312）、通配符/glob 匹配（352-390）、`block_applies`（375）、`aliases`（392）、`resolve`（412，首个值生效、`Host *` 默认）、`entry_for`（424，展开 `%h` 等令牌并映射 `IdentityFile`/`ProxyJump` 等）。
- 对外：`parse_text`(475)、`parse_file`(484)、`preview`(533)/`preview_entries`(541)、`import`(633)。
- 跳板链：`parse_hop`(549)、`literal_hop_profile`(759)、`link_jump`(793) 支持多跳与字面跳板（`jump_profile_id`）；`new_profile`(574) 新建 SSH 档案；`update_profile`(615) 导入时更新已有档案且保留合理字段。

---

## 9. 本地文件与访问控制

### 9.1 `fs_local.rs`

- 常量 `THIS_PC = "This PC"`（19，Windows 虚拟根）。
- 查询：`home`(21)、`list`(28，Windows 盘符枚举在 242/320 附近)、`list_with_permission_retry`(57) 与 `list_once`(82)：macOS 上对刚授权后的瞬时权限错误按 `PERMISSION_RETRY_DELAYS`（168；非 macOS 退化为单次，183）延迟重试；`file_entry`/`file_entry_from_parts`(121/134)。
- 路径：`parent_of`(190)、`is_drive_root`(202)、`is_directory`(327)、`expand_tilde`(719)。
- 变更：`mkdir`(333)、`create_file`(340，`create_new` 独占)、`rename`(345)、`is_filesystem_root`(350)、`remove`(365-428)（拒绝根、递归不跟随符号链接、可取消、支持进度）。
- 复制：`copy_into`(453-490)、`plan_copy`(491)、`run_copy`(561)、`copy_file_cancellable`(593)，`same_path`(624) 判断源目标同路径计入 skipped。
- 拖拽暂存：`drag_root`(634)、`clean_drag_staging`(681)、`drag_staging_path`(692)：私有权限目录、拒绝符号链接、启动时清理旧暂存。
- `modified_secs`(698)、`permissions`(709/715 分平台)。

### 9.2 `local_scope.rs`

- `MAX_DIRS = 512`（40）。`LocalScope`（43）记录 `local_list` 展示过的目录（`grant`，56）。
- `require_entry(path)`（73）：写操作（建/删/改名）要求目标父目录已被展示且符号链接/规范路径校验通过。
- `allows_transfer(path, write)`（102）与 `require_dir`（130）：复制目标/目录要求；`checked_absolute`（`pub(crate)`，`local_scope.rs:166`）要求绝对路径且无 `..` 组件，同时供 `app.rs` 的数据导入导出与远端下载/上传本地目标校验使用。
- 模块文档明确其定位是“防止路径猜测/注入”，而非对抗页面主动先列目录（`local_scope.rs:1-24` 注释）。

### 9.3 `transfer_access.rs` 与 `transfer_io.rs`

- `MAX_PICKS = 256`、`TransferKind::{Read, Write}`（18/21）；`TransferAccess`（36）记录原生对话框/系统拖入授权：`grant`(42，文件精确)、`grant_directory`(51，目录递归)、`grant_dropped`(76)、`require`(93)、`require_transfer`(117)。
- `transfer_io`：`CHUNK_SIZE = 1 MiB`（21）；`file_info`(23)、`read_chunk`(52，校验偏移/长度上限)、`create_file`(131)、`write_chunk`(138，顺序/有界写入)、`finish_file`(158，校验最终大小后提交)。所有入口先经 `TransferAccess` 校验。

---

## 10. 平台与辅助模块

- `fonts.rs`（150 行实现）：`FontFamily { name, monospaced, symbols }`（27）；`system_font_families()`(35) 用 `fontdb` 扫系统字体、`latin_widths_agree`(92) 判等宽、`draws_nerd_font_icons`(115) 判私有区字形；`system_monospace_family()`(64) 在 Linux 上调用 fontconfig。供 GPUI 终端字体回退（`state.rs:1470-1486`）。
- `graphics_compat.rs`：`InjectedVariable`（23）与被注入变量全局表 `INJECTED`（29）；`apply()`(43) 在应用启动前按配置写入环境变量（Linux 禁用 WebKitGTK dmabuf 等；WebView2 参数用于旧环境兼容）；`injected()`(33) 供本地 shell 启动时恢复原始环境，避免污染子进程。
- `nvidia_quirk.rs`：仅在 Linux 启用；`collect`(59) 读 sysfs 判 NVIDIA 专有驱动主 GPU，`session_type`(94)/`is_hyprland`(125) 判会话环境，`plan`(143) 决定是否注入 `WEBKIT_DISABLE_DMABUF_RENDERER`/`__NV_DISABLE_EXPLICIT_SYNC` 等（尊重用户已有设置，`ESCAPE_HATCH_VARS` 40），`apply`(186)、`injected`(178)。
- `logging.rs`：`MAX_BYTES = 1 MiB`（18），`LOG` 文件全局锁（20）；`install()`(24) 打开日志并安装 panic hook；`record(level, args)`(31) 格式化写入；`open_log()`(60) 轮转保留一个 `.1`；`log_dir()`(116) 与 `timestamp()`(126)。
- 日志宏在 core 内广泛使用（如 `crate::log_error!`，见 `app.rs:293`、`session/ssh.rs`、`store.rs` 等）。

---

## 11. 测试与不变量小结

- 单元测试位于各模块 `#[cfg(test)]`（例如 `ssh.rs` 有多个测试子模块，`344`、`1507`、`2948` 行）以及 `tests/mod.rs` 公共构造；当前 core 共 `127 passed / 2 ignored`。
- 核心不变量速查：
  1. 事件队列有界（2048）+ 背压（`host.rs:44-56`）；命令队列有界（256）+ 满则报错（`session/mod.rs:289-302`）；输入单次上限 4 MiB。
  2. 输出先 8ms/64KiB 聚合（`session/mod.rs:25-29, 349-385`），减少事件与 UI 重绘。
  3. 所有持久化写入走 `write_owner_only` 原子替换 + 独立写线程；损坏文件隔离并阻止覆盖（`store.rs:826-882, 1256-1302, 1424-1547`）。
  4. 凭据与公开档案分离，信封使用机器+用户派生密钥加密；跨机/跨账户不可解密（`store.rs:42-116`）。
  5. 主机密钥变更必须由后端一次性 id 确认后重写 `known_hosts`（`app.rs:479-486`、`session/host_keys.rs:16-64`、`session/ssh.rs:719-783`）。
  6. 本地写入受 `LocalScope` 与 `TransferAccess` 双重白名单限制；递归删除拒绝根且不跟随符号链接；传输落盘使用临时文件 + 备份 + 原子替换（`fs_local.rs:350-428`、`session/transfer.rs:25-235`）。
  7. 错误结构化：`ErrorCode` + 模板 + 参数，`classify_message` 保证跨越通道后仍可本地化（`error.rs:29, 234, 548-680`）。
