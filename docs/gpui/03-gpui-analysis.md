# EdgeTerm GPUI 界面层分析（crates/edgeterm-gpui）

> 对应提交：`gpui @ 6d5e710`（含死代码清理与布局修复）；版本 `2.0.2-gpui-oi-io1`
> 范围：`crates/edgeterm-gpui/src/**` 与 `locales/zh-CN.json`
> 引用约定：路径相对 `crates/edgeterm-gpui/src/`；所有行号以当前工作树为准。
> 说明：全局 `#![allow(dead_code)]` 已移除；旧 Settings 对话框链路、重复实现与未接线辅助 API 已清理，`--force-warn dead_code` 对 gpui 主程序零告警。本文按当前代码的实际结构描述。

---

## 1. 分层与模块职责

```
main.rs
  └─ EdgeTermApp（state.rs）  ← 全部 UI 状态的单一持有者
       ├─ 状态子结构：SessionUi / Pane / BrowserState / FilerUi / FileWorkspace /
       │   TransferUi / FindUi / SenderUi / RemoteDragStaging / Dialog / MenuAction /
       │   ContextAction / FocusKind / DockDrag / TabDrag …
       ├─ 动作层（actions.rs / dialogs.rs / files.rs / sender.rs / interaction.rs /
       │   ime.rs）：全部 impl EdgeTermApp 的 &mut self 方法
       ├─ 渲染层（ui.rs / ui_dock.rs / ui_terminal.rs / ui_files.rs / ui_sender.rs /
       │   ui_dialogs.rs / ui_settings.rs）：按状态绘制 GPUI 元素并注册点击/键盘处理
       ├─ 终端与文本引擎（terminal.rs / find.rs / history.rs / terminal_prompt.rs /
       │   semantic.rs / serialx.rs / osc52.rs / ai_tools.rs）
       ├─ 协议与业务（tmux*.rs / xmodem.rs / zmodem.rs / transfer.rs /
       │   remote_edit.rs / updater.rs）
       └─ 基础设施（layout.rs / panel_dock.rs / theme.rs / settings.rs / shortcuts.rs /
           i18n.rs / file_selection.rs / file_icons.rs / crash_report.rs）
```

依赖方向：渲染层只读/借用 `EdgeTermApp` 状态并调用动作层；动作层调用 `AppService`（core）并修改状态；core 的反馈只经 `CoreEvent` 通道回到 `EdgeTermApp::handle_core_event`。终端/传输控制器（`xmodem`/`zmodem`/`tmux`）持有 `LanguageContext` 以在后端任务中输出当前语言的提示。

---

## 2. `state.rs` — 状态中心

### 2.1 基础常量与小型类型

- 常量：`PANEL_W`/`FILER_W`/`SENDER_H` 等未使用面板宽度常量已删除；保留 `MENU_H = 30.0`、`TAB_STRIP_H = 29.0`、`MIN_WORKSPACE_W = 240.0`、`MIN_WORKSPACE_H = 160.0`（`state.rs:47-52`）。
- `PaneId = String`；`ConnState { Connecting, Connected, Closed, Error }`（`state.rs:58`）；`CommandActivity { Idle, Running, Complete }`（`state.rs:66`）。
- `Pane { tabs: Vec<String>, active_tab: Option<String> }`（`state.rs:262`，已移除未使用的 `id` 字段）。
- `EditableText`（`state.rs:268`）：带字符级光标的单行文本模型（`insert`/`backspace`/`delete`/移动/`clear`）。
- `FormState`（`state.rs:342`）：以 key 为索引的表单字段集合与焦点循环（`ensure_order`/`set`/`get`/`bool`/`toggle`/`focus`/`cycle`/`active_text_mut`/`has_active_text`；未使用的 `focus_first`/`active_text` 已删除）。
- `SideRef`（`state.rs:424`）、`FileItem`（432）、`InputField`（440）、`InputAction`（447）、`DisplayNumber`（479）/`DisplayField`（534）/`DisplayEdit`（565）/`DisplaySettingsDraft`（575）。`InputAction` 已删 `FilerPath`/`FilerUpload`/`DisplayBackgroundPath`。
- 布局测量缓存：`EdgeTermApp` 中大量 `Arc<Mutex<HashMap<..., Bounds<Pixels>>>>`（如 `terminal_bounds`、`menu_anchors`、`tab_strip_bounds`、`dock_slot_bounds`、`tab_bounds`、`pane_bounds`、`terminal_scrollbar_bounds`、`tmux_pane_bounds`、`display_slider_bounds`），用于把鼠标坐标映射到具体控件/单元格，并让终端网格估算使用实际绘制尺寸。

### 2.2 会话、浏览器、查找、Sender 等子状态

| 结构 | 位置 | 关键字段与语义 |
| --- | --- | --- |
| `SessionUi` | `state.rs:73` | 一个打开会话的全部 UI 状态：`profile`/`info`/`state`/`message`；`term: Option<TerminalView>`、`cols`/`rows`；选区 `selection`/`drag_anchor`/`drag_moved`/`scrollback_len`；`pane_id`、`ordinal`、`number`（稳定标签编号）；`last_cwd`/`reported_cwd`；命令活动 `command_activity`/`activity_kind_ai`/`completed_at`/`ai_*`；输入镜像 `input_buffer`/`input_anchor`/`input_stale`/`suggestions`/`suggestion_index`/`dismissed_input`；剪贴板 `program_clipboard_allowed`/`osc52`；传输控制 `xmodem`/`zmodem`/`transfer_notice`；`ime_preedit`；`tmux: Option<TmuxSession>` |
| `SessionUi` 方法 | `state.rs:140` | `begin_command`/`finish_command`/`clear_activity`/`activity_label`（AI 会话与普通命令区分）、`title`（重名显示 `(N)`）、`is_file_session`、`is_transfer_active`、`supports_remote_files`、`address`、`protocol_label` |
| `BrowserState` | `state.rs:919` | 单个文件浏览器：`path`、`listing`、`selected: BTreeSet`、`anchor`、`error`、`loading`、`load_token`（慢加载不覆盖新导航）、`sort_key`/`ascending`；`set_listing`/`sorted_entries`/`selected_items`/`display_path` |
| `SortKey` | `state.rs:950` | `Name` / `Size` / `Modified` |
| `FilerUi` | `state.rs:1004` | 停靠 Filer 面板：`local`、`remote`、`remote_session`、`show_local` |
| `FileWorkspace` | `state.rs:1011` | 每个 FTP/SFTP 标签页独立的双栏浏览器 |
| `TransferUi` / `TransferKindUi` | `state.rs:1025` | 传输条目：`label`、`session_id`、`kind`（Upload/Download/Delete/Copy）、`order`、`transferred`、`total`、`done`、`cancelling`、`error` |
| `FindUi` / `FindToggle` | `state.rs:1044` | 查找覆盖层：查询/已应用查询、`FindOptions`、`in_selection`、`matches`、`active`、`match_count`、`highlight`、`scope`/`replaced`、`last_find_selection`、刷新标记与代号 |
| `RemoteDragStaging` / `RemoteDragState` | `state.rs:1104` | 拖出远端文件时的暂存状态机（Downloading/Ready/Failed）+ `Condvar`，`wait_ready` 阻塞等待下载完成后再交给系统拖放；`handed` 标记避免重复交付 |
| `SenderUi` / `SenderDraft` / `ScheduleState` | `state.rs:1170` / `1165` / `1200` | 输入/名称/搜索 `EditableText`、换行、颜色、作用域、分页、发送停止令牌 `send_stop: Arc<AtomicBool>`、`busy` 会话集合、定时计划 `schedule`/`schedule_stop`、错误、more 弹层状态、编辑前草稿（已删死字段 `target_all`/`session_id`/`editing_id`） |
| `TmuxResizeDrag` | `state.rs:1235` | tmux 窗格分隔条拖拽累积像素→整格发送 |
| `PanelDropTarget` / `DockDrag` / `TabDropZone` / `TabDropTarget` / `TabDrag` | `state.rs:1248` / `1260` / `1293` / `1315` / `1321` | 面板停靠/分隔条/标签页拖放的状态与目标 |

### 2.3 `EdgeTermApp` 字段分组（`state.rs:1331`）

| 分组 | 字段 |
| --- | --- |
| core 与设置 | `service: Arc<AppService>`、`settings: Settings`、`focus: FocusHandle`、`focus_kind: FocusKind` |
| 会话数据 | `profiles`、`groups`、`sender_commands`、`serial_ports` |
| 工作区 | `sessions: BTreeMap<String, SessionUi>`、`panes: BTreeMap<PaneId, Pane>`、`layout: LayoutNode`、`active_pane`、`tree_open`（Session 树展开状态）、`session_filter`、`next_pane_id` |
| 对话框/菜单 | `dialog: Option<Dialog>`、`quitting`、`dialog_offset`/`dialog_drag`/`dialog_attention`、`paste_warning_remember`、`crash_copied`、`filer_path_edit`、`clipboard_prompt`、`form: FormState`、`shortcuts_draft`、`open_menu`/`open_submenu`、`context_menu`/`context_submenu*` |
| 布局测量缓存 | `terminal_bounds`、`menu_anchors`、`tab_strip_bounds`、`dock_slot_bounds`、`tab_bounds`、`tab_actions_bounds`、`tab_view_bounds`、`tab_content_bounds`、`tab_scroll`、`tab_edge_scroll_running`、`pane_bounds`、`window_size`、`_window_bounds_sub`（窗口尺寸监听）、`saved_window_geometry`/`window_geometry_gen`（几何防抖保存）、`cursor_visible`、`activity_origin`、`terminal_cell_w`、`monospace_family`、`symbol_fonts` |
| 文件与传输 | `filer: FilerUi`、`file_browsers: BTreeMap<String, FileWorkspace>`、`transfers: BTreeMap<String, TransferUi>`、`transfer_counter`、`transfer_events`、`remote_edits: RemoteEdits`、`remote_drag_staging`、`terminal_scrollbar_drag`、`terminal_scrollbar_bounds`、`tmux_selecting`、`tmux_pane_bounds`、`tmux_resize_drag`、`tmux_area_bounds`、`transfer_notice_counter` |
| 输入/编辑/其它 | `ime_marked`、`sender: SenderUi`、`find: FindUi`、`command_history`、`file_type_run`、`display_draft`/`display_font_menu`/`display_edit`/`display_slider_drag`/`display_slider_bounds`、三个 `ScrollHandle`（dialog/session_dialog/display_dialog）、`background_image_path`、`update_state`、`update_checking`、`toast`、`selecting`、`mouse_button_down`/`mouse_button`/`last_mouse_cell`、`drag`、`tab_drag`、`panel_weights`、`pending_tmux_close` |

### 2.4 模态与动作模型

- `Dialog`（`state.rs:653`）：`Session`、`HostKey`、`Auth`、`ConfirmClose`、`ConfirmQuit`、`ConfirmDeleteProfile`、`ConfirmDeleteGroup`、`GroupName`、`ConfirmDeleteFiles`、`ConfirmReplaceBatch`、`Display`、`Update`、`Shortcuts`、`About`、`PasteWarning`、`Input`、`Message`、`ImportSessions`、`SshConfig`、`ConfirmClearHistory`、`ConfirmResetSettings`、`ConfirmImportSettings`。旧的不可达 `Dialog::Settings` 变体及其整条渲染/确认链路已删除；常规设置通过 `Dialog::Display` 内联修改。
- `MenuId`（`state.rs:733`）：Session / Edit / Search / View / Help。
- `MenuAction`（`state.rs:742`）：菜单项动作（新建/导入 SSH 配置/导入导出、快捷键、复制粘贴、选择全部、各种开关、查找、面板切换、分屏、Reveal Cwd、主题/语言、右键模式、gutter 模式、重连/断开/关闭、标签/窗格切换、重置面板布局、移动面板、XMODEM 动作、取消传输、教程、检查更新、恢复默认设置）。死变体 `QuickLocal`/`Quit` 已删除。
- `ContextAction`（`state.rs:800`）：终端、标签页、会话树、Filer 等右键菜单动作；死变体 `SenderSend`/`FilePathPrompt`/`SenderToggleCompact` 已删除。`ContextItem`/`ContextMenu`（`state.rs:859`/`892`）支持快捷键提示、勾选/单选标记、禁用、分隔线与嵌套子菜单。
- `FocusKind`（`state.rs:906`）：Terminal / Dialog / SenderInput / SenderName / SenderSearch / Find / SessionFilter / FileList(SideRef) / FilerPath(SideRef)（`ShortcutRecord` 已删除，快捷键录制由 `ShortcutDraft` 状态表示）。
- `ClipboardPrompt`（`state.rs:898`）：等待用户确认的 OSC 52 写入（含 always 勾选）。

### 2.5 初始化与后台循环

`EdgeTermApp::new`（`state.rs:1453-1644`）实际做了什么（摘要）：

1. 读取 core 数据（profiles/groups/sender 命令/串口/恢复警告/字体）与窗口尺寸（1474-1494）。
2. 失效背景图自动清理并保存设置（1498-1504）。
3. 按 `suggestions_enabled` 加载命令历史到 `CommandHistory`（1503-1507）。
4. 建立无界 `transfer_events`、`remote_edit` 通道与 `RemoteEdits`（1509-1510）。
5. 创建根窗格与初始 `LayoutNode`、各类测量缓存（1520-1523 起）。
6. 注册 `observe_window_bounds` 并记录初始窗口几何（1616-1620）。
7. 载入本地 home 到 Filer（1619-1622），同步启动主题到 core（1624-1629）。
8. 启动后台循环（1630-1641）：`start_event_pump`（core 事件）、`start_transfer_event_pump`、`start_remote_edit_pump`、`start_crash_watch`、`start_cursor_blink`、`start_activity_animation` 及 1.5s 后的自动更新检查。

关键循环：

- **core 事件泵** `start_event_pump`（`state.rs:1784`）：`recv().await` 后最多再收 255 条（`MAX_BATCH = 256`），单次 `this.update` 中逐条 `handle_core_event`，末尾 `cx.notify()` 一次。
- **活动动画** `start_activity_animation`（`state.rs:1835`）：存在后台运行/刚完成标签时每 33ms tick，否则 100ms 低频检查；无动画时不重绘。
- **光标闪烁** `start_cursor_blink`（`state.rs:1868`）：530ms 周期，仅当设置开启且当前有可见终端时切换并 notify。

### 2.6 文本与本地化辅助

- `theme()`/`lang()`/`error_text()`/`tr_args()`/`tr_format()`（`state.rs:1646`/`1648`/`1658`/`1664`/`1680`）：`lang()` 走 `settings.ui_language()`（未设置时跟随系统检测）；`tr_args` 对 `{"error"}` 参数会先经结构化本地化；`tr_format` 做位置占位 `{}` 替换。
- `field_parts`（`state.rs:1692`）与 `split_field_parts`（1146）：把文本框拆成 before / IME preedit / after 三段供渲染。
- `ime_commit_focused`（`state.rs:1708`）：把提交的输入路由到当前对话框表单/Display 内联编辑/Filer 路径编辑等焦点字段。
- `toast()`（`state.rs:1926`）：统一经 `localize_diagnostic_text` 处理消息。

### 2.7 会话辅助与活动标签联动

- `active_session_id` / `active_session` / `active_session_mut`（`state.rs:1934-1950`）：当前活动窗格的活动标签。
- `filer_offline_reason`（`state.rs:1952`）：SSH 会话声明支持远端文件但未连接时给出“Connecting…”/“Session disconnected…”提示。
- `activate_tab`（`state.rs:1992`）：同步 `active_pane`、清完成提示、按查找状态切换焦点、滚动标签条可见并通知 Filer 跟随。
- `on_active_session_changed`（`state.rs:2021`）：活动标签变为可浏览远端时切换 Filer 远端会话；否则强制回到本地并清空两侧选区，避免“显示远端列表却按本地路径操作”。
- `request_new_session`（`state.rs:2052`）：打开默认 SSH 新建会话对话框。

### 2.7.1 窗口几何持久化

- `update_window_size`（`state.rs:2781`）每帧同步 viewport 尺寸；窗口尺寸变化经 `observe_window_bounds` → `note_window_geometry`（`state.rs:2805`）读取 `window.window_bounds()` 的恢复尺寸与 `Maximized` 状态，400ms 防抖（`window_geometry_gen` 代次取消过期任务）后调用 `service.save_window_geometry` 写入 `appearance.json`。
- `persist_window_geometry`（`state.rs:2833`）在退出回调中立即保存并取消待执行的防抖任务；启动时 `main.rs` 读取 `service.startup_window()` 恢复宽高（下限 800×500）与最大化状态。

### 2.8 布局尺寸与终端网格（测量驱动）

- `sidebar_width_px(dock)`（`state.rs:2866`）与 `sidebar_max_width`（2877）：左右侧栏分别读取 `settings.sidebar_width` 与 `settings.right_sidebar_width`，并夹取到窗口可容纳的上限，保证两侧栏合计后仍保留最小工作区宽度 `MIN_WORKSPACE_W`；`bottom_drag_max`（2886）与 `bottom_dock_height`（2891）同样按最小工作区高度 `MIN_WORKSPACE_H` 夹取底栏。
- `workspace_pixels`（`state.rs:2915`）：从窗口尺寸扣除左右侧栏与底栏；各板块紧贴排列不预留分隔条间隙（分隔条改为覆盖在接缝上的透明命中区，不占用布局空间）。
- `terminal_grid`（`state.rs:2984`）：优先使用 `terminal_bounds` 中记录的实际绘制网格尺寸（已含标签条、边框与夹取后的停靠宽度）；首次绘制前回退到 `LayoutNode::pane_pixels`（窗格无间隙均分）+ `TAB_STRIP_H`/边框估算。gutter 仅在普通屏显示时扣除，避免备用屏少算列数。
- `apply_terminal_sizes`（`state.rs:3043`）与 `refresh_terminal_sizes`（`state.rs:3078`）：批量计算并应用每个窗格的 cols/rows（tmux 可见时走 `tmux.resize_window`，否则 `service.resize_session`），同时在 64ms 后安排一次测量刷新（`schedule_measured_terminal_refresh`，3084），使首帧/窗口缩放后的真实绘制尺寸能回写 PTY（有变化才 notify，避免循环）。

### 2.9 core 事件应用与终端输出分流（`state.rs:3114`）

- `CoreEvent::Output`：tmux 可见 → 直达终端；XMODEM 活跃 → `xmodem.consume(&data)`，不再进终端；否则 `zmodem.consume(&data)` 返回应进终端的字节；最后 `feed_session_output`（`state.rs:3235`）写入终端并在活动会话时触发绘制/活动更新。
- `CoreEvent::State`：对 `"connected"`/`"closed"`/`"error"` 更新状态与提示行（结束行 "Press Enter to reconnect."），清理命令活动、终止 xmodem/zmodem、断开 tmux；`"error"` 额外弹出失败路径给会话对话框。
- `CoreEvent::AuthPrompt` → `open_auth_dialog`；`CoreEvent::Progress` → `update_transfer_progress`。
- `write_session_input`（`state.rs:3218`）：tmux 可见时写活动 pane（失败提示 "Target sessions are busy"），否则 `service.write_session` 并把错误本地化后返回给调用方。

---

## 3. 动作层

### 3.1 `actions.rs`（菜单/设置/CRUD/更新/快捷键等不属于单独对话框的动作）

- 数据导入导出入口：`open_input_export`(39)、`submit_input_action`(83，按 `InputAction` 执行导出会话/导出设置/导入设置/导入会话/SSH 配置路径输入等；已删 `FilerPath`/`FilerUpload`/`DisplayBackgroundPath` 分支)。
- Display 设置（内联于 `Dialog::Display`）：`open_display_settings`(385)、`apply_display_settings`(605)、`apply_settings_live_change`(639，刷新背景与已开会话滚动上限并同步启动主题/兼容模式)、`discard_display_draft`(699)、`cancel_display_settings`(709)、`reset_display_settings`(717)；此前未接线的字体/光标/背景等独立调整方法已删除。
- 更新：`start_update_check`(815)、`install_update`(856)、`open_release_page`(945)。
- 快捷键：`record_shortcut`(957)、`start_shortcut_recording`(1001)、`clear_shortcut`(1018)、`reset_shortcuts`(1028)。
- 档案/分组树：`edit_profile`(1038)、`duplicate_profile`(1048)、`request_delete_profile`(1066)、`request_delete_group`(1090)、`tree_node_open`(1113)、`toggle_tree_node`(1120)、`set_tree_node_open`(1126)、`move_profile_to_group`(1155)、`open_profile_by_id`(1178)。
- 设置保存与语言：`save_settings`(1190)、`set_language`(1199)、`sync_controller_languages`(1178，把新语言同步给已创建的 xmodem/zmodem/tmux 等控制器)、`request_reset_settings`(1217)。死方法（`toggle_setting`/`cycle_theme`/`reload_i18n`/`shortcut_commands`/`duplicate_open_profile` 等）已删除。

### 3.2 `interaction.rs`（指针交互状态机）

- 面板/分隔条拖拽：`begin_panel_drag`(17)、`begin_panel_size_drag`(28)、`begin_pane_split_drag`(48)、`begin_panel_slot_drag`(70)、`drag_mouse_move`(99)、`drag_mouse_up`(240)、`cancel_drag`(266)；`panel_drop_target`(274)/`target_in_dock`(353) 计算停靠目标与插入线。
- 夹取规则：窗格最小尺寸使用 `layout::MIN_PANE_PX`（120px），停靠槽内面板最小 `panel_dock::MIN_PANEL_PX`（72px），分隔条命中区厚度为 `layout::SPLITTER_PX`（5px，透明覆盖在板块接缝上，不占布局空间）；面板尺寸拖拽使用 `sidebar_width_px`/`sidebar_max_width`/`bottom_drag_max`，与渲染保持同一组夹取，左侧写 `sidebar_width`、右侧写 `right_sidebar_width`；落点预览与渲染一致，板块之间无间隙。
- 标签条滚动与标签拖拽：`tab_strip_widths`(430)、`reveal_tab`(574)、`begin_tab_drag`(677)、`tab_drag_mouse_move`(705)、`tab_drag_mouse_up`(747)、`cancel_tab_drag`(767)、`tab_drop_target_at`(795，决定插入标签条或四向分屏/合并)。
- 面板标题右键菜单 `panel_header_context_menu`(881)；Sender 紧凑切换 `toggle_sender_compact`(925)/`sender_can_compact`(936)。

### 3.3 `dialogs.rs`（对话框状态与按键路由）

- 会话表单构造：`session_default_name`(47)、`build_session_profile`(80，把表单字段合并为 `SessionProfile`，处理协议/认证/跳板/串口/编码/locale/录制等)、`jump_host_choices`(309)。
- 打开/填充：`open_session_dialog`(357)、`open_save_tab_dialog`(523)、`open_auth_dialog`(556)、`open_shortcuts_dialog`(568)、`open_message`(578)（`open_settings_dialog` 已删除）。
- 表单交互：协议选择、认证切换、分组选择、跳板选择与缺失提示、编码循环、通用下拉循环 `session_dialog_cycle_select`(746)、串口刷新、录制目录选择、颜色/密码显示切换/复选项、摘要与校验。
- 提交与连接结果：`session_dialog_save`(948)、`session_dialog_connect_succeeded`(1020)、`session_dialog_connect_failed`(1036)。
- 键盘与确认：`handle_dialog_key`(1057)、`cancel_dialog`(1218，直接清空 `dialog` 并恢复焦点，不再有已删的 `restore_display` 分支)、`confirm_paste_warning`(1256)、`flash_dialog_attention`(1293)、`confirm_dialog`(1319，按当前 Dialog 类型执行确定操作，已删 `Dialog::Settings` 分支)、`submit_dialog_input`(1575)、`open_group_name_dialog`(1604)、`delete_profile_confirmed`(1625)、`delete_group_confirmed`(1639)。死辅助（`session_dialog_cycle_auth`/`session_dialog_error`/`dialog_is`/`ending_*`/`scope_label`/`next_theme`/`editable`）已删除。

---

## 4. 渲染架构

### 4.1 根入口 `ui.rs`

`impl Render for EdgeTermApp`（`ui.rs:2194`）每次渲染：

1. `reset_click_ids()`（29，避免 GPUI 点击 id 跨帧冲突）；若存在待展示崩溃报告则直接渲染崩溃页（`render_crash_screen`，2085）。
2. 关闭对话框时重置偏移/拖拽/闪烁状态；更新 `window_size` 与 `terminal_cell_w`。
3. 构造根 `div`：全屏纵向 flex、应用背景色/前景色、面板字体与字体族、绑定焦点与 `canvas` 注册 `ElementInputHandler`（IME 入口）、全局 `on_key_down` → `on_key_down`（`state.rs:3550`）、`on_mouse_move`（分发给面板/标签拖拽、终端选择、对话框拖拽、Display 滑块、tmux 选择/resize、终端滚动条拖拽）、左/中/右键 `on_mouse_up` 结束相应拖拽、左键 `on_mouse_down` 关闭已打开的菜单/弹层。
4. 依次叠加：背景图 → 菜单栏 `render_menu_bar`（866）→ 主体 `render_app_body`（1822）→ 菜单面板（若有 `open_menu`，含夹取后的子菜单）→ 标签拖拽幽灵 → toast → 右键菜单 → Sender more 弹层 → 面板停靠预览 → 查找覆盖层 → 模态对话框 → 剪贴板确认框。

其它在 `ui.rs` 实现的部分：

- 通用控件：`ClickExt`（43 起）、`ui_button`/`accent_button`/`small_button`/`dot`/`muted`（73-126）、`TipView`（128）、右键菜单项构造（162 起）。
- 菜单模型：`menu_entries(menu)`（351）按菜单构建条目（含禁用条件、勾选、子菜单），`render_menu_list`(709)、`render_menu_panel`(837)、`render_menu_bar`(866)。下拉面板带 `max_h`/`overflow_hidden` 防止超出窗口；顶层菜单在根节点按锚点与窗口宽度夹取 `left`，子菜单由根节点统一计算：按条目估算高度与行偏移（`menu_entries_height` 2063 / `menu_submenu_offset` 2070），纵向限制在菜单栏下方到窗口底部之间，右侧空间不足时翻转到主菜单左侧，仍不足则夹取到窗口内。菜单栏空白段与窗口按钮在 Windows 上通过 `WindowControlArea`（Drag/Min/Max/Close）交给系统处理拖动、双击最大化、贴靠与关闭，其余平台仍由 `start_window_move`/`zoom_window` 处理。
- 会话树右键菜单、Session 面板行渲染 `render_session_group_row`(1136)/`render_session_profile_row`(1218)。
- 背景绘制 `render_background_image`(1703)/`render_tiled_background`(1722)。
- 主体框架：`render_workspace_frame`(1775)、`render_dock_with_size`(1792，按传入 `dock` 取左右各自的宽度)、`render_app_body`(1822)。
- 上下文菜单渲染 `render_context_menu_panel`(1859)/`render_context_menu`(2000)，高度与子菜单偏移估算 `context_menu_height`(2049)/`context_submenu_offset`(2077) 会按实际条目计算并适配窗口。

### 4.2 停靠面板 `ui_dock.rs`

`SPLITTER_PX` 统一从 `layout.rs` 导入（不再本地重复定义）；`render_panel`(12)、`render_dock_area`(27)、`render_dock_inner_splitter`(101)、`render_dock_splitter`(153)；停靠面板之间与停靠栏边缘均无布局间隙，分隔条是绝对定位、居中于接缝的透明命中区（悬停高亮），`dock_side_width(dock)`(200) 委托 `sidebar_width_px(dock)`；`render_panel_drop_overlay`(204，面板拖动时的落点区域与 3px 插入线)。旧死函数 `dragging_panel`/`dragging_pane_split`/`app_body_height`/`clamped_sidebar`/`clamped_bottom` 已删除，宽度/高度夹取集中在 `state.rs` 的 `sidebar_width_px`/`bottom_dock_height`。

### 4.3 工作区与终端 `ui_terminal.rs`

- `render_workspace`(155)：渲染 `layout` 树与空状态。
- `render_layout_node`(178)：递归分割；窗格紧贴排列不预留间隙，子节点在分割轴上取 `extent*weight`、非分割轴保持父级完整尺寸；分隔条为绝对定位、居中于窗格接缝的透明命中区（厚度 `SPLITTER_PX`，悬停高亮），传给分隔条拖拽的 `extent` 为完整可用长度，与 `interaction.rs` 的比例计算一致。
- `render_tab_strip`(286)：每个窗格的标签条（标签标题、活动状态、运行/完成动画点、关闭按钮、右键/中键、滚动、拖拽插入标记），测量结果写回 `tab_bounds`/`tab_actions_bounds` 等供鼠标命中；标签菜单 `tab_list_menu`(688)、右键 `tab_context_menu`(829)、拖拽幽灵 `render_tab_drag_ghost`(1610)、标签粒子动画 `TabParticle`(43)/`render_tab_particles`(747)、空窗格 `render_empty_pane`(1642)。
- `render_pane`(918)：文件会话走 `render_file_workspace`，普通会话走 `render_terminal`，tmux 可见走 `render_tmux_workspace`；所有窗格常驻 `border_1()`（宽 1px），仅边框颜色随活动状态切换（`accent_soft`/`border`），切换焦点不会改变内容盒尺寸。
- tmux 工作区渲染 `render_tmux_workspace`(1025)：工具栏左侧为窗口列表（可伸缩、裁剪溢出，窗口标签 `flex_shrink_0`），右侧操作按钮固定不收缩；断开时的错误只在左侧提示一次（已合并原先重复显示的尾部错误），连接状态下的错误以截断文本显示在尾部。按 `TmuxLayout` 摆放每个 pane 终端、分隔条（`tmux_dividers`，2391）；鼠标/拖拽交互：`tmux_pane_mouse_down`(1371)、`tmux_cell_at`(1348)、`begin_tmux_resize`(1443) 等（死方法 `tmux_close_pane` 已删除）。
- 终端渲染 `render_terminal`(1688)：背景（`terminal_background`，2082，支持背景图与透明度）、gutter（`gutter_width` 2093、`render_gutter_cell` 2108）、可见行绘制、语义着色（`semantic`/`serialx`）、选区/查找高亮（`FindHighlight`）、光标形状（`CursorShape`）、gutter 点击定位、滚动条与拖拽、鼠标按键与移动上报、右键/中键、拖拽选择（边缘自动滚动）、tmux pane 渲染也复用该终端绘制；`grid` 容器经 `on_children_prepainted` 把真实 bounds 写入 `terminal_bounds`。
- 查找覆盖层 `render_find_overlay`(2193)：查询输入、大小写/整词/正则/选区开关、计数、上/下一个、错误提示；宽度随窗口收窄（`min(430, window_w - 24)`），并有窗口内最大高度与裁剪，避免小窗口下溢出或遮挡菜单栏。
- 测试在文件末尾（粒子帧、完成色混合等）。

---

## 5. 终端系统

### 5.1 `terminal.rs`

- 类型：`FindScope`/`Selection = ((usize, u16), (usize, u16))`（绝对缓冲行 + 列）、`FindSegment`、`FindMatch`、`FindHighlight`、`build_find_highlight`(43，现为 3 个参数，返回仅含 `rows` 与 `active` 的高亮)、`BufferSnapshot`、`Run`、`CursorShape`、`ReportedCwd`、`Osc133Marker`、`TermCallbacks`（`vt100::Callbacks` 实现：窗口标题、未处理 OSC 交由回调解析）、OSC 解析函数 `parse_osc7`/`parse_osc1337`/`parse_osc9`/`parse_osc133`。
- `SystemdOscFilter` 与 `TerminalContext`（335）：在送入 vt100 前剥离 systemd 的 OSC 3008 上下文序列并维护 `contexts` 栈；`current_context` 暴露当前 shell/权限上下文（`is_elevated`/`label`）。
- `TerminalView`（383）：`parser: vt100::Parser<TermCallbacks>`、`cols`/`rows`、`scrollback`（≤ 200_000）、流式 `decoder: Option<encoding_rs::Decoder>`、`line_times: HashMap<usize, i64>` 与 `last_line_mark`、`scrollback_total`、`osc_filter`、`contexts`（已删未使用的 `encoding_label` 字段与 `set_encoding`/`contents` 方法）。
- 生命周期方法：`new(cols, rows, encoding, scrollback)`（399，最小 2 列 1 行；非 UTF-8 编码创建流式解码器）；`set_scrollback_limit`（428，vt100 在构建时固定回滚上限，无历史时立即重建 parser）；`take_cwd`/`take_markers`/`take_title`；`resize`（463）。
- 数据与渲染查询：`process(bytes)`（517，OSC 3008 过滤 → 流式解码 → vt100 解析 → `stamp_lines`）；`stamp_lines`（545）；`cached_scrollback`/`total_scrollback`/`screen`/滚动相关方法；`clear()`（601，向解析器送入清屏/清回滚序列）；`cursor_line_text`、`selection_text`(640，软换行不插换行、真实行尾加 `\n`)、`visible_row_text`、`word_span`（双击选词/三击选行）、`buffer_rows`、`cursor_logical_line`、`buffer_metrics`、`visible_top_abs`、`reveal_abs_range`、`search_buffer`(891)。`buffer_text`/`visible_text` 仅供测试使用，标记为 `#[cfg(test)]`。

### 5.2 终端交互（`ui_terminal.rs` + `state.rs`/`interaction.rs` 中的鼠标/键盘处理）

- 选区以绝对缓冲坐标保存（`SessionUi.selection`）；拖选越过可视区上下边界时按行自动滚动；单击不产生单格选区（`drag_moved` 控制 copy-on-select 不误覆盖剪贴板）。
- 鼠标上报：SGR 1006 / UTF-8 / 默认模式覆盖左中右、滚轮、按住拖动；`state.rs` 的 `mouse_button_down`/`mouse_button`/`last_mouse_cell` 用于 motion/release 上报；按住 Shift 走本地选区。
- 右键按设置执行菜单/复制粘贴/粘贴等；`rightClickSelectsWord` 语义（右键先选中指针下单词再开菜单，见 `ui_terminal.rs` 的右键处理与 `terminal.rs` 的 `word_span`）。
- 键盘：`EdgeTermApp::on_key_down`（`state.rs:3550`）按焦点分发——对话框走 `handle_dialog_key`，终端输入走快捷键表（`shortcuts.rs`）、Tab 补全/历史、IME、发送到 `write_session_input`；粘贴支持多行警告（`Dialog::PasteWarning`）与程序剪贴板策略。
- 终端文件传输期间（`SessionUi::is_transfer_active`）会话字节由 xmodem/zmodem 占用，视图显示提示条。

### 5.3 查找、历史、提示与高亮

| 模块 | 关键内容 |
| --- | --- |
| `find.rs` | `SEARCH_HIGHLIGHT_LIMIT`（10）、`FindOptions`（13）、`MatchSpan`（20）；`compile`(57，整词/大小写/正则编译；已删未使用的 `query_error`)、`find_matches`(72)、`find_matches_limited`(82，高亮截断到上限，导航可在外部按需重扫) |
| `history.rs` | `MAX_ENTRIES`/`MAX_SUGGESTIONS`/`MIN_GAIN`/`MIN_INPUT`/`PREFIX_BONUS`/`HOST_BONUS`（6 起）；`CommandSuggestion`（18）、`CommandHistory`（30）：内存镜像、按前缀/主机加权排序、去重与上限淘汰 |
| `terminal_prompt.rs` | `USER_PROMPT`/`BARE_PROMPT`/`WINDOWS_PROMPT`/`CONTINUATION_PROMPTS`/`DEVICE_PROMPTS` 正则；`shell_prompt_end`(62)、`is_shell_prompt`(103)、`is_input_prompt`(112) |
| `semantic.rs` | `SemanticRange`/`SemanticLine`；大量分类正则（日志级别、URL/IP、路径、HTTP、Git、diff、prompt 等；未使用的 `PERMISSION_TOKEN` 正则已删）；`Palette`(224) 与 `DARK`/`LIGHT`、颜色混合与缓存键 `SemanticCacheKey`(326)；`semantic_line(text, …)`(331) 输出每行分段颜色；`windterm_line`(515)；`shell_prompt_end` 改为 `pub use crate::terminal_prompt::shell_prompt_end` 去重 |
| `serialx.rs` | `Ink` 调色、`serialx_line(text, light)`(676) 及规则/测试；用于 `serialx-dark`/`serialx-light` 主题的语义高亮 |
| `osc52.rs` | `parse_osc52(data)`(21)：解析 `Pc;Pd`，只接受默认/剪贴板/选择集，拒绝查询 `?` 与主/辅选区；`Osc52Scanner`（69）跨块扫描 OSC 52 前缀与终结符（上限 `MAX_PENDING`） |
| `ai_tools.rs` | `AI_CLIS`、`PREFIXES`、`ONE_SHOT_FLAGS`、`ONE_SHOT_SUBCOMMANDS`；`is_ai_session_command(command)` 判定是否启动长期 AI CLI 会话（`SessionUi` 活动状态据此区分“AI 运行/完成”与普通命令） |

---

## 6. tmux 集成

- `tmux_protocol.rs`：`TmuxStreamEvents` trait（10）与 `TmuxStream`（20）：解析 tmux `-CC` 控制模式的 `DCS 1000p` 起始/结束与命令行（`MAX_LINE`）；`TmuxPaneStream`（113）分离 pane 输出流；`tmux_bytes`（147）做输出转义；`TmuxLayout`/`TmuxDirection`（172/183）、`parse_tmux_layout`（189）递归解析布局、`tmux_leaves`（294）、`tmux_id`（301）。
- `tmux_client.rs`：`TmuxClient`（63）——命令请求/批处理队列（`request`/`batch`，15 秒超时）、`pump` 发送；响应解析 `parse_begin`(305)/`parse_output`(328)、`%begin/%end/%error` 与 `%output`/`%notify` 分发；`send_tmux_bytes`(347)、`is_pane_id`(360)。
- `tmux.rs`：`TmuxRestoreModes`（对应 `MODE_FORMAT` 20 项模式）；`TmuxUiEvent`（90）；`TmuxPane`（106，含自己的 `TerminalView`、选区、`TmuxPaneStream`、`ready`/`restoring`）；`TmuxWindow`（120）、`TmuxSession`（125，字段含 `base_id`、`service`、`encoding`、`scrollback`、`event_tx`、`language: LanguageContext`、`stream`、`client`、`visible`/`connected`/`error`、`windows`/`active_window`/`active_pane`/`panes`）。
  - 主流程：`receive`(221) 汇总基础输出与协议事件；`start`(250)/`end`(288)/`dispose`(307)/`disconnect`(314)（已删死方法 `close_pane`、`direction_label`，`RawEvent::Data` 死变体已删）。
  - 同步：`schedule_refresh`(329)、`request_windows`(338，按 `WINDOW_FORMAT` 取窗口/布局)、`notify`(455) 处理 `%output`/窗口/布局变化、`handle_event`(398) 消费 `TmuxUiEvent`（Output/Notify/Windows/Restored/...）。
  - 模式恢复：`request_restore`(361) 以 `batch` 读取 alt 屏、主屏历史、`display-message` 模式与 pending 输出；`apply_restore`(800) 重置终端、恢复 alt 屏/滚动区域/光标/自动换行/插入/应用键盘/应用光标/鼠标跟踪/UTF-8 与 SGR/括号粘贴并回放 pending。
  - 操作封装：`request_pane_cwd`(640)、`write`(667)/`write_pane`(670)、`command`(688)、`select_window`(701)/`select_pane`(711)、`new_window`(726)、`split`(730)、`close_pane_of`(744)、`detach`(750)、`resize_pane`(756)、`resize_window`(769)。
- UI 侧：`SessionUi.tmux` 存在且 `visible` 时，`handle_core_event` 把原始字节交给 tmux 控制器，`render_pane` 选择 `render_tmux_workspace`；每个 pane 支持独立选区/复制/查找/滚动与分隔条拖拽（`ui_terminal.rs:1027` 起）；关闭窗格前弹确认（`request_close_tmux_pane`）。

---

## 7. 文件管理（Filer 与双栏文件工作区）

### 7.1 状态模型

- `FilerUi`（停靠面板，`state.rs:1004`）与 `FileWorkspace`（FTP/SFTP 文件会话，`state.rs:1011`）都由两个 `BrowserState`（local/remote）组成。
- `TransferUi` 登记进行中的下载/上传/删除/复制（`state.rs:1025`）；`EdgeTermApp.transfers` 以 id 索引，`transfer_counter` 递增生成 id。
- `SideRef` 区分四个浏览侧（停靠 Filer 的本地/远端、文件会话的本地/远端），`browser()`/`browser_mut()` 按侧取 `BrowserState`。

### 7.2 `files.rs` 操作（全部 `impl EdgeTermApp`）

- 路径与远端会话解析：`browser_ref`(87)、`remote_session_for`、`side_path`、`side_is_remote`、`side_title`；名称校验 `new_entry_problem`(46)，FTP 旧式列表错误本地化 `friendly_remote_error`(76)。
- 加载：`ensure_file_workspace`(164)、`load_local_browser`(194)、`run_local_side_op`(243，把 core 本地操作放到 `runtime().spawn_blocking`，完成后在 GPUI 任务里回到 UI 更新)、`load_remote_browser`(269)、`refresh_side`(346)、导航辅助。
- 路径与新建：`begin_filer_path_edit`(382)、`submit_filer_path_edit`(389)、`create_folder_prompt`/`create_file_prompt`/`rename_entry_prompt`/`delete_entry_prompt`（已删死的 `open_side_path_prompt`、`open_upload_prompt`）。
- 拖入：`drop_local_paths`(476)：系统拖入的本地路径按侧处理——远端侧按条目类型分流上传，本地侧复制到当前目录并给出已在目录中的汇总。
- 激活与打开：`activate_file_entry`(770，目录进入/文件打开)、`open_local_with_app`/`open_local_with_dialog`、`open_remote_with_app`。
- 远端编辑与拖出：`open_remote_file`(869，下载到 `remote_edit` 副本目录并用默认程序打开，随后监视回写)；`prepare_remote_drag`(792，后台下载到 `drag_staging_path` 并登记 `RemoteDragStaging`)、`release_remote_drag`。
- 下载：`download_selected`(963)、`pick_download_dir`、`download_items_checked`(1055，批量冲突预检)、`download_items_now`（已删死的 `download_items`）。
- 上传：`upload_selected`(1167)、`pick_upload_paths`、`upload_items`(1214)、`upload_items_now`(1253)、`perform_batch_confirm`（已删死的 `upload_local_path`）。
- 传输生命周期：`begin_transfer`(1336)、`latest_transfer_for_session`(1367)、`cancel_transfer`(1375)、`finish_transfer`、`settle_transfer`(1393)。
- 删除：`delete_entries_now`(1420，逐项容错并汇总失败项)。
- 通用输入框提交 `submit_file_input`(1520)、设置 JSON `settings_json`(1677)、`open_input_dialog`(1681)。

### 7.3 选择、排序与图标

- `file_selection.rs`：选择模式 `SelectMode`（14）与点击判定 `click_mode`(24)、`select_entry`(49)、右键保留选择的 `select_for_menu`(91)；type-to-select `TypeRun`/`type_to_select`(113)；批量冲突 `BatchCollisions`/`batch_collisions`(184)（按平台折叠大小写）；冲突替换提示 `replace_prompt`(255)；自然排序 `compare_names`(339)、`sort_entries`(394)（方向/名称/大小/时间），支持独立目录排序。
- `file_icons.rs`：`DEFAULT_FILE`/`DEFAULT_FOLDER`；映射表 `FILE_NAMES`、`FILE_EXTENSIONS`、`FOLDER_NAMES` 及亮色变体；嵌入资源清单 `ICON_FILES`；`resolve(name, is_dir, theme)`(7253) 与 `IconAssets`（实现 `gpui::AssetSource`）。

### 7.4 渲染（`ui_files.rs`）

`file_context_menu`(37)、工具栏 `render_browser_toolbar`(227)、条目列表 `render_browser_entries`(323)、单栏浏览器 `render_browser`(573，含空态/loading/错误)、传输页脚 `render_transfer_footer`(665，进度/取消/失败提示)、停靠面板 `render_filer_panel`(786)、文件会话双栏工作区 `render_file_workspace`(922)。死函数 `filer_panel_width`/`local_file_items`/`select_all_local_files`/`browser_entries_count`/`browser_error`/`browser_selected`/`browser_path`/`file_upload_button` 已删除。

---

## 8. 终端文件传输与远程编辑

### 8.1 XMODEM / ZMODEM / 公共设施

- `transfer.rs`：`FILE_CHUNK_SIZE = 1 MiB`（12）；`TransferNoticeKind`（15）、`TransferEvent`（23：Notice / ToTerminal / ZmodemOffer / ZmodemPickFiles / SessionChanged 等，`ZmodemOffer` 不再携带死字段 `size`，`SessionChanged` 无字段）；`format_progress`(49)/`format_bytes`(65，唯一实现，UI 侧统一引用)/`ChunkedFileReader`(88)/`BufferedFileWriter`(156)/`localize_detail`(235)。
- `xmodem.rs`：协议常量与状态机（`SOH/STX/EOT/ACK/NAK/CAN`、`CRC_REQUEST`/`STREAMING_REQUEST`、`PAD`/`BACKSPACE`、`MAX_ERRORS = 10`、`SHORT_TAIL_BYTES = 896`）；`XmodemBlockSize`(57)、`CheckMode`(80)、`XmodemTiming`(86)、`TransferError`(111)、`XmodemLink`/`XmodemSource`/`XmodemSink` trait、`crc16`/`checksum`/`build_block`、`Inbox`(224)、`XmodemTransfer`(305，纯协议实现)、`XmodemController`(806 起：`new`、`set_language`、`is_active`、`consume`，已删死方法 `has_ended`/`fail`）。
- `zmodem.rs`：`MARKER = b"**\x18B"`（25）；`ZmodemRole::{Receive, Send}`(28)；内部状态 `ZmodemInner`/`ActiveZmodem`；`ZmodemController`(52)：
  - `consume(bytes) -> Vec<u8>`(120)：非活动时用 `MARKER` 检测会话起始，命中后接管字节流并返回空；活动时把字节送入协议任务；
  - `cancel`(164)、`session_ended`(177)、`dispose`(189)、`start_session`(201)；协议本体使用 `zmodem2` 的 `Receiver`/`Sender`，文件 I/O 走 `transfer.rs` 的桥，通知经 `TransferEvent` 回 UI；`safe_offered_name`(1019) 净化对端提供的文件名；`ask_offer` 不再接收未使用的 `size` 参数。
- UI 集成：`handle_core_event` 按 `tmux > xmodem > zmodem > 终端` 的优先级分流字节（`state.rs:3114` 起）；`SessionUi.transfer_notice` 显示最近通知；`transfer_events` 泵（`state.rs:3367`）消费 `TransferEvent`。

### 8.2 `remote_edit.rs`

- `RemoteEditStatus::{Uploading, Synced, Error(String)}`、`RemoteEditEvent { remote_path, name, status }`（12 起，已删死字段 `session_id`）。
- `Watch` 记录 session/远端路径/本地副本/`stamp: (SystemTime, len)`；`State` 持有 watches；`RemoteEdits`（38，Clone）持有 `AppService` 与事件发送端（已删未使用的 `stop_all`）。
- 流程：为远端文件分配/复用本地副本（在临时目录中按 `<session>-<pathhash>/<name>` 组织，见 `short_session` 185/`path_hash` 198）→ 本地程序打开 → 后台线程定期比较 mtime/大小 → 变化即调用 `service.sftp_upload` 回写并通过事件上报。事件由 `EdgeTermApp::start_remote_edit_pump`（`state.rs:3321`）显示到 UI。

---

## 9. Sender

### 9.1 `sender.rs`（逻辑）

- 常量：`SENDER_PAGE_SIZE`（19）、`LINE_GAP_MS`/`LINE_TIMEOUT_MS`（逐行发送时序）。
- 文本拆分：`sender_units(text)`（36）把命令拆成按行/按单元发送的序列；`scope_chain`（按 Global→Kind→Group→Profile 优先级）、`scope_matches`。
- 目标与发送：`sender_targets`(89)、`sender_prompt_returned`(111)（利用提示符识别判断命令结束）、`sender_write_unit`、`prepare_sender_batch`(186)、`start_manual_sender_send`(315)、`finish_manual_sender_batch`(281)、`send_sender_text`(367)、`send_saved_command`(376)、`stop_sender_sending`(396)、`stop_sender_schedule`(404)。
- 编辑器与命令库：`toggle_sender_target`(413)、`cycle_sender_ending`(418)、搜索/可见列表/分页、作用域选择、`open_sender_save_menu`(581)、`save_sender_command`(603)、`cancel_sender_edit`(653，恢复 `SenderDraft`)、`repeat_saved_command`(673)、`open_sender_more`(691)、`edit_saved_command`(700)、`delete_saved_command`(727)、`set_saved_command_color`/`ending`/`scope`、`open_sender_repeat_dialog`(828)、`apply_sender_repeat`(858)。
- 定时重复：`start_sender_schedule`(880，创建 `ScheduleState` 与停止令牌，按 `every` 秒/`times` 次调度)；`schedule_targets`、`schedule_after_tick`、`schedule_status`。
- 输入与菜单：`handle_sender_key`(1060，Enter 发送/多行输入等)、`sender_target_label`(1153)、`sender_clear`(1170)、`sender_context_menu`(1176)。13 个未使用辅助（`sender_prompt_signature`/`cycle_sender_color`/`sender_scope_cycle`/`close_sender_more`/`scope_for_level`/`sender_ending_label`/`sender_dialog_error`/`open_sender_command_editor`/`sender_error_text`/`sender_open_repeat`/`sender_is_repeating`/`sender_scope_label`/`sender_ui_mut`/`sender_dialog_is_open`）已删除。

### 9.2 `ui_sender.rs`（渲染）

`impl EdgeTermApp`：`render_sender_tag`(116)、`render_sender_header`(216，标题/搜索/目标/颜色/换行等控件)、`render_sender_compact`(284，42px 紧凑条)、`render_sender_panel`(426，编辑区 + 已保存命令网格/分页)、`render_sender_more_popup`(662)；死函数 `sender_color_names` 已删除。

---

## 10. 对话框、设置与基础设施

### 10.1 对话框渲染 `ui_dialogs.rs`

`render_dialog(theme)`(101) 按 `Dialog` 变体分发（已无 `Dialog::Settings` 分支）；共用辅助 `preview_lines`(17)、`two_col`(77)、`danger_button`(88)、`dialog_field`/`with_placeholder`/`checkbox`/`select_box`、会话卡片/子类型选择/表单分区。具体渲染：

- `render_clipboard_prompt`(497)：OSC 52 写入确认（含 always 选项）。
- `render_session_dialog`(1667)：会话编辑器（协议、连接、认证、跳板、兼容、行为、录制、颜色等）。
- `render_host_key_dialog`(2316)、`render_auth_dialog`(2427)、`render_close_confirm`(2488)、`render_confirm`(2578)/`render_confirm_danger`(2596)、`render_paste_warning`(2630)、`render_input_dialog`(2739)、`render_delete_profile_dialog`(2785)、`render_delete_group_dialog`(2874)、`render_group_name_dialog`(2919)。
- 对话框键盘处理与滚动由 `dialogs.rs::handle_dialog_key`（`dialogs.rs:1057`）与 `state.rs` 绑定的按键路由调用；`scroll_active_dialog_by`(950) 按当前对话框选择滚动句柄。

### 10.2 `ui_settings.rs`

- 旧的整块 Settings 对话框（`render_settings_dialog`/`settings_toggle`/`settings_stepper` 及 `settings_dialog_open` 等辅助）不可达，已删除；常规显示/终端设置通过 `Dialog::Display` 的 `display_setting_row`（`ui_settings.rs:14`）等内联控件修改。
- Display 设置（`Dialog::Display`）：`display_setting_row`(14)、`display_stepper_control`(58)、`display_font_picker`(191，可编辑过滤字体族列表)。
- `render_update_dialog`(659)：按 `UpdateState` 显示检查/最新/可用/下载进度/安装/错误，并触发 `install_update`。
- `render_shortcuts_dialog`(795)：命令列表、当前绑定、录制状态、重置/清除。
- `render_about_dialog`(933)、`render_message_dialog`(978)、`render_ssh_config_dialog`(1012，别名多选与导入)、`toggle_ssh_alias`(1002)。

### 10.3 设置 `settings.rs`

- **异步写盘**：`SettingsJob::{Save, Flush}` 与 `settings_writer()`（`settings.rs:22-58`，线程 `edgeterm-settings`）；`write_settings_file` 用 `store::write_owner_only` 原子写。`save()`（529）在调用方序列化后入队，线程不可用时直写；`flush()`（544）等待屏障。
- **`Settings` 字段**（`settings.rs:151` 起，`rename_all = "camelCase"`，均带 serde 默认值）：
  - 界面/字体：`theme`、`font_family`、`font_size`(默认 14)、`panel_font_size`(12)、`panel_font_family`、`line_height`(1.25)、`ui_language: Option<String>`（None=跟随系统检测）、`i18n_dir`；
  - 终端：`cursor_blink`(true)、`cursor_style`("block")、`copy_on_select`（macOS false/其它 true）、`paste_warning`(true)、`program_clipboard`("ask")、`confirm_close`(true)、`quit_confirm`(true)、`terminal_scrollback`(20002)、`suggestions_enabled`(false)、`show_timestamps`(true)、`show_line_numbers`(true)、`semantic_highlight`(true)、`right_click`（macOS "menu"/其它 "copyPaste"）、`default_encoding`、`default_locale`、`default_backspace`("delete")、`default_record`(false)、`record_dir`；
  - 面板/布局：`show_session_panel`(true)、`show_filer_panel`(false)、`show_sender_panel`(false)、`panel_docks: PanelDocks`、`sidebar_width`(220，左侧)、`right_sidebar_width`(220，右侧，独立宽度)、`bottom_height`(164)、`sender_collapsed`、`background_opacity`(100)、`background_image`、`background_fit`("cover")；
  - Sender：`sender_repeat_every`(60)、`sender_repeat_times`(0)、`sender_save_level`("global")；
  - 其它：`shortcuts: ShortcutTable`、`window_width`/`window_height: Option<f32>`、`open_with_apps`。
- 常量（131 起）：`SIDEBAR_MIN 150`/`SIDEBAR_MAX 720`、`BOTTOM_MIN 80`/`BOTTOM_MIN_SENDER 120`/`BOTTOM_MAX 600`、`SENDER_COMPACT_H 42`、面板字号 9–18（默认 12）、终端字号 8–32（默认 14）、`SCROLLBACK_MAX 1_000_000`、`SCROLLBACK_DEFAULT 20_000`、背景透明度默认 100 / 首次 85。
- 持久化路径：`Settings::path()`（436）= `store::config_dir()/gpui-settings.json`；`load()`（440）读取并解析失败时记录日志回退默认值、补齐新增快捷键默认绑定、调用 `i18n::init(i18n_dir)` 与 `normalize()`（469 起：字号/行高/回滚/背景适配/左右面板宽度/底栏高度/重复次数/`ui_language`/`i18n_dir`/`sender_save_level`/`program_clipboard` 夹取与校验）。
- 导入导出与基准字段兼容：`baseline_to_current` 把基准（旧 Tauri 版）设置字段名映射到当前结构；`export_value`（367）导出时写基准字段名（`terminalBackgroundFit`、`panels`、`gutterMode`、`uiLanguage` 等，并自动包含新增的 `rightSidebarWidth`）；`import_value`（435）先映射再 `merge_import`（与当前 JSON 深合并，仅覆盖文件提到的字段，随后 `normalize`）。
- `ui_language()`（551）：Some 用其值，None 用 `i18n::normalize_language(detect_system_language())`（死方法 `is_zh` 已删）。
- 面板查询/修改：`panel_visible`/`set_panel_visible`/`dock_of`（558 起）。

### 10.4 快捷键 `shortcuts.rs`

`KeyChord`（9，包含组合键解析/显示/平台修饰键）、`key_label`、`code_from_key`(127)、`chord_problem`(241，冲突/无效校验)；`AppShortcut` 与命令表 `COMMANDS`(321：newSession、closeSession、prevTab、nextTab、splitRight、splitDown、prevPane、nextPane、copy、paste、selectAll、find、findNext、clear、revealCwd、panelSessions/Filer/Sender)；`ShortcutTable`（433）序列化自定义绑定并在 `defaults()` 中提供默认值，`parse_chord`(482)；未使用的 `ShortcutTable::get`/`reset` 已删除，测试改用 `chord()`。

### 10.5 主题、布局与停靠

- `theme.rs`：`ThemeMode`（8：Dark/Light/SerialxDark/SerialxLight，kebab-case 序列化、`ALL`、`label`、`is_light`；死方法 `as_key` 已删）；`Theme`（39）含应用/面板/终端/高亮/ANSI 0-15 等颜色字段（死字段 `bg_terminal`/`panel_sender`/`panel_filer` 已删）；`Theme::mode`（73）与四套具体调色板（`dark` 等）。
- `layout.rs`：`SPLITTER_PX = 5.0`（13，接缝透明命中区厚度）、`MIN_PANE_PX = 120.0`（15）；`SplitDir { Row, Column }`(18)、`SplitSide`(25，方向与前后)、`LayoutNode::{Leaf, Split{direction, children, sizes}}`(46，比例为相对父级的分数)；`pane_pixels(workspace_w, workspace_h)`(59) 递归返回每个窗格像素尺寸，窗格紧贴无间隙均分；`split_pane`(113)/`remove_pane`(198)/`set_split_sizes`(232)/`normalize_split`(265)。旧的分数矩形 API（`Rect`/`SplitterRect`/`LayoutRects`/`rects`/`adjacent_pane`/`resize_split`/`walk_rects`）已删除，测试改为验证 `pane_pixels`。
- `panel_dock.rs`：`MIN_PANEL_PX = 72.0`（15）；`PanelName::{Sessions, Filer, Sender}`（19）、`DockSlot::{Left, Right, Bottom}`（64）、`PanelDocks`（87，默认布局与 `normalize()`、自定义 `Serialize` 保持稳定字段格式；死方法 `is_default` 已删）。
- `panel_dock.rs` 与 `interaction.rs`、`ui_dock.rs` 共同实现：拖动面板标题换槽/排序、同一槽多面板权重调整、面板宽度/底栏高度夹取（与窗口尺寸联动）、左右侧栏独立宽度、落点插入线与预览。

### 10.6 输入法与崩溃报告

- `ime.rs`：`clear_ime_preedit`(18)、`ime_target`(26)/`ime_field_target`(40) 决定当前焦点是否接受 IME、`ime_commit_text`(54)；`impl EntityInputHandler for EdgeTermApp`（81）实现 `text_for_range`、`selected_text_range`、`marked_text_range`、`unmark_text`、`paste`、`replace_text_in_range`、`replace_and_mark_text_in_range`、`bounds_for_range`、`character_index_for_point`、`accepts_text_input`。终端、对话框字段、Sender 三字段、查找、会话过滤、Filer 路径和 Display 内联编辑都经由该入口接收组合/提交文本。
- `crash_report.rs`：`REPORT_FILE = "crash-report.txt"`（8）；`PENDING_CRASH` 缓存待渲染的崩溃文本；`describe_crash`(24) 生成含时间/平台/版本/消息/位置/回溯的报告；`report_path`(54)/`write_report`(61)；`RECENT_ERRORS` 环形记录 `record_error`(81)/`recent_errors`(90)；`install_panic_hook`(99) 在 panic 时写报告并保留给崩溃页（`ui.rs:2085` 的 `render_crash_screen` 渲染，`main.rs:58` 安装）。

### 10.7 更新 `updater.rs`

- `RELEASES_URL`/`LATEST_API`（GitHub Releases）；`ReleaseInfo { version, url, body, download }`；`UpdateState`（Idle/Checking/UpToDate/Available/Downloading{downloaded,total}/Installing/Error）；`compare_versions`(62，分段数值比较，预发布低于正式版)；`parse_release`(94)/`pick_asset`(126，按平台挑资产)。`helper_command`(13，Windows 下为 `curl`/`msiexec` 加上 `CREATE_NO_WINDOW`，避免无控制台的 GUI 进程在启动检查更新或下载更新时弹出控制台窗口)。
- `download`(172)：`curl` 流式下载并轮询进度；`InstallOutcome`、`UpdateFormat`（按扩展名 + AppImage 魔数识别）；`install(lang, …)`(306) 分派：裸 ELF/PE 替换自身、`copy_staged`、AppImage 替换 `$APPIMAGE`/自身（`install_appimage` 362）、`.deb`（`pkexec dpkg -i` → `sudo -n` → `dpkg -i`，`install_deb` 405）、`.msi`（`msiexec /i … /passive /norestart` 接受 3010，`install_msi` 434）；`relaunch`(469)、`check_for_update`(499)。

### 10.8 国际化 `i18n.rs`

- 设计（文件头注释）：英文原文即键；内建 `en` 与 `zh-CN`（`BUILTIN_EN`/`BUILTIN_ZH_CN`），`zh-CN.json` 由 `include_str!` 嵌入；用户可在 `<config>/EdgeTerm/i18n`（或 `EDGETERM_I18N_DIR`、设置 `i18nDir`）放置 `config.json`（默认语言、回退链、语言列表）与 `<lang>.json`（`{language, messages}` 或扁平 map）。
- 注册表：`REGISTRY: OnceLock<RwLock<Option<Registry>>>`，字符串 `Box::leak` 成 `'static`；`load_registry`(374)、`config_dir`、`init`(395)、`available_languages`(404)、`normalize_language`(415)；死函数 `reload` 已删除（配置目录在进程启动/`init` 时加载）。
- 系统语言检测：`detect_system_language`（423）——Windows `GetUserDefaultLocaleName`、macOS `defaults read -g AppleLocale`/`AppleLanguages`、其它平台回退 `LC_ALL`/`LC_MESSAGES`/`LANG`；`classify_locale`（436）把 `zh*` 映射到 `zh-CN`，其余到 `en`。
- 翻译与错误本地化：`t(language, key)`（回退链后原样返回 key）、`translate(language, key, params)`(518)；`localize_app_error`(527)、`localize_diagnostic_text`(537，先 `classify_message` 还原结构化错误，再尝试直接 key 翻译)、`localize_coded`(550，按模板与参数顺序填充并递归本地化嵌套错误)。
- `LanguageContext`（592）：`Arc<Mutex<String>>` 语言句柄，`set`/`code`/`t`/`translate`/`localize_error`/`localize_message`；`EdgeTermApp::sync_controller_languages`（`actions.rs:1206`）在切换语言时推送给 xmodem/zmodem/tmux 等后台控制器。
- `ui_language` 为 `Option<String>`：未手动选择时每次通过 `detect_system_language()` 决定，选择后写入 `Some(code)` 并在 `normalize` 时校验；导出时仍写出实际生效语言代码。
- 校验：`scripts/check-i18n.py` 扫描 `.tr/tr_args/tr_format/translate` 的字面量键，检查每个内建语言包有非空翻译、占位符一致、无重复 JSON 键。

---

## 11. 测试与质量状态

- `cargo test --workspace --locked`：gpui crate `129 passed`（core `127 passed / 2 ignored`）。测试集中在纯逻辑模块：`terminal.rs`（选择/软换行/流式解码/查找）、`find.rs`、`history.rs`、`semantic.rs`、`serialx.rs`、`tmux*.rs`（协议分帧、布局解析、模式恢复）、`xmodem.rs`/`zmodem.rs`（协议状态机）、`file_selection.rs`、`file_icons.rs`（图标解析）、`updater.rs`（版本比较、资产选择、更新包识别）、`ui_terminal.rs`（粒子帧）、`i18n.rs`、`layout.rs`（分屏与 `pane_pixels` 分隔条扣除）、`panel_dock.rs`、`shortcuts.rs`、`settings.rs`、`sender.rs` 等。
- 构建/静态检查：`cargo clippy --workspace --all-targets --locked -- -D warnings` 零告警；`cargo rustc -p edgeterm-gpui --bin edgeterm --locked -- --force-warn dead_code` 零告警；`cargo fmt --all --check` 与 `check-i18n.py` 同属门禁。

---

## 12. 设计要点、限制与阅读提示

1. **单一状态中枢 + 方法式动作**：没有 Redux/Zustand 式 reducer；`EdgeTermApp` 的字段就是全部状态，动作是 `impl EdgeTermApp` 方法，渲染是 `impl Render` 与各 `ui_*.rs` 的组合。新增功能通常需要同时改 `state.rs`（状态/字段）、`actions.rs` 或领域模块（逻辑）、`ui_*.rs`（绘制）以及 `locales/zh-CN.json`（文案）。
2. **UI 线程不做阻塞工作**：core 调用要么是纯内存/非阻塞，要么通过 `runtime().spawn_blocking`/异步任务完成后再回到 GPUI（例：`files.rs:243` 的 `run_local_side_op`、`download_items_now`、`prepare_remote_drag`）。本地设置与 store 写盘也有独立线程（`settings.rs:22`、core `store.rs`）。
3. **重绘有节流**：core 侧输出 8ms/64KiB 聚合、事件泵 256 条合批、光标闪烁与活动动画只在需要时 notify（`has_cursor_to_blink`/`has_tab_animation`），查找高亮限制数量但导航按需重扫。
4. **测量驱动的布局与窗口记忆**：窗格像素尺寸用 `LayoutNode::pane_pixels` 无间隙均分（板块紧贴、分隔条为覆盖接缝的透明命中区）；终端 cols/rows 优先用 `terminal_bounds` 的实测绘制尺寸并在 64ms 后回写一次；左右侧栏各自持久化宽度并按窗口/最小工作区夹取，底栏高度同样夹取；活动窗格只改变边框颜色、不改变内容盒；分隔条命中区厚度统一 `SPLITTER_PX`，最小窗格 `MIN_PANE_PX`、最小停靠面板 `MIN_PANEL_PX`。窗口恢复尺寸与最大化状态经 `observe_window_bounds` 监听、400ms 防抖写入 `appearance.json`，启动时恢复并在退出前立即落盘；菜单子菜单与查找浮层均按窗口尺寸夹取/翻转，避免溢出或遮挡。
5. **终端模型是自研 + vt100**：`vt100::Parser` 负责 ANSI 解析与屏幕/回滚，除 `vt100` 之外的选区、软换行拼接、逻辑行/历史、gutter 时间、OSC 3008/OSC 52、鼠标上报、查找、光标形状都在 `terminal.rs`/`ui_terminal.rs` 实现。
6. **tmux 用 `tmux -CC` 控制模式**：每个 tmux 窗格有自己的 `TerminalView`、选区与流解析器；恢复流程依赖 `MODE_FORMAT` 的 20 项 `display-message` 值与 `apply_restore`，模式覆盖不完整时会出现显示差异，修改需同步更新 `TmuxRestoreModes` 与测试。
7. **文件安全边界在 core，UI 负责交互**：`BrowserState`/`TransferUi` 只保存展示与进度；真正的路径授权校验（`LocalScope`、`TransferAccess`、`checked_absolute`）在 `AppService` 与 core 内执行。UI 侧拖入/拖出依赖 `drop_local_paths`、`RemoteDragStaging` 与 core 的 `drag_staging_path`。
8. **错误本地化的两级机制**：后台任务/通道会把 `AppError` 退化为字符串，因此所有展示前都经 `localize_diagnostic_text`（`tr_args` 的 `error` 参数、`toast`、`handle_core_event` 的 state message 等）；新增 core 错误码时需同时补 `ErrorCode` 模板与 `zh-CN.json` 词条。
9. **平台差异**：非 macOS 设置 `TitlebarOptions::appears_transparent = true` 隐藏系统标题栏并自绘窗口按钮（`main.rs:92-105`；Windows 的控制区命中由 `ui.rs` 的 `WindowControlArea` 提供）；macOS 保留系统红绿灯；Windows 发布构建以 GUI 子系统启动（`main.rs:4`）；`right_click`/`copy_on_select` 默认值分平台（`settings.rs`）；系统语言检测分平台实现（`i18n.rs:423`）；更新安装支持 Linux/Windows 包管理器与 AppImage。
10. **文档范围说明**：本文按当前工作树结构与行号编写，未运行 GUI 做交互验证；界面级细节（视觉像素、动画时长手感、平台原生窗口行为）仍需在图形环境中实测。
