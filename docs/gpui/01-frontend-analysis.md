# EdgeTerm 前端详细分析

> 版本：`1.0.8-oi-io3`（`package.json`）
> 技术栈：React 19 + Zustand + xterm.js 6 + Tauri 2 + TypeScript/Vite
> 分析范围：仅前端（`src/` 与 `src/components/`），不涉及 Rust 后端内部实现；文中提到的 Tauri `invoke` 仅描述前端调用契约。
> 约定：为了行文简洁，正文中用“源码路径”直接标注依据，如 `src/store.ts`、`src/components/MenuBar.tsx:391`。

---

## 目录

0. [模块地图与源码组织](#0-模块地图与源码组织)
1. [整体架构与窗口布局](#1-整体架构与窗口布局)
2. [菜单与键盘快捷键](#2-菜单与键盘快捷键)
3. [对话框、提示与覆盖层](#3-对话框提示与覆盖层)
4. [设置项、默认值与取值范围](#4-设置项默认值与取值范围)
5. [主题与颜色体系](#5-主题与颜色体系)
6. [标签页、窗格与活动状态](#6-标签页窗格与活动状态)
7. [会话类型与 SessionDialog](#7-会话类型与-sessiondialog)
8. [Filer 文件面板](#8-filer-文件面板)
9. [Sender 命令面板](#9-sender-命令面板)
10. [终端行为](#10-终端行为)
11. [其他视图与功能模块](#11-其他视图与功能模块)
12. [状态持久化与数据文件格式](#12-状态持久化与数据文件格式)
13. [实现要点与边界情况汇总](#13-实现要点与边界情况汇总)

---

## 0. 模块地图与源码组织

前端全部源码位于 `src/`（约 4.5 万行，含测试），不使用路由库，状态管理采用 Zustand，终端采用 xterm.js，其余交互为 React 自绘组件。按职责可划分为以下几层；索引仅列关键文件，测试文件 `*.test.ts(x)` 就近放置在源码旁。

| 层级 | 文件 / 目录 | 主要职责 |
| --- | --- | --- |
| 入口与外壳 | `src/main.tsx`, `src/App.tsx`, `src/styles.css` | 渲染挂载、全局错误边界、首帧字体/兼容模式、顶层 DOM（MenuBar → 停靠/工作区 → 对话框）与全量 CSS（四主题、布局、动画） |
| 全局状态 | `src/store.ts`, `src/types.ts` | Zustand store：tabs/panes/layout/panels/profiles/groups/settings/各提示状态；默认值、localStorage 读写、导入导出、标签/窗格/停靠/设置 action |
| 布局与停靠 | `src/layout.ts`, `src/panelDock.ts`, `src/shortcuts.ts`, `src/platform.ts`, `src/sessionGroups.ts` | 分割树算法；停靠槽与默认/规范化；快捷键命令表、匹配与校验；平台判定；会话分组与分区常量（`SESSION_SECTIONS`/`KIND_LABELS`） |
| i18n | `src/i18n.ts`, `src/locales/zh-CN.ts` | 独立语言 store、`t`/`useT`、`<html lang>` 同步；英文原文为键、中文词典（859 行） |
| 会话动作 | `src/actions.ts`, `src/api.ts`, `src/nativeDialog.ts` | `ensureController`/`openSession`/重连/断线/复制标签/拆分/revealCwd；全部 Tauri `invoke` 与事件封装；原生对话框包装（先 `showPointer()`） |
| 终端核心 | `src/terminal.ts`, `src/terminalRegistry.ts`, `src/terminalPrompt.ts`, `src/terminalSearch.ts`, `src/terminalFind.ts`, `src/terminalPaste.ts`, `src/terminalTransfer.ts`, `src/osc52.ts`, `src/history.ts`, `src/imePatch.ts`, `src/aiTools.ts`, `src/encodings.ts` | xterm 宿主与控制器、注册表、提示符/命令识别、查找引擎、粘贴安全、传输状态、OSC 52 解析、命令历史、IME 补丁、AI CLI 识别、编码列表 |
| 终端渲染与高亮 | `src/semanticColors.ts`, `src/semanticPaint.ts`, `src/serialxHighlight.ts`, `src/terminal.ts`（主题段） | WindTerm 风格语义着色、serialX 语义高亮、四套 xterm 调色板、gutter 绘制 |
| Filer / 文件 | `src/components/panels/FilerPanel.tsx`, `src/components/FtpPane.tsx`, `src/components/FileIcon.tsx`, `src/fileSelection.ts`, `src/fileSort.ts`, `src/fileIcons.ts`, `src/filerActivity.ts` | 文件选择/批量冲突、排序、图标映射、传输活动状态、双栏 FTP/SFTP 工作区 |
| Sender | `src/components/panels/SenderPanel.tsx`, `src/senderUnits.ts`, `src/senderSchedule.ts`, `src/senderScope.ts`, `src/senderSend.ts`, `src/senderColors.ts` | 命令单元拆分、逐会话发送、定时重复、作用域链与保存层级、8 色标签 |
| 其他协议/功能 | `src/xmodem.ts`, `src/zmodem.ts`, `src/zmodem-js.d.ts`, `src/dataTransfer.ts`, `src/updater.ts`, `src/crashReport.ts`, `src/fonts.ts`, `src/overflowTooltip.ts` | XMODEM/XMODEM-1K、ZMODEM（`zmodem.js` Sentry）、会话/设置导入导出、自动更新、崩溃报告、字体栈与探测、文本溢出 tooltip |
| tmux 集成 | `src/tmux.ts`, `src/tmuxClient.ts`, `src/tmuxProtocol.ts`, `src/tmuxRegistry.ts`, `src/useTmux.ts`, `src/components/TmuxWorkspace.tsx` | 控制 CLI/控制模式协议、状态恢复、窗格映射、React hook 与工作区视图 |
| 组件（壳与工作区） | `src/components/MenuBar.tsx`, `PanelDocks.tsx`, `Workspace.tsx`, `TabStrip.tsx`, `TerminalPane.tsx`, `Splitter.tsx`, `ContextMenu.tsx`, `ComboBox.tsx`, `SearchOverlay.tsx` | 标题栏/菜单、停靠区/拖放覆盖层、窗格树渲染、标签条、终端宿主、分割条、通用菜单/下拉、查找覆盖层 |
| 组件（面板） | `src/components/panels/SessionPanel.tsx`, `FilerPanel.tsx`, `SenderPanel.tsx` | 三个停靠面板（`src/components/panels/*`） |
| 对话框与提示 | `src/components/SessionDialog.tsx`, `FontSizeDialog.tsx`, `ShortcutsDialog.tsx`, `DeleteProfileDialog.tsx`, `GroupNameDialog.tsx`, `DeleteEntryDialog.tsx`, `AuthPromptDialog.tsx`, `HostKeyDialog.tsx`, `ClipboardWriteDialog.tsx`, `PasteWarningDialog.tsx`, `CloseSessionDialog.tsx`, `QuitConfirmDialog.tsx`, `SshConfigImportDialog.tsx`, `UpdateDialog.tsx`, `ErrorBoundary.tsx`, `dialogAttention.ts`, `useDialogDrag.ts`, `icons.tsx`, `menuPlacement.ts`, `submenuHover.ts`, `comboMatches.ts` | 全部模态/非模态对话框、对话框闪烁与拖动、图标（Codicons 包装）、菜单定位/子菜单悬停、下拉匹配 |

典型依赖方向（避免循环）：

1. `types.ts` / `platform.ts` 为纯类型与常量底座；`store.ts` 依赖 `types`、`layout`、`panelDock`、`shortcuts`（默认值/校验）、`i18n`、`api`、`dataTransfer`。
2. `actions.ts` 依赖 `store`、`api`、`terminalRegistry`，在 `ensureController` 内动态 `import("./terminal")` 并延迟拉入 xterm；终端控制器只通过回调把命令活动回报给 store，通过 `terminalRegistry` 暴露给 UI。
3. 组件通过 store selector、`useT()` 与 `actions` 交互；`api.ts` 是唯一 Tauri `invoke` 边界，`nativeDialog.ts` 统一保证调用系统对话框前隐藏自绘菜单/指针状态。
4. 重模块全部 `React.lazy`/动态 `import`：`SessionDialog`、`FtpPane`、`TmuxWorkspace`、`TmuxPane`、`terminal.ts`，保证启动壳轻量。`SearchOverlay` 只依赖 `terminalSearch.ts` 的纯函数而不直接导入 `terminal.ts`。

文件命名约定：`*Dialog.tsx` 为模态对话框；`*Panel.tsx` 为停靠面板；无 `.tsx` 的 `sender*.ts`、`file*.ts`、`terminal*.ts` 为可单测的纯逻辑/引擎；`*.test.ts` 与源码同目录。文件行数较大的热点是 `terminal.ts`（3045）、`FilerPanel.tsx`（2104）、`store.ts`（1901）、`SessionDialog.tsx`（1491）、`SenderPanel.tsx`（1273）、`styles.css`（5409）。

---

## 1. 整体架构与窗口布局

### 1.1 启动入口与顶层组成

- 渲染入口为 `src/main.tsx`：挂载 `App`，外层包 `AppErrorBoundary`，并在首帧前调用 `applyFonts()` 发布 `--font-ui` / `--font-mono`、切换 `compatibility-mode` 类；同时全局屏蔽原生右键菜单和 WebView 刷新快捷键（F5、⌘/Ctrl+R），安装全局错误捕获与文本溢出工具提示。
- `src/App.tsx` 是应用壳：管理停靠面板、工作区、全部全局对话框/确认框、后端事件订阅、主题与背景效果。
- 状态集中在 Zustand store（`src/store.ts`）；界面语言由独立的小 store 维护（`src/i18n.ts`）。
- 与后端交互统一经 `src/api.ts` 封装的 `invoke`/事件；会话生命周期在 `src/actions.ts`，数据导入导出在 `src/dataTransfer.ts`，自动更新在 `src/updater.ts`。
- `SessionDialog`、`FtpPane`、`TmuxWorkspace`、`TmuxPane` 等较重组件使用 `React.lazy` + `Suspense`，xterm 本身也在首次创建终端时才动态 `import("./terminal")`（`src/App.tsx:63`、`src/actions.ts`、`src/components/TerminalPane.tsx`）。

顶层 DOM 结构（`src/App.tsx:571-780`）：

```
<div class="app" data-background-fit style="--panel-font-size; --buffer-font-size; --terminal-background-image">
  <MenuBar />                         // 标题栏 + 菜单栏 + 窗口按钮
  <div class="app-body">
    <div class="main">
      [DockArea dock="left"] [Splitter]      // 左侧面板停靠区
      <div class="center"><Workspace>        // 窗格分割、标签条、终端/文件工作区
          {children}                         // SearchOverlay 在活跃窗格上方
      </Workspace></div>
      [Splitter] [DockArea dock="right"]     // 右侧面板停靠区
    </div>
    [Splitter] [DockArea dock="bottom"]      // 底部面板停靠区
    <PanelDropOverlay />                     // 面板拖动换停靠区时的投放提示
  </div>
  <UpdateDialog />
  <SessionDialog /> <CloseSessionDialog /> <QuitConfirmDialog />
  <PasteWarningDialog /> <ClipboardWriteDialog /> <HostKeyDialog />
  <AuthPromptDialog /> <SshConfigImportDialog /> <FontSizeDialog />
  <ShortcutsDialog /> <About 内联对话框 />
</div>
```

### 1.2 标题栏与窗口控制

- `MenuBar`（`src/components/MenuBar.tsx`）自绘菜单栏并与系统标题栏合并：
  - macOS 使用自定义标题栏拖拽区与全屏/最大化状态查询（`readFullscreen`/`readMaximized`），并保留系统红绿灯区域；
  - Windows/Linux 在右侧绘制最小化、最大化/还原、关闭按钮，点击经 `windowControl("minimize" | "toggle-maximize")` 调后端；关闭按钮调用当前窗口关闭，从而触发退出确认流程。
  - 拖拽区只在指针移动超过 `DRAG_THRESHOLD_PX = 4` 时开始窗口拖动（避免和菜单点击冲突）。
- 关闭窗口/退出保护（`src/App.tsx:412-443`）：
  - 监听 `getCurrentWindow().onCloseRequested`。若 `quitConfirm` 为真且存在 `connecting`/`connected` 状态的标签页，则 `event.preventDefault()` 并弹出 `QuitConfirmDialog`；否则放行。
  - Tauri 菜单/系统侧转发的 ⌘Q 经 `api.onQuitRequested` 进入：若无需确认则直接 `exit(0)`，否则弹确认框。
  - 确认退出时才真正 `exit(0)`。
- 主窗口初始隐藏、待前端可用后由 `api.showMainWindow()` 显示；Windows 额外等两帧后调用 `finishMainWindow()`，避免 WebView2 启动底色闪烁（`src/App.tsx:213-227`）。

### 1.3 面板停靠系统

- 三个可停靠面板：`sessions`（Session）、`filer`（Filer）、`sender`（Sender），三个停靠槽：`left`、`right`、`bottom`（`src/panelDock.ts`）。
- 默认停靠：`left: ["sessions"]`、`right: ["filer"]`、`bottom: ["sender"]`；默认可见性只显示 `sessions`（`src/store.ts:168-172`、`src/panelDock.ts:37-42`）。
- 每个面板始终恰好属于一个停靠槽；隐藏（`panels[name]=false`）后再次显示会回到原槽原位置。
- 侧栏宽度初始 220px，拖拽 `Splitter` 限制在 **150–720px**；底栏高度初始 160px，普通状态限制 **80–600px**，底栏仅含展开的 Sender 时限制 **120–600px**（`src/App.tsx:183-185,646-711`）。
- Sender 可折叠为 42px 的紧凑条：仅当底栏只有 Sender 一个面板时才允许折叠（`senderCanCompact`），折叠/展开状态由 `senderExpanded` 控制；从紧凑态向上拖拽分隔条会先展开并进入 120–600 区间。
- 当活跃标签页是 FTP/SFTP 文件会话（`isFileSession`）时，Filer 面板强制不显示，因为文件会话自带双栏文件管理器（`src/App.tsx:573-578`、`src/components/TerminalPane.tsx`）。
- 面板本身可按住标题拖拽重新停靠（`src/components/PanelDocks.tsx`）：
  - 指针拖动阈值 `DRAG_THRESHOLD = 4px`；
  - 拖动时显示 `PanelDropOverlay`；放到已有停靠区按槽内位置计算插入点（`DataTransfer` 不上场，避免与 Tauri 文件拖放冲突）；
  - 拖到工作区边缘 25% 带宽内可停靠到左/右/底部，并给出插入线/区域预览；
  - 同一停靠区内面板之间最小保持 `MIN_SLOT_PX = 72px`；
  - 面板标题右键可切换停靠位置/重置布局（`MenuBar.tsx` 的 View → Panel Layout，以及面板右键菜单）。

### 1.4 工作区与窗格布局

- `Workspace`（`src/components/Workspace.tsx`）根据 `AppStore.layout` 布局树绘制窗格，每个窗格带自己的 `TabStrip`：
  - 布局节点为叶子（pane）或水平/垂直分割；分割尺寸以比例值存储（`src/layout.ts`）。
  - 分割线拖动改变比例，并至少保留 `MIN_PANE_PX = 120px` 的单窗格宽度/高度。
  - 所有会话（`tabs`）不是渲染在所属窗格 DOM 内部，而是以**扁平列表**按会话 key 渲染，再用绝对定位覆盖到所属窗格矩形上（`Workspace.tsx:112-170`）。这样把标签页拖到另一窗格或拆分窗格时只改定位样式，不重新挂载 xterm/FTP 组件，滚动缓冲、目录与进行中的传输都能保留。
  - 工作区内无任何标签页时显示 `EdgeTerm` 空状态、应用图标、新会话快捷键提示与“New Session”按钮（`Workspace.tsx:92-132`）。
- `TabStrip` 位于每个窗格顶部，显示该窗格打开的标签；活动标签由窗格 `activeTabId` 决定，整个工作区的活动标签是活动窗格的活动标签（`activeId`）。
- `SearchOverlay` 作为 `Workspace` 的 `children` 渲染在活动窗格矩形内（`pane-overlay`），跟随活动窗格尺寸（`Workspace.tsx:181-185`）。

### 1.5 外观、字体与背景图应用链

- 主题：
  - 写入 `document.documentElement.dataset.theme` 切换 CSS 变量（`src/App.tsx:302-330`）；
  - 遍历 `allControllers()` 对每个活动终端调用 `setTheme(theme, opacity)`，并同步语义高亮主题与查找高亮配色；
  - 调用 `api.setStartupTheme(theme)` 让后端记住下次启动窗口底色。
- 字体：
  - `src/fonts.ts` 为 UI 与终端生成完整字体栈；`main.tsx` 首帧前设置变量，`App.tsx` 在字体设置变化时再次 `applyFonts`；
  - 终端侧由 `TerminalHost` 响应式调用 `setFontSize` / `setFontFamily`；
  - 启动后 1 秒预加载 `terminal` 模块，并扫描系统字体提取最多 2 个 Nerd Font 符号回退字体（`symbolFallbacks`、`SYMBOL_FALLBACK_LIMIT = 2`，`src/fonts.ts:160-180`、`src/App.tsx:240-252`）；
  - Linux 额外通过 `api.systemMonospaceFamily()` 获取 fontconfig 解析的等宽字体，放在等宽栈最前避免字符宽度测量错位（`src/fonts.ts:104-139`）。
- 背景图：
  - store 只持久化保存的文件名；前端通过 `api.readBackgroundImage(name)` 读取字节并创建 `blob:` URL（`src/App.tsx:254-293`），卸载/替换时回收 URL；
  - 背景图 URL 与 `terminalBackgroundFit` 作为 CSS 变量/`data-background-fit` 挂在最外层 `.app` 上，使背景延伸到停靠面板之下；
  - 兼容模式下不加载、不显示背景图，透明度按 100 处理；
  - 首次设置背景图时，若当前不透明度仍为 100，自动降到 `BACKGROUND_OPACITY.first = 85` 以露出图片（`src/store.ts` `setTerminalBackgroundImage`）。
- 兼容模式：切换根节点 `compatibility-mode` 类、通知所有终端卸载/切换 WebGL 渲染器、关闭光标闪烁并强制不透明底色，同时调用 `api.setStartupCompatibilityMode` 持久到后端启动配置；保存失败会弹错误消息（`src/App.tsx:332-371`）。
- 后端事件订阅：`onSessionOutput` 把 base64 解码为字节后交给 tmux 或控制器；`onSessionState` 更新标签状态并在 `closed` 时向终端写入会话关闭提示；`onAuthPrompt` 排队键盘交互挑战（`src/App.tsx:374-403`）。

### 1.6 状态栏与状态信息分布

**当前实现没有全局状态栏**：`src/App.tsx` 顶层只有 `MenuBar` + `app-body`（停靠区/工作区），组件目录中无 StatusBar 组件，`src/styles.css` 中也没有 `.statusbar`/`.status-bar` 选择器（搜索确认）。`docs/tutorial.html` 中出现的 “Status bar / 状态栏” 属于教程/规划描述，与当前源码不一致，不应作为 GPUI 移植依据。实际状态信息分散在以下局部区域：

| 区域 | 位置 | 显示内容 |
| --- | --- | --- |
| Filer 底栏 `.filer-footer` | `src/components/panels/FilerPanel.tsx:1790` | 有传输时显示 `TRANSFER_LABELS` 标签、文件名、已传输/总量、进度条、取消按钮与元数据；空闲时显示拖放提示、错误，或选区/总数计数 |
| FTP/SFTP 工作区底栏 | `src/components/FtpPane.tsx:561,659` | 双栏下方 `.ftp-transfer-status` 显示上传/下载方向、进度/百分比/大小/错误/取消；每个 `FileBrowser` footer 显示条目数、选中数、当前路径 |
| 终端内传输通知 `.transfer-notice` | `src/terminal.ts`（`terminalTransfer.ts`） | X/ZMODEM 传输 active/success/error；active 常驻，成功 4500ms、失败 7000ms 后隐藏 |
| 标签条活动状态 | `src/components/TabStrip.tsx` | `command running` / `AI running` 粒子动画；完成未读 `— select to view`；“All sessions” 下拉中的编号、标题与活动状态 |
| 面板与标题说明 | 各面板 header / `title` | Session 面板 power 按钮 tooltip（`Disconnect`/`Reconnect`/`Connecting…`）、会话树 profile tooltip、Filer 行 tooltip（类型/大小/权限/属主）、Sender 标签 tooltip |
| 对话框错误/状态 | 各对话框 `.dialog-error`、按钮文案 | `Saving…`/`Connecting…`、导入结果汇总、更新进度、认证挑战队列等 |

因此为 GPUI 设计时，保持**每工作区/每面板自己的 footer 与 notice** 才是与现有行为对齐；若另加统一全局状态栏，应视为新增功能而非 parity 项。

---

## 2. 菜单与键盘快捷键

### 2.1 菜单栏完整条目

菜单数据在 `src/components/MenuBar.tsx:391-705` 构造。每个条目可带 `checked`（勾选/单选标记）、`disabled`、`shortcut`（显示当前绑定的快捷键文案）；带 `children` 时展开子菜单。快捷键文案由 `chordLabel(shortcuts[command])` 动态生成，用户改键后菜单同步更新。

#### Session 菜单

| 条目 | 行为 / 说明 |
|---|---|
| New Session… | 打开新建会话对话框，显示 `newSession` 快捷键 |
| Previous Session | 切到左侧标签，显示 `prevTab` |
| Next Session | 切到右侧标签，显示 `nextTab` |
| Previous Pane | 聚焦前一个窗格，显示 `prevPane` |
| Next Pane | 聚焦后一个窗格，显示 `nextPane` |
| Reconnect Session / Disconnect Session | 根据活动标签状态动态切换文本：已连接显示“Disconnect Session”，已关闭/错误显示“Reconnect Session”，连接中禁用/相应处理 |
| Close Session | 请求关闭当前标签，显示 `closeSession` |
| File Transfer → Send via XMODEM… | 以 128 字节块发文件 |
| File Transfer → Send via XMODEM-1K… | 以 1024 字节块发文件 |
| File Transfer → Receive via XMODEM… | 接收文件 |
| File Transfer → Cancel Transfer | 取消当前 XMODEM/ZMODEM 传输 |
| Timestamp & Line → Timestamp + Line Number | 边栏同时显示时间与行号（`gutterMode = "both"`） |
| Timestamp & Line → Line Number Only | 仅行号（`"line"`） |
| Timestamp & Line → Timestamp Only | 仅时间（`"time"`） |
| Timestamp & Line → No Gutter | 关闭边栏（`"off"`） |
| Export Sessions… | 导出 `.edgeterm` 会话数据文件 |
| Import Sessions… | 导入 `.edgeterm` 会话数据文件 |
| Import OpenSSH Config… | 选择并预览 OpenSSH 配置后批量导入 |

#### Edit 菜单

| 条目 | 类型 / 说明 |
|---|---|
| Copy | 复制终端选中文本，显示 `copy` |
| Paste | 粘贴到终端，显示 `paste` |
| Select All | 全选终端缓冲，显示 `selectAll` |
| Copy on Select | 勾选项：鼠标选中即复制 |
| Warn Before Multi-line Paste | 勾选项：多行/长文本/含危险控制符粘贴前确认 |
| Programs Can Set Clipboard → Ask / Allow / Deny | 单选子菜单：程序通过 OSC 52 写剪贴板的策略 |
| Right Click → Show Menu / Copy or Paste on right click | 单选子菜单（Windows/Linux 可切换；macOS 固定为菜单模式但配置项仍存在） |
| Clear Buffer | 清空屏幕与回滚缓冲，显示 `clear` |
| Command Suggestions | 勾选项：命令历史捕获与内联补全 |
| Clear Command History… | 弹原生确认框“Clear Command History”，确认后清空历史记录 |

#### Search 菜单

| 条目 | 说明 |
|---|---|
| Find… | 打开查找框（`find` 快捷键） |
| Find Next | 跳到下一个匹配（`findNext` 快捷键） |

#### View 菜单

| 条目 | 说明 |
|---|---|
| Session / Filer / Sender | 显示/隐藏对应面板的勾选项，快捷键分别为 `panelSessions` / `panelFiler` / `panelSender` |
| Panel Layout → 各面板 × Left/Right/Bottom | 动态生成：每个面板可选三个停靠位置的单选项，及 “Reset Panel Layout” |
| Split Right | 把当前会话的 profile 在右侧新窗格打开一份（tmux 模式下由 tmux 分屏），显示 `splitRight` |
| Split Down | 在下方新窗格打开一份，显示 `splitDown` |
| Reveal Working Directory in Filer | 让 Filer 定位到当前 shell 工作目录，显示 `revealCwd` |
| Theme → Dark / Light / Dark (serialX) / Light (serialX) | 四套主题单选 |
| Language → English / 简体中文 | 界面语言单选 |
| Confirm Before Quitting | 勾选项：带活动会话退出时确认 |
| Display Settings… | 打开显示设置对话框 |
| Keyboard Shortcuts… | 打开快捷键设置对话框 |

#### Help 菜单

| 条目 | 说明 |
|---|---|
| Tutorial | 用系统 opener 打开 `https://miskin-lee.github.io/EdgeTerm/tutorial.html` |
| Check for Updates… | 手动检查更新 |
| Export Settings… | 导出设置文件 |
| Import Settings… | 导入设置文件 |
| Restore Default Settings… | 原生确认后重置全部前端设置、删除背景图、重置语言与快捷键 |
| About EdgeTerm | 打开内联关于对话框（版本、简介、仓库链接） |

### 2.2 可重绑定快捷键命令与默认值

命令表位于 `src/shortcuts.ts`，共 17 个可配置命令：

`newSession`、`closeSession`、`find`、`findNext`、`clear`、`revealCwd`、`prevTab`、`nextTab`、`splitRight`、`splitDown`、`prevPane`、`nextPane`、`copy`、`paste`、`selectAll`、`panelSessions`、`panelFiler`、`panelSender`。

默认键位按平台在编译期选定（`IS_MAC`，`src/shortcuts.ts:144-260`）：

| 命令 | 菜单文案 / 含义 | macOS 默认 | Windows / Linux 默认 |
|---|---|---|---|
| `newSession` | New Session | ⌘N | Alt+N |
| `closeSession` | Close Session | ⌘W | Ctrl+Shift+W |
| `find` | Find | ⌘F | Ctrl+Shift+F |
| `findNext` | Find Next | ⌘G | Ctrl+Shift+G |
| `clear` | Clear Buffer | ⌘K | Alt+K |
| `revealCwd` | Reveal Working Directory | ⌘J | Ctrl+Shift+J |
| `prevTab` | Previous Session | ⌘[ | Alt+[ |
| `nextTab` | Next Session | ⌘] | Alt+] |
| `splitRight` | Split Right | ⌘\ | Ctrl+Shift+\ |
| `splitDown` | Split Down | ⌘⇧\ | Ctrl+Alt+\ |
| `prevPane` | Previous Pane | ⌘⌥[ | Ctrl+Alt+[ |
| `nextPane` | Next Pane | ⌘⌥] | Ctrl+Alt+] |
| `copy` | Copy | ⌘C | Ctrl+Shift+C |
| `paste` | Paste | ⌘V | Ctrl+Shift+V |
| `selectAll` | Select All | ⌘A | Ctrl+Shift+A |
| `panelSessions` | Toggle Session Panel | ⌘⌥← | Ctrl+Alt+← |
| `panelFiler` | Toggle Filer Panel | ⌘⌥→ | Ctrl+Alt+→ |
| `panelSender` | Toggle Sender Panel | ⌘⌥↓ | Ctrl+Alt+↓ |

固定快捷键（不可重绑定）：macOS 为 **⌘1–⌘9**，Windows/Linux 为 **Alt+1–Alt+9**，用于切换到第 1–9 个标签页（`tabNumberShortcut`，`src/shortcuts.ts:410-419`）。

设计约束（源码注释给出）：
- macOS 默认不占用单独的 Option（会输入字符）与 Ctrl（属于 shell）；普通 ⌘+字母作为应用快捷键。
- Windows/Linux 默认避开普通 Ctrl+字母（readline 控制字符）和 Alt+字母（readline Meta 层），改用 Ctrl+Shift+字母与 Ctrl+Alt 组合；`Ctrl+Shift+\` 等也被纳入。

### 2.3 快捷键校验、匹配与持久化

- 匹配使用 `KeyboardEvent.code`（物理键）为主，并对字母/数字接受 `event.key` 字符匹配，兼容非 QWERTY 布局（`chordMatches`、`codeCharacter`）。
- `chordFromEvent` 忽略单独的修饰键（Shift/Ctrl/Alt/Meta/CapsLock）。
- 校验规则 `chordProblem`（`src/shortcuts.ts:435-460`）：
  - 必须带真实修饰符：macOS 要求 ⌘/⌥/⌃；其他平台要求 Ctrl/Alt；仅 Shift+非字符键（Insert/Delete/Home/End/PageUp/PageDown/F1–F24）也允许；
  - macOS 保留键拒绝：⌘X（Cut）、⌘Q（Quit EdgeTerm）、⌘H（Hide EdgeTerm）、⌘M（Minimize）；
  - 数字键 ⌘1–9 / Alt+1–9 保留给固定标签切换，不可绑定。
- 快捷键对话框（`src/components/ShortcutsDialog.tsx`）：
  - 列出 17 个命令及固定标签键说明；
  - 点击某行进入录制状态，下一次按键作为候选；Esc 取消录制；校验失败显示通知；与已有命令冲突时自动将旧命令置空并提示“{chord} was taken from {command}”；
  - 每行可点“Remove shortcut”清空；
  - 点击遮罩或 Esc 关闭；提交后写回 store。
- 存储只保存与平台默认值的差异（`shortcutOverrides`），键 `edgeterm.shortcuts`；全为默认时删除该键（`src/store.ts:577-600`）。这样未来版本更新默认键位不会覆盖用户未改动的项。
- 快捷键分发：
  - 窗口级 keydown 处理器把 `matchAppShortcut` 解析出的动作分发到 store/actions（新建、切标签、切窗格、切换面板、清屏、revealCwd 等）；
  - xterm 的 `attachCustomKeyEventHandler`（`filterKey`）内也会匹配快捷键表，使 copy/paste/selectAll 在终端内部直接执行，其余匹配留给窗口级处理；
  - `SearchOverlay` 在打开期间处理自己的按键，并兼容快捷键切换标签/查找；
  - 终端内 Alt+方向键与 Backspace 行为不受快捷键表影响，单独在 `filterKey` 内处理（见 §10）。

### 2.4 完整快捷键与非可重绑定按键表

下表汇总除 §2.2 的 17 个可重绑定命令与 §2.2 的固定标签键外，所有源码中实际处理的键盘交互（按上下文分类）。

| 上下文 | 按键 | 行为 | 源码 |
| --- | --- | --- | --- |
| 全局/标签 | `⌘1–⌘9`（macOS）/ `Alt+1–9`（Win/Linux） | 跳到 `number` 为该数字的标签；固定不可重绑定 | `src/shortcuts.ts:410-419`、`TabStrip`/`App` 分发 |
| 全局 | `F5`、`⌘R`、`Ctrl+R` | 被全局 keydown 阻止，避免 WebView 刷新丢失终端 | `src/main.tsx` |
| 全局 | 原生右键菜单 | 全局阻止 `contextmenu`，所有菜单自绘 | `src/main.tsx` |
| 终端（锁定/closed） | 纯 `Enter`（非重复、非输入法组合、无修饰键） | 触发 `onReconnect` 重连 | `src/terminal.ts:898-916` |
| 终端（补全弹窗） | `↓` | 弹窗被动时进入候选列表选中第一项；已选中时下移 | `filterKey` |
| 终端（补全弹窗） | `↑`（仅已选中时）、`Enter`、`Tab` | 在候选中上移 / 接受当前候选 | `filterKey` |
| 终端（补全弹窗） | `Esc`（仅无修饰键且未组合输入） | 关闭补全弹窗（不传给 shell） | `filterKey` |
| 终端（补全弹窗） | `Shift+Delete`；macOS 另有 `Shift+⌫` | 删除/遗忘已选中的历史建议 | `filterKey` |
| 终端 | `Esc` | 若查找框打开则交由 `closeFindBox()` 关闭；否则传给 shell | `filterKey` |
| 终端 | `Alt+←/→/↑/↓`（无其他修饰） | 映射为 readline 词跳转/历史序列：macOS 左 `\x1bb`、右 `\x1bf`、上 `\x1b[1;5A`、下 `\x1b[1;5B`；其他平台 `\x1b[1;5D/C/A/B`（`ALT_ARROW_SEQUENCES`） | `src/terminal.ts` |
| 终端（Backspace=`^H` 模式） | `Backspace` / `Ctrl+Backspace` / `Alt+Backspace` | 交换 `^H` 与 `^?`：Backspace 发 `\x08`，Ctrl+Backspace 发 `\x7f`，Alt 保持 `\x1b` 前缀 | `src/terminal.ts:1011-1029` |
| 终端 | 绑定为 `copy` 的快捷键 | 有选区时复制；若为纯 `Ctrl+字母` 且无选区则放行给 shell（如 Ctrl+C 中断） | `filterKey` |
| 终端 | 绑定为 `paste` 的快捷键 | `pasteFromClipboard()`（含粘贴安全判断） | `filterKey` |
| 终端 | 绑定为 `selectAll` 的快捷键 | `term.selectAll()` | `filterKey` |
| 终端 | 其他已绑定应用快捷键 | 不拦截、交窗口级处理器（标签/窗格/面板/清屏等） | `filterKey` |
| 终端（macOS） | 纯 `⌘C` / `⌘V` / `⌘A` | 即使已改绑也吞掉，防止 WebKit/xterm 旧绑定残留 | `filterKey:1061-1077` |
| 查找框打开时 | `Find` / `Find Next` 快捷键 | 重新聚焦并全选查询 / 跳到下一个 | `SearchOverlay.tsx:39-44` |
| 查找框 | `Enter` / `Shift+Enter` | 下一个匹配 / 上一个匹配 | `SearchOverlay` |
| 查找框 | `Alt+C` / `Alt+W` / `Alt+R` / `Alt+L`（macOS 为 `⌥⌘+C/W/R/L`） | 切换 Match Case / Whole Word / Regex / Find in Selection（仅查找框聚焦时生效，终端内仍是 readline 键） | `SearchOverlay.tsx:56-98` |
| 查找框 | `Esc` | 关闭查找框；若焦点在框内则把焦点归还终端 | `SearchOverlay` |
| 对话框通用 | `Esc` | 取消/关闭（可编辑状态如 Sender 内联编辑、SessionDialog 快捷键录制除外） | 各对话框 |
| 对话框通用 | `Enter` | 提交/确认；`DeleteEntryDialog` 在焦点位于对话框内按钮时不重复拦截，让按钮原生响应 | 各对话框 |
| 会话对话框 | 颜色选择 | 8 列网格 roving tabindex；方向键移动、Home/End 首尾、Enter/Space 选中 | `SessionDialog.tsx` |
| 文件列表 | 逐字符输入（无 Ctrl/Meta/Alt、非输入法、非命名键） | type-to-select：1 秒内连续按键前缀匹配、NFC 折叠大小写、重复同一字母循环、空格仅续接 | `fileSelection.ts:120-149`、`FilerPanel`/`FtpPane` |
| 文件列表 | 点击 / `⌘`或`Ctrl`+点击 / `Shift`+点击 | 单选 / 切换单项 / 从锚点范围选择；macOS 的 Ctrl+点击保留给右键菜单 | `fileSelection.ts:27-40` |
| 路径输入框（Filer/FTP） | `Enter` / `Esc` | 载入路径 / 还原为当前路径 | `FilerPanel.tsx:1661-1664`、`FtpPane.tsx:693-695` |
| 新建条目输入框 | `Enter` / `Esc` | 提交新建 / 取消 | `FilerPanel.tsx:1713-1716` |
| Sender 输入框 | `Enter` / `Shift+Enter` / `Esc` | 发送 / 换行 / 取消编辑（输入法组合期间不触发发送） | `SenderPanel.tsx:738-746`、`817-822` |
| Sender 定时输入 | 数字框 | 仅数字输入，clamp 到 every 1–86400、times 0–100000 | `senderSchedule.ts` |
| 菜单/右键菜单 | 方向键 / Enter / Esc / 子菜单悬停或方向键 | 键盘导航、展开子菜单、选择或关闭 | `ContextMenu.tsx`、`menuPlacement.ts`、`submenuHover.ts` |
| 面板拖拽 | 指针移动超过 4px | 进入停靠拖动；边缘 25% 停靠预览；按住标签跨窗格拖动超过 4px 触发拆分/合并 | `PanelDocks.tsx`、`TabStrip.tsx` |

---

## 3. 对话框、提示与覆盖层

### 3.1 覆盖层总览

所有模态框都采用统一结构：全屏 `.dialog-backdrop` + 居中的 `.dialog`，内部为 `.dialog-header` / `.dialog-body` / `.dialog-footer`；确认类对话框带 `role="alertdialog"`，普通表单带 `role="dialog"` 与 `aria-modal`（`src/styles.css`、各对话框组件）。覆盖层分为三类：

| 组件 | 位置 | 触发方式 | 关键行为 |
| --- | --- | --- | --- |
| `SessionDialog` | `src/components/SessionDialog.tsx` | Session 菜单 / 空状态按钮 / 双击或编辑会话 / 保存标签页 | 懒加载（`src/App.tsx:58-62`），新建/编辑/保存标签页共用；表单类，点击遮罩闪烁提醒而不关闭；可拖动标题栏 |
| `FontSizeDialog`（界面显示“Display Settings”） | `src/components/FontSizeDialog.tsx` | View → Display Settings… | 字号/字体/光标/回滚/背景图/兼容模式；见 §4 |
| `ShortcutsDialog` | `src/components/ShortcutsDialog.tsx` | View → Keyboard Shortcuts… | 快捷键录制与冲突处理；见 §2.3 |
| `DeleteProfileDialog` | `src/components/DeleteProfileDialog.tsx` | Session 面板删除会话 | 列明将一并删除的该会话专属 Sender 命令数量；Enter 确认 / Esc 取消；portal 到 body |
| `GroupNameDialog` | `src/components/GroupNameDialog.tsx` | 新建分组 / 重命名分组 | 输入组名，空名拒绝，提交失败内联显示；Enter 提交（表单）、Esc 取消；portal |
| `DeleteEntryDialog` | `src/components/DeleteEntryDialog.tsx` | Filer/FTP 面板删除文件/文件夹 | 标题按单文件/文件夹/符号链接/批量计数区分；批量时最多列出 5 项，其余概括；Enter 确认 (不覆盖聚焦的按钮) / Esc 取消；portal |
| `AuthPromptDialog` | `src/components/AuthPromptDialog.tsx` | SSH 登录期间后端的 `onAuthPrompt` 事件 | 处理 keyboard-interactive 多轮提问（密码、二次验证码、PUSH 确认、菜单选择等）；排队依次显示（`authPrompts[0]`）；输入不保存 |
| `HostKeyDialog` | `src/components/HostKeyDialog.tsx` | SSH 主机密钥与已记录不一致 | 默认聚焦 Cancel；Esc 取消；Accept 写入 known_hosts 并重连；显示主机与端口、算法变化，并提示可对照的服务器公钥文件路径 `/etc/ssh/ssh_host_<type>_key.pub` |
| `ClipboardWriteDialog` | `src/components/ClipboardWriteDialog.tsx` | 程序通过 OSC 52 写剪贴板且模式为 `ask` | Enter 允许 / Esc 拒绝；可勾选“总是允许”（会话内生效并写 `programClipboard=allow`）；最多预览 6 行 × 120 列；显示字符数 |
| `PasteWarningDialog` | `src/components/PasteWarningDialog.tsx` | 多行 / 超 2048 字符 / 含危险控制字符的粘贴 | Enter 粘贴 / Esc 取消；可勾选“Don't warn me again”关闭 `pasteWarning`；展示粘贴前 6 行，多行时显示行数；见 §10.4 |
| `CloseSessionDialog` | `src/components/CloseSessionDialog.tsx` | 关闭连接中/已连接标签页（单个或批量，`requestCloseTabs`） | Enter 确认 / Esc 取消；最多列出 6 个标签名，其余“... and N more”；按 connecting/connected 组合给出不同后果说明 |
| `QuitConfirmDialog` | `src/components/QuitConfirmDialog.tsx` | 退出应用时存在 connecting/connected 标签且 `quitConfirm` 为开 | Enter 退出 / Esc 取消；最多列出 4 个会话与协议，其余“... and N more” |
| `SshConfigImportDialog` | `src/components/SshConfigImportDialog.tsx` | Session → Import OpenSSH Config… | 解析后的 Host 别名列表；已存在的别名默认不勾选（导入会重写其目标）；可选 SSH 分组；Esc 关闭 |
| `UpdateDialog` | `src/components/UpdateDialog.tsx` | 更新器状态非 idle | 各阶段 UI：checking / up-to-date / available / downloading(进度) / installing / error；下载与安装阶段不可通过背景点击关闭 |
| About（内联对话框） | `src/App.tsx:909-950` 附近 | Help → About | 应用版本、简介、仓库/本地化链接；点击遮罩关闭 |

非模态覆盖层：

- `ContextMenu`（`src/components/ContextMenu.tsx`）— 菜单栏下拉、标签页菜单、面板行/组/命令右键菜单、终端右键菜单、文件列表菜单、会话/命令更多菜单统一使用；支持勾选/单选框、图标、快捷键标签、子菜单、禁用、危险项，具备键盘导航与视口定位（`menuPlacement.ts`、`submenuHover.ts`）。
- `SearchOverlay`（`src/components/SearchOverlay.tsx`）— 浮动在活动窗格上的终端查找框，详见 §10.2。
- `PanelDropOverlay`（`src/components/PanelDocks.tsx`）— 拖动面板时显示停靠区域高亮和插入线。
- `ComboBox`（`src/components/ComboBox.tsx`）— 带搜索/过滤的下拉选择控件，用于字体与协议等选项。

### 3.2 键盘与焦点约定

- **捕获阶段监听**：几乎每个模态框都在 `window` 上以 capture 阶段监听 `keydown` 并 `stopPropagation()`，确保 Enter/Esc 先被对话框消费，不会触发全局快捷键或落到终端。`dialogAttention.ts` 的闪烁逻辑也用于提示被拒绝的背景点击。
- **默认焦点**：
  - 确认/破坏性对话框聚焦确认按钮（`CloseSessionDialog`、`DeleteProfileDialog`、`DeleteEntryDialog`、`QuitConfirmDialog`、`PasteWarningDialog`、`ClipboardWriteDialog`、`SessionDialog` 首个字段等）。
  - `HostKeyDialog` 反其道而行，默认聚焦 Cancel，接受新密钥需要刻意点击。
  - `AuthPromptDialog` 聚焦第一个输入框；`GroupNameDialog` 聚焦并全选名称框。
- **Enter / Esc**：
  - `ClipboardWriteDialog`、`PasteWarningDialog`、`CloseSessionDialog`、`DeleteProfileDialog`、`DeleteEntryDialog`（若焦点不在对话框内按钮上）、`QuitConfirmDialog`、`ShortcutsDialog`、`SearchOverlay` 等遵循 Enter 确认 / Esc 取消。
  - `DeleteEntryDialog` 特别判断：如果焦点已在对话框内的按钮上，让按钮原生处理 Enter，避免与聚焦的 Cancel 冲突。
  - `PasteWarningDialog` 的 “remember” 复选框状态通过 ref 读取，确保 Enter 按下瞬间的语义不因渲染延迟改变。
  - `SessionDialog` 是标准 `<form>`，Enter 提交；Esc 关闭（录制快捷键等模式除外）。
  - `FontSizeDialog` 在 window 上监听 Esc 关闭（非捕获阶段，见 `src/components/FontSizeDialog.tsx:150-158`），应用/取消/恢复默认在 footer。
- **背景点击**：
  - 确认类对话框点击背景等同取消（`onMouseDown={onCancel/onDeny}`）；`UpdateDialog` 仅非 downloading/installing 时可点背景关闭。
  - 表单类（`SessionDialog`、`ShortcutsDialog`、`SshConfigImportDialog`、`AuthPromptDialog`）不允许误触背景丢弃输入，调用 `requestDialogAttention` 给对话框加 `is-attention` 类触发一次闪烁动画；`animationend` 时通过 `endDialogAttention` 移除（`src/components/dialogAttention.ts`）。
- **Portal**：`DeleteProfileDialog`、`GroupNameDialog`、`DeleteEntryDialog` 使用 `createPortal(..., document.body)`，原因是面板位于带 `backdrop-filter` 的 dock 中，会形成 fixed 定位包含块，导致对话框被裁剪/偏移（源码注释明确说明）。
- **拖动**：仅 `SessionDialog` 使用 `useDialogDrag`（`src/components/useDialogDrag.ts`）通过标题栏 Pointer Events 拖动；用 transform 偏移，窗口或对话框自身 Resize 时重新 clamp 保证不离开视口；按钮/输入等交互元素不触发拖动。Pointer Events 而非 HTML5 DnD 是为避开 Tauri 在 Windows 上的拖放拦截。
- **关闭请求的互斥**：`App.tsx` 中 `openQuitPrompt` 会先清空 `closePrompt`，避免关闭标签确认框与退出确认框同时监听 Enter/Esc 竞争（`src/App.tsx:363-368`）。

### 3.3 连接/会话相关提示流

- **认证提示队列**：后端 `onAuthPrompt` 追加到 store 的 `authPrompts`，`AuthPromptDialog` 以 `key={authPrompt.id}` 为每个 prompt 重建组件，回答后 `clearAuthPrompt(id)` 弹出队首，下一轮继续；取消调用 `api.answerAuthPrompt(id, null)` 并释放等待中的连接，连接侧报告取消错误。
- **主机密钥变化**：`hostKeyPrompt` 保存 `sessionId`、带凭据的 `SessionProfile` 与 `HostKeyChange`；`acceptHostKey` 成功后重连，失败在对话框内显示错误。
- **粘贴确认**：`TerminalController.paste()` 判定需要确认后调用 `confirmPaste` → store `pastePrompt`；`App.tsx` 渲染 `PasteWarningDialog`。确认时先清空 prompt，再 `controller.writePaste(text)`，可顺带 `setPasteWarning(false)`，并把焦点还给终端；取消同样归还焦点（issue #73）。
- **OSC 52 剪贴板确认**：控制器回调 `onConfirmClipboardWrite` → store `clipboardPrompt`；允许时 `controller.allowProgramClipboard(text)` 写入本次内容并标记该会话后续免问，焦点归还终端。
- **关闭标签确认**：关闭请求汇总到 `closePrompt`（`requestCloseTabs`），`CloseSessionDialog` 确认后先把 `closePrompt` 置空，再逐个 `closeTab`，避免第二次 Enter 在异步关闭期间重复进入。
- **退出确认**：`onCloseRequested` 在 `quitConfirm && hasLiveSessions()` 时 `preventDefault` 并打开确认（否则直接关闭）；macOS 的 ⌘Q 走后端 `onQuitRequested`，无确认需求时直接 `exit(0)`，否则同样打开对话框。确认后 `exit(0)`。相关逻辑在 `src/App.tsx:340-397`。

---

## 4. 设置项、默认值与取值范围

所有前端偏好保存在 `localStorage`（`src/store.ts:174-198`），默认值加载与校验在同一文件完成；`AppSettings` 是设置导入/导出的结构（`src/store.ts:605-652`、`exportSettings` 约 `1752-1788`）。

### 4.1 Display Settings 对话框（`FontSizeDialog`）

| 设置 | 字段 | 默认值 | 范围/约束 | 存储键 | 说明 |
| --- | --- | --- | --- | --- | --- |
| 面板字号 | `panelFontSize` | 12 | 9–18（整数） | `edgeterm.panelFontSize` | 影响 Filer/Session/Sender 面板，写 CSS 变量 `--panel-font-size` |
| 面板字体 | `panelFontFamily` | 空（平台默认） | 任意已安装字体族或空 | `edgeterm.panelFontFamily` | 菜单、标签、面板、对话框；空值删除键 |
| 终端字号 | `bufferFontSize` | 14 | 8–32 | `edgeterm.bufferFontSize` | 终端输出与 gutter；`--buffer-font-size` |
| 终端字体 | `bufferFontFamily` | 空（平台默认等宽） | 任意字体族或空 | `edgeterm.bufferFontFamily` | 建议等宽；空值删除键 |
| 光标形状 | `cursorStyle` | `block` | `block` / `underline` / `bar` | `edgeterm.cursorStyle` | xterm `cursorStyle` |
| 光标闪烁 | `cursorBlink` | `true` | 布尔 | `edgeterm.cursorBlink` | 兼容模式下强制不闪 |
| 回滚行数 | `terminalScrollback` | 20000 | 0–1,000,000 | `edgeterm.terminalScrollback` | 每会话保留的历史行数 |
| 背景图片 | `terminalBackgroundImage` | 空 | 保存到配置目录的图片文件名；支持 png/jpg/jpeg/webp/gif/bmp | `edgeterm.terminalBackgroundImage` | 选择时由后端复制，空值删除键及旧副本 |
| 背景不透明度 | `terminalBackgroundOpacity` | 100（首次设置图片时自动降到 `first: 85`） | 0–100 | `edgeterm.terminalBackgroundOpacity` | 背景透明时由控制器在终端表面按透明度绘制主题底色 |
| 图片填充方式 | `terminalBackgroundFit` | `cover` | `cover`(Fill) / `contain`(Fit) / `repeat`(Tile) | `edgeterm.terminalBackgroundFit` | 作用于 `.app[data-background-fit]` |
| 兼容模式 | `compatibilityMode` | `false` | 布尔 | `edgeterm.compatibilityMode` | DOM 渲染器、关闭背景图/透明/闪烁/WebGL 与部分 CSS 效果；见 §10.1 |

对话框行为：输入即时受 min/max clamp；打开时用 canvas 探测已安装字体并列出候选，保存的字体名即使未安装也保留选项（`installedFonts`/`fontChoices`/`fontStack`，`src/fonts.ts`）；若选择新图片后又取消/清除，会删除临时保存的副本；`Reset Defaults` 恢复上述默认值（图片清空并在应用时处理旧副本），`Cancel` 丢弃未应用改动，`Apply` 交由 `App.tsx:899-935` 写回 store 并应用。背景图路径仅在配置目录中保存文件名，加载时通过后端读取字节并生成 Blob URL；文件丢失会自动清空设置（`src/App.tsx:247-274`）。

### 4.2 其余设置（菜单 / 面板持久化）

| 设置 | 字段 | 默认值 | 可选值/范围 | 存储键 | 入口 |
| --- | --- | --- | --- | --- | --- |
| 主题 | `theme` | `dark` | `dark`、`light`、`serialx-dark`、`serialx-light` | `edgeterm.theme` | View → Theme |
| 面板显示 | `panels` | `{sessions:true, filer:false, sender:false}` | 每项布尔 | `edgeterm.panels`（JSON） | View 菜单 / 面板标题；文件会话强制隐藏 Filer |
| 面板停靠 | `panelDocks` | `{left:["sessions"], right:["filer"], bottom:["sender"]}` | 每个面板恰在一个 dock | `edgeterm.panelDocks`（仅非默认时保存 JSON） | 拖动面板标题栏 |
| Gutter 模式 | `gutterMode` | `both` | `both` / `line` / `time` / `off` | `edgeterm.gutterMode` | View → Gutter |
| 命令补全/捕获 | `suggestionsEnabled` | `false` | 布尔 | `edgeterm.suggestions`（`on`/`off`；默认关闭时不建键） | Edit → Suggestions |
| 右键动作 | `rightClickAction` | Windows/Linux `copyPaste`；macOS 固定 `menu` | `menu` / `copyPaste`（macOS 不可改） | `edgeterm.rightClick` | Edit → Right Click |
| 是否警告多行粘贴 | `pasteWarning` | `true` | 布尔（只有显式 `off` 才关） | `edgeterm.pasteWarning` | Edit → Warn Before Multi-line Paste |
| 选中即复制 | `copyOnSelect` | Windows/Linux `true`；macOS `false` | 布尔 | `edgeterm.copyOnSelect` | Edit → Copy on Select |
| 程序可设剪贴板 | `programClipboard` | `ask` | `ask` / `allow` / `deny` | `edgeterm.programClipboard` | Edit → Programs Can Set Clipboard |
| 默认关闭确认 | `closeConfirmDefault` | `true` | 布尔（只影响新建/编辑会话的初始值） | `edgeterm.closeConfirmDefault` | SessionDialog 复选框联动写入 |
| 默认录制 | `recordDefault` | `false` | 布尔（只影响新建/编辑会话的初始值） | `edgeterm.recordDefault` | SessionDialog 复选框联动写入 |
| 退出前确认 | `quitConfirm` | `true` | 布尔 | `edgeterm.quitConfirm` | View 菜单 |
| 快捷键 | `shortcuts` | 平台默认表 | 仅保存与默认的差异 | `edgeterm.shortcuts`（JSON overrides；全默认时删键） | View → Keyboard Shortcuts… |
| 界面语言 | `uiLanguage` | 系统语言：`navigator.languages[0]` 以 `zh` 开头则 `zh-CN`，否则 `en` | `en` / `zh-CN` | `edgeterm.uiLanguage`（未显式选择时不建键） | View → Language |
| Sender 重复设置 | `every` / `times` | `{every:60, times:0}` | every 1–86400 秒，times 0–100000（0 表示直到手动停止） | `edgeterm.senderRepeat`（JSON） | Sender → Repeat / context menu |
| Sender 保存作用域记忆 | `senderSaveLevel` | `global` | `profile` / `group` / `kind` / `global` | `edgeterm.senderSaveLevel` | Sender 保存菜单记忆上次选择 |

补充说明：

- **面板停靠**：`panels` 与 `panelDocks` 分离——隐藏面板后重新显示会回到原 dock；默认布局不写存储，以便未来默认值变更能惠及未改动的用户（`src/store.ts:390-405`、`src/panelDock.ts`）。布局解析会丢弃未知名字、去重，并把缺失面板放回默认 dock。
- **Default 联动的历史设计**：`closeConfirmDefault` 与 `recordDefault` 会在 SessionDialog 中勾选/取消勾选的瞬间就持久化，即使最终取消对话框，下一次新建会话也沿用上次选择（`src/components/SessionDialog.tsx:486-508`）；每个已保存 profile 自身仍保存 `confirmClose`/`record` 覆盖值。
- **macOS 右键**：`loadRightClickAction()` 在 mac 上直接返回 `menu`，`setRightClickAction()` 也直接 return，导入的 `copyPaste` 同样不生效（`src/store.ts:305-334`、`1600-1610`）。
- **字体族校验**：`normalizeFontFamily` 去首尾空白并在空时 `removeItem`；字号使用 `normalizeFontSize`（非有限值回默认，clamp 范围），回滚数 `normalizeScrollback` 同样 clamp（`src/store.ts:415-518`）。
- **重置设置**：`resetSettings()` 恢复全部字段为默认，并移除全部 `edgeterm.*` 设置键（含 shortcuts、panels、docks、背景图），删除已保存的背景图副本，UI 语言恢复系统探测（`src/store.ts:1690-1750`）。
- **设置导入**：`applySettings(raw)` 逐字段解析，未知/畸形字段忽略，未提及字段保持当前值；通过调用各 setter 同时应用并持久化（`src/store.ts:1780-1870`）。
- **设置导出**：`exportSettings()` 返回 `AppSettings` 快照，`shortcuts` 以 overrides 形式导出，`uiLanguage` 读取当前语言；不含任何会话或凭据。

---

## 5. 主题与颜色体系

### 5.1 四套主题与 CSS 变量

主题通过根元素 `data-theme` 切换（`src/App.tsx:277-300`）：默认/dark 无属性或 `dark`，其余 `light`、`serialx-dark`、`serialx-light`。调色板定义在 `src/styles.css:7-324`：

| 变量（核心） | dark（`:root`） | light | serialx-dark | serialx-light |
| --- | --- | --- | --- | --- |
| `--bg-app` | `#181818` | `#f8f8f8` | `#0f1116` | `#f4f4f2` |
| `--bg-panel` | `#181818` | `#f8f8f8` | `#0e1015` | `#fbfbf9` |
| `--bg-panel-alt` | `#1f1f1f` | `#ffffff` | `#13161c` | `#f7f7f5` |
| `--bg-terminal` | `#1f1f1f` | `#ffffff` | `#0b0d11` | `#ffffff` |
| `--bg-field` | `#313131` | `#ffffff` | `#13161c` | `#ffffff` |
| `--bg-active` | `#04395e` | `#e8e8e8` | `#34365e` | `#e7e7e2` |
| `--bg-hover` | `#2a2d2e` | `#f2f2f2` | `#181b23` | `#f0f0ec` |
| `--border` / `--border-strong` | `#2b2b2b` / `#3c3c3c` | `#e5e5e5` / `#cecece` | `#1f232c` / `#252a34` | `#e4e4e0` / `#dededa` |
| `--fg` / `--fg-dim` / `--fg-faint` | `#cccccc` / `#9d9d9d` / `#6e7681` | `#3b3b3b` / `#616161` / `#868686` | `#b2b8c4` / `#767d8c` / `#555c6a` | `#3b3b42` / `#86868f` / `#acacb4` |
| `--accent` / `--accent-bright` / `--accent-soft` | `#0078d4` / `#75beff` / `#04395e` | `#005fb8` / 同 accent / `#bed6ed` | `#8b87ff` / `#a3a0ff` / `#34365e` | `#5b57d8` / 同 accent / `#c4c2f2` |
| `--panel-session` / `--panel-sender` / `--panel-filer` | `#6ea8fe` / `#ff9f66` / `#59d6b2` | `#2563eb` / `#c2410c` / `#087f6b` | `#62b0f5` / `#f2b45c` / `#4fc9dc` | `#2f7fd4` / `#b2740b` / `#0f8593` |
| `--green` / `--yellow` / `--red` | `#89d185` / `#cca700` / `#f85149` | `#107c10` / `#bf8803` / `#cd3131` | `#4fc38a` / `#e0b070` / `#ef8a83` | `#2f8a5b` / `#a8730f` / `#cb4b40` |
| 菜单 `--bg-menu` / `--bg-menu-glass` / `--border-menu` | `#202020` / `rgba(32,32,32,.86)` / `#3f3f3f` | `#ffffff` / `rgba(255,255,255,.86)` / `#d6d6d6` | `#171b22` / `rgba(23,27,34,.86)` / `#2b313c` | `#ffffff` / `rgba(255,255,255,.86)` / `#dededa` |
| 目录/符号链接标签 `--dir-label` / `--symlink-label` | `#9cdcfe` / `#c586c0` | `#26569e` / `#652d90` | `#62b0f5` / `#b98af5` | `#2f7fd4` / `#8a3ee0` |
| Gutter `--gutter-border` / time / line | `#2b2b2b` / `#5a5d63` / `#6e7681` | `#e5e5e5` / `#a3a8ae` / `#6e7681` | `#1f232c` / `#555c6a` / `#767d8c` | `#e4e4e0` / `#acacb4` / `#86868f` |

另有全主题共享的尺寸、字体回退、标签色 `--tag-red` 等 8 色、通知条 `--notice-info/–success/–error`、阴影 `--shadow-menu/pop/notice/dialog`、滚动条与分隔线等。两套 serialX 主题直接移植自 serialX 工作台：Ink（深色）与 Paper（浅色），强调色为薰衣草紫；其阴影/度量/字体仍沿用 `:root`（`src/styles.css:171-242`）。`color-scheme` 随主题切换，使原生控件跟随明暗。

### 5.2 xterm 终端调色板与查找高亮

`XTERM_THEMES`（`src/terminal.ts:211-313`）为四套主题各定义完整 `ITheme`：

- **dark**：背景 `#1f1f1f`、前景 `#cccccc`、光标 `#aeafad`、选中 `#264f78`（失焦 `#22374c`）；ANSI 16 色（红 `#cd3131`、绿 `#0dbc79`、黄 `#e5e510`、蓝 `#2472c8`、品红 `#bc3fbc`、青 `#11a8cd` 等）。
- **light**：背景 `#ffffff`、前景 `#3b3b3b`、光标/强调 `#005fb8`、选中 `#add6ff`（失焦 `#e5ebf1`）；ANSI 按 VS Code Light 调校（蓝 `#0451a5` 等）。
- **serialx-dark**：背景 `#0b0d11`、前景 `#b2b8c4`、光标 `#8b87ff`、选中 `#34365e`；红/绿/黄对应工作台 danger/success/warning。
- **serialx-light**：背景 `#ffffff`、前景 `#3b3b42`、光标 `#5b57d8`、选中 `#c4c2f2`；亮色 8 色为普通色略微提亮而非更浅以保对比度。

查找高亮 `FIND_COLORS`（`src/terminal.ts:332-358`）：dark `{match:#623315, activeMatch:#9e6a03, scope:#2b2d30}`；light `{match:#f5d3b0, activeMatch:#a8ac94, scope:#e9e9e9}`；serialx-dark 沿用 dark 的匹配色但 `scope:#1b1e25`；serialx-light 同 light。overview ruler 边框强制透明，滚动条由 CSS 自行控制；`minimumContrastRatio: 4.5` 由 xterm 自动修正低对比前景。

背景透明机制：`themeFor(theme, opacity)` 在 `opacity < 100` 时把 xterm 背景 alpha 置 0，`surfaceFor()` 生成带 alpha 的主题底色；控制器将其绘制在宿主/ gutter 的 CSS surface 上，从而透出缩放/平铺的背景图。无背景图或兼容模式下不透明（`src/terminal.ts:360-395`、`1900-1930`）。

### 5.3 语义着色与状态色

- **WindTerm 风格语义引擎**（`src/semanticColors.ts`、`src/semanticPaint.ts`）：为未自行设置 ANSI 颜色的输出按正则识别路径、字符串、数字、选项、提示符、IP 地址、日志级别等并着色；每个主题拥有独立调色板（`DARK_SEMANTICS`/`LIGHT_SEMANTICS`，serialX 复用同一组色相）。支持 `SemanticRange` 前景色、下划线（链接）与 `background`（serialX 的 HTTP 方法 pill 底），以及整行 `band`（header/error/warn/added/removed 背景带，与终端底色按 alpha 混合）。绘制直接写入 xterm buffer 单元格（`semanticPaint.ts` `paintForeground`/`paintBackground`），因此颜色能随滚动、裁剪和重排保留；只在普通缓冲区（非 alternate screen）施加整行 band；光标行仅在能识别 shell 提示符前缀时着色，其余光标行保持原样；逻辑行超过 4000 字符直接跳过以防正则爆炸；每行最多处理前 240 个 range（源码常量限制）。主题切换或 resize 触发全量重着色（`recolorAll`）。
- **serialX 语义引擎**（`src/serialxHighlight.ts`）：移植自 serialX 的 `highlight.rs`（tailspin 风格），按有序模式逐个认领字符，能够给复合 token 的不同片段（IPv4 的段、数值与单位、文件模式串的位）分别着色；权重/斜体无法在 xterm decoration 中体现，只保留颜色、下划线和 pill 底；不产生整行 severity band。用于 `serialx-dark` / `serialx-light` 两套主题。
- **标签色与面板色**：Sender 命令标签有 8 种主题 token（red/orange/yellow/green/teal/blue/purple/pink，`src/senderColors.ts`），每套主题在 `styles.css` 定义 `--tag-*`；会话颜色由 `colorForSession(profileId/name)` 生成稳定色，标签页上以 `--session-color` 圆点显示；面板标题图标分别用 `--panel-session/sender/filer`。
- **状态通知色**：`--notice-info/–success/–error` 用于终端内传输提示（`.transfer-notice`）和全局通知；会话状态（connecting/connected/closed/error）通过标签/标题提示与文本体现。
- **Gutter 颜色**：时间用 `--gutter-time-fg`，行号用 `--gutter-line-fg`，分隔线用 `--gutter-border`；当前光标行有 `.is-cursor` 样式。

---

## 6. 标签页、窗格与活动状态

### 6.1 工作区与窗格

- **布局树**：终端区域由 `layout`（二叉树，叶子为 pane id）划分为若干窗格，`layoutRects` 按比例计算每个 pane 和 splitter 的矩形（`src/layout.ts`、`src/components/Workspace.tsx`）。每个窗格顶部有 `TabStrip`，下方 `.pane-stack` 是会话槽位；拖动 splitter 时最小窗格 120px（`MIN_PANE_PX`）。
- **扁平会话层**：会话并不渲染在所属窗格 DOM 内，而是以扁平列表按 `id` 绝对定位覆盖到对应窗格矩形上（`Workspace.tsx` 顶部注释）。移动标签页只改定位样式，不重新挂载终端或 FtpPane，因此 **scrollback、终端状态、FtpPane 当前目录与进行中的传输全部保留**。`TerminalPane.tsx` 中 `SessionPane` 根据 `isFileSession(kind)` 选择 `FtpPane` 或 `TerminalHost`（tmux 集成时另挂 `TmuxWorkspace`）。
- **窗格聚焦**：点击或键盘聚焦任意窗格（捕获阶段 `onMouseDownCapture`/`onFocusCapture`）即把该会话设为 `activeId`，菜单、Filer（`revealCwd`）和 Sender 目标随之切换；活动窗格加 `is-focused` 类，活动标签加 `is-active`；键盘输入只发送给活动窗格的当前标签（`focused` 属性）。
- **空工作区**：无标签时显示应用图标、应用名与“新建会话”提示，按钮文字带当前新建快捷键（`src/components/Workspace.tsx:100-130`）。
- **窗格收拢**（`settlePane`，`src/store.ts:965-1000`）：标签离开后窗格优先切到剩余最后一个标签；空窗格若不止一个则从布局树移除，若它原本聚焦则把焦点交给相邻窗格（`adjacentPane(..., -1)`）；唯一窗格保留为空。

### 6.2 标签页行为

| 行为 | 说明 | 源码 |
| --- | --- | --- |
| 编号 `number` | 打开时取“当前所有标签未占用的最小正整数”，终身固定；重排/关闭/其他标签变化不会重编号；⌘1–⌘9 / Alt+1–9 按此编号跳转 | `addTab`, `src/store.ts:1160-1195` |
| 序号 `ordinal` | 同一会话（`profileId ?? name`）的多个标签按最小未占用序号分配，0 不显示，≥1 显示为 `name (1)`、`name (2)`；同样终身固定 | `sessionKey`, `tabTitle`, `src/store.ts:100-115` |
| 标题提示 | `title` 显示 `protocol · address · message/state/activity`（如 `command running`、`AI finished — select to view`）；活动状态见 §6.3 | `src/components/TabStrip.tsx:540-555` |
| 切换 | 点击标签 `onMouseDown` 激活；点击窗格空白只聚焦该窗格；快捷键切换相邻标签/指定编号；标签栏自动滚动保持活动标签可见 | `TabStrip.tsx`、`src/App.tsx` |
| 关闭 | 标签 ✕ 与菜单/快捷键都走 `requestCloseTabs`；若存在打开的选项卡则确认，否则直接 `closeTab`；批量关闭只弹一次确认；`confirmClose === false` 的标签立即关闭，其余 live 标签（connecting/connected）进入确认；已 closed/error 的标签直接关闭不询问 | `src/store.ts:1205-1280` |
| 拖动排序 | 同一标签栏内 4px 阈值的 Pointer Events 拖动；实时按标签中点重排，`is-dragging` 标签用 transform 跟随指针；靠近两端 32px 时自动滚动（每帧 6px） | `TabStrip.tsx:20-45,340-530` |
| 跨窗格拖动 | 拖到其他标签栏按插入位置落位（显示 `.tab-drop-marker`）；拖到其他窗格中心则加入该窗格；拖到窗格边缘 25% 区域内则按左/右/上/下分割该窗格；拖动期间显示标签 ghost；跨窗格时数据只在释放时提交，避免目标窗格中途折叠 | `TabStrip.tsx`、`dropTargetAt` |
| 标签右键菜单 | Save Session…（保存该标签 profile，不重连，连接中禁用）、Close、Close Others、Close to the Left、Close to the Right、Close All、Duplicate Tab、Split Right、Split Down | `TabStrip.tsx:225-270` |
| 溢出操作 | 标签过多时出现左/右滚动按钮（逐标签滚动）和“All sessions”下拉列表（显示编号、标题与活动状态，radio 勾选当前标签） | `TabStrip.tsx` |
| 重复标签 | `duplicateTab` 在原标签所在窗格打开同一 profile 的新标签；已连接的 SSH/SFTP 复用原 SSH 传输（`reuseSessionId`），不重新登录 | `src/actions.ts:270-290` |
| 拆分 | `splitSession` 在指定方向新建窗格并打开该 profile 的新会话（带凭据不会再次索要密码）；tmux 集成激活时改为向后端发送 tmux split | `src/actions.ts:294-316` |
| 分离/重连 | `disconnectSession` 调用后端 close 并保留标签、终端与 scrollback，写入 `[session closed] Press Enter to reconnect.`；`reconnectSession` 复用原终端重新连接；空标签按 Enter 立即重连（按住不重复）；`toggleSessionConnection` 供 Session 面板电源按钮单键切换；聚焦回到终端 | `src/actions.ts:318-400`, `src/terminal.ts:898-945` |
| 标签状态 | `connecting` / `connected` / `closed` / `error`；`applyState` 更新并保留 `message`；optimistic tab 在 `openSession` 前先创建，失败时写入终端错误文本并保留标签以便重试 | `src/store.ts:1419-1438`, `src/actions.ts` |
| 重连/关闭提示 | 会话主动断开时终端写入本地化黄色关闭通知；连接失败写入红色 `[connection failed: ...] Press Enter to retry.`；`setLocked` 时禁用输入、隐藏光标并终止进行中的传输 | `src/actions.ts`, `src/terminal.ts:1485-1520` |

### 6.3 活动状态（命令 / AI 回合）

- 每个标签有 `commandActivity: "idle" | "running" | "complete"` 和 `activityKind: "command" | "ai"`（`src/store.ts:70-90`）。
- 终端控制器通过解析 OSC 133/7/9/1337 与提示符文本识别命令开始/结束并向 store 回报 `markCommandStarted` / `markCommandCompleted`；`isAiSessionCommand`（`src/aiTools.ts`）判断当前命令是否为 agentic CLI（Claude Code、Codex 等），若是则标记为 `ai`，且用 2 秒静默（`AI_QUIET_MS`）判定一轮答复结束，而不是 shell 提示符。命令等待/提示符识别逻辑在 `src/terminal.ts` 与 `src/terminalPrompt.ts`。
- 状态显示：
  - `running`：标签带 `is-command-running` 类，显示 6 个粒子动效（`COMMAND_PARTICLES`），tooltip 为 `command running` 或 `AI running`。
  - `complete`：若该标签当前不是活动标签，记为未读 `complete`，tooltip 为 `{activity} — select to view`；选中该标签时 `acknowledgeTab` 将其清零为 `idle`（`src/store.ts:915-926`）。
  - 完成通知也出现在标签栏“All sessions”列表中，格式 `{number}. {title} · {activity}`。
- 活动状态仅用于终端类会话；文件会话（FTP/SFTP）不参与命令活动。

---

## 7. 会话类型与 SessionDialog

### 7.1 六种会话类型

`SessionKind = "local" | "ssh" | "telnet" | "ftp" | "sftp" | "serial"`（`src/types.ts`）。`isFileSession` 将 `ftp`/`sftp` 归为非交互终端（打开双栏文件管理器、不参与 Sender/查找/终端管线），`isSshTransport` 将 `ssh`/`sftp` 归为可走 SSH 传输（支持跳板机与 legacyCompat）。

SessionDialog 协议选择器不是六张卡，而是四张合并卡（`PROTOCOL_OPTIONS`，`src/components/SessionDialog.tsx:80-106`）：

| 卡片标签 | 卡片提示 | 包含 kind | 卡片内再切换 |
| --- | --- | --- | --- |
| SSH / Telnet | Remote shell | `ssh`（默认）、`telnet` | SSH / Telnet 按钮，切换时若端口仍为旧默认则换成新默认 |
| (S)FTP | File transfer | `sftp`（默认）、`ftp` | SFTP (over SSH) / FTP 按钮，同样换默认端口 |
| Shell | Local shell | `local` | 无 |
| Serial | Device port | `serial` | 无 |

默认值（`BLANK`，`src/components/SessionDialog.tsx:48-64`）：`kind:"ssh"`、`port:22`、`auth:"password"`、`baudRate:115200`、`dataBits:8`、`stopBits:1`、`parity:"none"`、`flowControl:"none"`。各类型默认端口：SSH/SFTP 22、FTP 21、Telnet 23。`name` 为空时回退为 `host` / `portName` / `"shell"`（`defaultName()`）。

各类型表单字段：

| 类型 | 字段 | 说明 |
| --- | --- | --- |
| 公共 | 名称 `name`、颜色 `color`（16 色轮盘，`SESSION_COLORS`，新建随机选色，8 列网格，方向键切换）、分组 `groupId`（仅属于同 kind 的嵌套分组，`flattenGroups`；FTP/SFTP 与 SSH/Telnet 共组时组按规范 kind 过滤） | 会话面板分组与标签圆点颜色 |
| local | Shell（占位 `%COMSPEC%` Windows / `$SHELL` 其他）、Directory（占位 Home directory）、Encoding、Locale、Backspace、Recording | 终端文本字段见下；Shell/目录为空交给后端默认 |
| ssh | Host、Port 1–65535、Username、Authentication（password/publicKey/agent）、Password（占位 “Ask on connect”，留空每次连接询问，不保存）、Private key（占位 `~/.ssh/id_ed25519`）、Passphrase（password 类型）、Jump host（ProxyJump 下拉）、Legacy device compatibility、Connect SFTP automatically、Encoding、Locale、Backspace、Recording | 自动 SFTP 默认开（`autoSftp !== false`）；legacyCompat 勾选会同时关闭 autoSftp |
| telnet | Host、Port 默认 23、Username（Optional）、Password（Optional）、Encoding、Backspace、Recording | 无认证方式/密钥/跳板机；用户名与密码仅在连接后一分钟内设备打印 `Username:`/`login:`/`Password:` 提示时自动输入一次，留空自行输入。端口 23 启用常规 telnet 协商，其他端口保持明文直到服务端协商（可测 HTTP/SMTP 等文本服务）；表单提示明文风险 |
| sftp | Host、Port 默认 22、Username（占位 user）、Authentication（同 SSH 三选一，含密码/密钥/口令）、Jump host、Legacy device compatibility、Connect SFTP automatically | 与 SSH 共享 SSH 传输认证字段；走双栏文件管理器 |
| ftp | Host、Port 默认 21、Username（占位 anonymous）、Password（占位 Optional for anonymous FTP） | 标准被动模式明文 FTP，显示明文警告；双栏文件管理器 |
| serial | Port（下拉列出 `listSerialPorts`，可刷新，显示设备描述）、Baud rate（可输入或从常用列表选择：1200…4,000,000，仅数字）、Data bits（5/6/7/8）、Stop bits（1/2）、Parity（none/odd/even）、Flow control（none/software XON-XOFF/hardware RTS-CTS）、Encoding、Backspace、Recording | 小节标题显示 `8-N-1 · ...` 摘要；串口字段校验见下 |

**终端文本字段**（`renderTextFields(withLocale)`，`src/components/SessionDialog.tsx:378-447`）：

- **Encoding**：`TERMINAL_ENCODINGS` 列表（`src/encodings.ts`）：UTF-8（默认）、gb18030、gbk、big5、shift_jis、euc-jp、euc-kr、windows-1252、windows-1251、koi8-r；若 profile 携带列表外标签也会附加显示。保存时 `encodingLabel()` 归一化为小写，UTF-8 存为 `null`。
- **Backspace sends**：`^? (DEL, 0x7f)`（默认，存 `null`）或 `^H (BS, 0x08)`（存 `"controlH"`）。
- **Locale**（仅 local 与 ssh，`withLocale=true`）：输入框带 datalist 建议 `en_US.UTF-8`、`C.UTF-8`、`zh_CN.UTF-8`，占位 “Automatic”；正则 `LOCALE_NAME = /^[A-Za-z0-9_.@-]{1,64}$/`；说明文字：SSH 通过 `LANG` 请求（服务器 `AcceptEnv LANG` 时可生效），本地 shell 将 LANG 设为该值，空值继承环境/服务器默认。

**认证字段**（SSH/SFTP 共享，`renderServerAuthFields`，`src/components/SessionDialog.tsx:658-760`）：

- `password`：Password 输入框；已有会话（`initial?.id` 存在）占位为空（保存的密码不会回显到对话框，空字段可能表示保留后端已存密码），新建会话占位 “Ask on connect”（留空则每次连接询问）。
- `publicKey`：Private key 路径 + Passphrase（密码类型）。
- `agent`：无需额外字段。

**跳板机与兼容性**：

- **Jump host**：下拉列出可作为跳板的其他已保存 SSH/SFTP 会话，格式 `name — user@host:port`；排除自身及会形成环（其 jump 链最终回到当前 profile）的选择，与后端 `Store::save` 环检测一致（`jumpHostChoices`，`src/components/SessionDialog.tsx:130-168`）；若已选跳板被删除或成环，保留 `(deleted session)` 字样选项并提示，保存时丢弃无效 ID。
- **Legacy compatibility**：仅 `isSshTransport`；勾选时置 `legacyCompat:true` 并自动 `autoSftp:false`；开关用于 SSH 握手（SHA-1 kex、CBC、ssh-rsa、非标准 RFC 4251 host key）并显示警告说明；关闭时保留 autoSftp 当前值。
- **autoSftp**：仅 `ssh` 显示；默认开（`profile.autoSftp !== false`）；控制该 SSH 会话是否在 Filer 提供远端文件浏览；当 legacyCompat 开且 autoSftp 关时额外提示可手动重新勾选。

**保存与连接流程**：

- `normalized()`（`src/components/SessionDialog.tsx:303-356`）在提交前清理：Telnet 强制 `auth:null`、清空私钥/口令；非 SSH 传输清除 `jumpProfileId`；非文件会话才保留 encoding/backspace/locale/record/recordDir；`legacyCompat` 仅 SSH 传输；`autoSftp` 仅 ssh；默认端口/名称规则。
- `validateProfile()`（`src/components/SessionDialog.tsx:170-187`）：校验 Locale 正则；serial 的 `baudRate` 必须为 1–4294967295 的整数（错误信息本地化）。
- **Save**：有 `saveSessionId` 时调用 `saveTabProfile(id, candidate)` — 只更新 profile 与标签名称/颜色/分组，不重连、不改当前活动连接的协议地址（下次重连生效），按钮显示 “Saving…”；否则 `upsertProfile(candidate)` 保存后关闭。
- **Connect**（仅新建/打开模式，已有 `saveSessionId` 时隐藏）：先 `upsertProfile`（凭证写入系统安全库），再 `openSession({...saved, password, passphrase})`；若 `openSession` 返回 null（失败）则从 store 找出该次新建且处于 error 状态的 tab，将其 `message` 显示在对话框 `.dialog-error` 中，对话框保持打开以修改；成功则关闭。
- **复选框即时写默认值**：`confirmClose` 默认取 `closeConfirmDefault`，`record` 默认取 `recordDefault`（文件会话强制 false 且隐藏）；勾选变化立即调用 store `setCloseConfirmDefault` / `setRecordDefault` 持久化，即使取消对话框也影响下一次新建（`src/components/SessionDialog.tsx:486-508`）。
- **录制字段**：仅非文件会话；勾选后显示 Folder 输入框、浏览按钮（原生目录选择器，默认路径为 profile 目录或后端 `defaultRecordingDir()`）与提示 `${name}_<date>_<time>.log`，说明每连接新起一个文件，内容为终端收到的原始输出（含转义序列，可 `cat` 回放），仅远端回显的输入才会记录，不回显的密码不落盘。实际录制由后端 `session/recording.rs` 执行。
- **默认记录目录**：打开对话框时调用 `api.defaultRecordingDir()` 获取并作为占位提示（`src/components/SessionDialog.tsx:283-290`）。
- **可拖动**：使用 `useDialogDrag`，标题栏可拖；表单类背景点击只闪烁（`requestDialogAttention`/`endDialogAttention`）；提交中 `busy` 禁用 Save/Connect 并显示进度文案；错误显示在 `.dialog-error[role=alert]`。
- **会话树入口集成**：从 Session 面板分组/会话菜单新建时会传入 `initialGroup`（文件类分组规范 kind 为 `ftp`，新建默认选 `sftp`）；编辑已有 profile 传入 `initial`，保留其 id、凭据不回显，复选框回退使用 profile 自身值；文件会话组新建/编辑走相同表单但切换为双栏 FTP 面板。

### 7.2 Session 面板

`SessionPanel`（`src/components/panels/SessionPanel.tsx:115`）是左侧默认停靠面板，承载会话树、内建 Local Shell 与全部 profile/组管理菜单。

- **内建配置**：`LOCAL_SHELL_PROFILE = { id: "", name: "Local Shell", kind: "local", color: "#3fb950" }`（`:37-42`）。它不写入后端 profile 列表；显示名经 `t(profile.name)` 本地化；右键只有 “Connect”，没有 Edit/Move/Delete。
- **面板头**（`.panel-header`）：标题 “Session” 带 `server` 图标；右侧两个动作：
  - 电源按钮（`.panel-power`）：作用于当前活动标签，`connected` 时高亮；`toggleSessionConnection(activeTab.info.id)`。`POWER_TITLES` 按 `SessionState` 给出 Disconnect / Reconnect / Connecting… 文案；无活动标签或 `connecting` 时禁用。
  - 新建按钮：调用 `onNewSession()` 打开 SessionDialog（无分组）。
- **过滤框**：`Filter sessions` 输入；`filtering = filter.trim().length > 0`；过滤时忽略所有折叠状态、隐藏空分组，且重算每节/每组命中数；无结果时显示 `No sessions match “{filter}”.`。
- **分区（`SESSION_SECTIONS`，`src/sessionGroups.ts`）**：`SSH & Telnet`（kind 含 ssh/telnet，组共享类别 `ssh`）、`SFTP & FTP`（sftp/ftp，共享类别 `ftp`）、`Shell`（local）、`Serial`（serial）。`KIND_LABELS` 提供单 kind 名称（Sender 作用域等处使用）。
- **树形状态**：`open` 以 `kind:<kind>` 和 `group:<id>` 键记录显式开合；标题默认展开、分组默认折叠；`profiles` 以 `effectiveGroupId` 归位；每级先显示子分组（A→Z），再显示直接属于该层的 profile（A→Z）。分组行显示展开箭头、文件夹图标、名称与递归成员数 `row-meta`；`title` 给出位置面包屑 `{location} · right-click for options`。
- **Profile 行**：颜色圆点（`profile.color ?? colorForSession(id || name)`）、名称、Telnet 徽标 `telnet`（SSH/Telnet 共节时仅标识 Telnet）、hover 显示的 Edit/Delete 按钮；双击 `openSession(profile)` 连接；`title` 为 `describeProfile`（协议、地址、跳板等摘要，可能是多行）。
  - **profile 菜单**：`Connect`、`Edit…`、`Duplicate`（后端 `duplicateProfile` 复制后立刻打开编辑器，便于修改 host/name）、`Move to Group` 子菜单（`{section} (no group)` 单选 + 所有可用分组分层缩进 + radio 勾选；无分组时显示禁用的 “No groups yet”）、`Delete…`（danger）。
  - **删除确认**：`askDeleteProfile` 先 `api.listSenderCommands()` 统计 `scope.type === "profile" && scope.id === profile.id` 的命令数，再打开 `DeleteProfileDialog`；确认后 `removeProfile(id)`。若删除失败 `console.error` 报告。删除 profile 会同时删除其专属 Sender 命令（由后端执行，对话框文案告知数量）。
- **分组行**：左侧点击切换折叠；右键菜单：`New Session…`（带 `initialGroup` 打开会话对话框）、`New Subgroup…`、`Rename Group…`、`Delete Group…`（danger）。
  - **删除分组确认**：递归统计子树内 profile 数，以及作用域落在该子树分组或子树 profile 上的 Sender 命令数；无内容时说明 “It contains no sessions.”，否则拼接 “Its subgroups, {N sessions} and {M Sender commands} will be deleted with it. This cannot be undone.” 经原生 `ask` warning 确认后 `removeGroup`；失败亦记录 `Failed to delete group`。
  - **GroupNameDialog**：新建/重命名共用；显示 `describeLocation`（如所属 kind/父组路径）。创建成功后自动展开新组的祖先节点（`kind:<kind>` 与 `group:<parentId>`），使新组立即可见。
- **Kind 标题行**：点击折叠/展开；右键菜单 `New Group…`；SSH 标题额外有 `Import OpenSSH Config…`（调用 `dataTransfer.importSshConfig()`）。
- **空状态/事件**：没有搜索匹配时 `.panel-empty`；删除/移动/复制失败通过 `report()` 写 console，不阻塞 UI。`Duplicate` 后直接打开编辑器；移动 profile 经 `moveProfileToGroup` 持久化和刷新。

---

## 8. Filer 文件面板

### 8.1 数据源判定与面板结构

`FilerPanel`（`src/components/panels/FilerPanel.tsx:137`）是右侧默认停靠面板，同时服务本地文件管理与活动 SSH 会话的远端 SFTP 浏览。

- **远程源条件**：仅当活动标签满足 `kind === "ssh" && tab.info.supportsRemoteFiles` 才视为 SSH 文件源；其中只有 `state === "connected"` 才进入 `remote` 数据源。若 `supportsRemoteFiles` 为真但未连接，则进入 `offline` 状态并显示连接中/断开原因，**绝不回退到本地目录**（避免误以为在远端操作而实际改本地文件）。其他会话（local/telnet/serial/ftp/sftp）统一使用本地源 `LOCAL_SOURCE = ""`。FTP/SFTP 文件会话本身自带 `FtpPane`，所以活跃标签为文件会话时整个 Filer 面板被 App 强制隐藏。
- **状态缓存**：模块级 `lastPaths`（`Map<source, path>`）记忆每个数据源上次目录，并在会话关闭时清理；模块级 `lastSort` 记忆排序；`filerTarget.token` 是一次性 reveal 目标（由 `revealCwdInFiler` 设置），消费后清空。
- **面板头**：标题为 `tab.info.protocol`（remote/offline 时，如 “SSH”）或 `local`；旁边徽标/状态提示；工具栏按钮：New file、New folder、Upload 下拉（Upload files… / Upload folder…）、Download selection、Refresh、Sort 菜单、Delete；按钮按状态禁用（offline、busy、无选区等）。
- **路径栏**：Parent（上级）、Terminal folder（打开终端当前工作目录；带快捷键提示，调用 `revealCwdInFiler`）、路径输入框。路径框 `Enter` 调 `load(draft)`、`Esc` 恢复当前 `path`；输入同步到 draft。
- **列表列**：Name、Size（仅当面板 `clientWidth >= SIZE_COLUMN_MIN_WIDTH = 300` 时显示，ResizeObserver 动态切换）、Modified。表头点击按字段切换排序；`fileSort.ts` 实现：文件夹优先、名称/大小/修改时间比较，缺失 metadata 排后，名称使用 `Intl.Collator` 数字/大小写不敏感排序。当前排序箭头与 `lastSort` 持久到面板重开。
- **行渲染**：`FileIcon`（`src/components/FileIcon.tsx` + `fileIcons.ts`，基于 material-icon-theme JSON，按精确文件名 → 最长扩展 → 文件夹名匹配，排除 `-open` 变体，生成并缓存 blob URL）；`title` tooltip 含类型、大小、权限 mode、owner:group。

### 8.2 选择、键盘与上下文菜单

- 选择模型在 `src/fileSelection.ts`：`FileSelection{paths, anchor}`；`clickMode(event, IS_MAC)` 决定 `replace/toggle/range`（普通左键单选、macOS ⌘ / 其他平台 Ctrl 切换、Shift 范围、非主键与 macOS Ctrl+点击返回 null 留给右键菜单）。
- 右键点击某项：`selectForMenu` 保证若该项在选区内则保留整个选区，否则只选该项；点击空白处取消选择并弹出空白区菜单。
- `onListKeyDown` 使用 `typeToSelect`：输入可打印字符在 1 秒（`TYPE_SELECT_RESET_MS`）内累积前缀，选择首个前缀匹配项（NFC + 小写折叠）；重复同一字符在无多字符匹配时循环到下一个同首字母项；空格仅在续接已有键入时计入；带修饰键或命名键不拦截。
- **列表/空白菜单**（`ContextMenu`）：
  - 空白区：`Sort by` 子菜单（Name/Size/Modified）、`New File…`、`New Folder…`、`Upload Files…`、`Upload Folder…`、`Copy Folder Path`、`Refresh`。
  - 单项（文件）：`Open`、`Open With` 子菜单（最近使用应用最多 6 个，持久于 localStorage `edgeterm.filerOpenWith`；Windows 用 `api.openWithDialog` 选择程序，macOS 列出 `/Applications` 下 `.app`，Linux 列出 `/usr/bin`；子菜单末项 `Other…` / `Open With…`）、`Download…`、`Copy Path`、`Copy Name`、`Delete…`；目录少一部分操作。
  - 多选：`Download N Items…`、`Copy Paths`、`Copy Names`、`Delete N Items…`。
- **新建文件/文件夹**：点击后在列表顶部插入 `.filer-new-entry` 行内输入框（`creating`）；Enter 提交、Esc 取消、失焦也尝试提交。`isValidNewName` 拒绝空名、`.`、`..`、包含 `/` 或 `\`，并检查与当前列表重名。远端调用 `api.sftpMkdir` / `api.sftpCreateFile`，本地调用 `api.localMkdir` / `api.localCreateFile`，成功后 `load()` 刷新；失败设置错误并在 footer/行内提示。Filer 侧栏不提供重命名操作（重命名仅在双栏 `FtpPane` 中提供）。

### 8.3 打开、下载与上传

- **打开**：双击目录进入并加载；双击文件走 `openEntry`。本地文件先调用 `api.openLocalPath(path, app?)`；远程文件先解析本地可打开副本：
  - `localCopyOf(entry)`：本地返回原路径；远端先调 `api.remoteEditPath(sessionId, path, name)`，后端可复用已授权路径（`reuse`），否则 `sftpDownload` 到临时/编辑目录，再调用 `api.watchRemoteEdit(remoteId, target, path)` 建立自动回写监视。打开失败通过 `setError` 在面板/底栏显示。
  - `Open With` 指定应用时透传 app 标识；**最近应用**在成功选择/使用后写回 `rememberOpenWithApp()` 队列并去重截断。
- **下载单文件/目录**：`Download…` 弹保存/选择对话框（目录下载调 open dialog 选择目标并在其中合并原名）；也可从当前选区或拖出触发。
- **批量下载**：`downloadMany(picked)` 先选目标目录，再列该目录内容并以 `batchCollisions(picked, present, "local", IS_MAC || IS_WINDOWS)` 预检：
  - 若目标有符号链接或文件/目录类型冲突则整批阻断并显示原因；
  - 若仅同名同类型则通过 `replacePrompt(existing, "local")` 一次确认（单文件对话框文案 “Replace/Merge”）；确认后逐项调用 `api.sftpDownload` / `api.sftpDownloadDirectory`；
  - 任何一步失败或用户取消即停止后续项；每项用 `activity.beginWork()` + `beginTransfer("download", ...)` 汇报进度到 footer。
- **上传**：`uploadPaths(localPaths)`：
  - 先重新预检当前目标目录（不信任旧 listing），用本机规则 `foldCase = IS_MAC || IS_WINDOWS` 调 `batchCollisions(localEntries, remotePresent, "remote", foldCase)`；
  - `uploadChecksRef` 防止同一目的的并发重复预检；冲突时 native `ask` 警告一次（“already exists… overwrite / merge?”），取消则整批不开始；
  - 逐项 `api.localIsDirectory` 判定后调 `api.sftpUpload` / `api.sftpUploadDirectory`，传输结束 `load()` 刷新。

### 8.4 本地拖入、拖出与远程编辑

- **从系统拖入**：`getCurrentWebview().onDragDropEvent` 监听拖动进入/落下；`dropPoint` 把物理坐标转逻辑坐标（仅 Windows 需除以 `dpr`，mac/Linux 已是逻辑坐标）。`dropVerdict()` 返回拒绝原因或可执行：
  - offline 源、不支持的远端拖入/无合法路径、Windows 驱动器根（`LOCAL_DRIVES_ROOT`）、Filer 正忙、或拖入的是**本面板自己拖出的路径**（记录在 `handedOutPaths`）时拒绝；
  - 路径拖入（`dropFiles`）：远端 SSH 源下调用 `uploadPaths(paths)` 上传到当前远端目录；本地源下调用 `copyPaths(sources)` 逐个 `api.localCopyInto(path, currentDir)`。本地复制若全部已存在提示 `Already in this folder`，部分跳过则提示 `{skipped} of {total} items were already in this folder`。
- **拖出**：在条目上按下后 pointer capture；移动超过 `DRAG_OUT_THRESHOLD = 5px` 启动。
  - **本地源**：直接 `api.startFileDrag(paths)`，由后端启动系统文件拖拽；完成后清理。
  - **远端源 macOS**：`api.startPromisedFileDrag(name, isDir, callback)`；系统通过 `write` 事件询问时调用 `deliverPromised` 先下载到目标路径（临时传输 kind `stage`），再 `api.finishPromisedFile(token, failure)` 告知成功/失败。
  - **远端源 Windows/Linux**：先 `api.dragStagingPath(name)` 取得临时 staging 路径并下载（`stage` transfer），随后 `api.startFileDrag([staged])`；pointerup/cancel 时若仍在使用则取消 staging 下载并清理，避免无谓流量；窗口失焦或重复 pointerdown 也会清理 dragOut 状态。
  - 拖拽过程中 `onDragDropEvent` 标记 `dragOver`，footer 显示拖入拒绝原因或目标提示。
- **远程编辑生命周期**：成功打开远程文件后后端持续监视本地副本和远端修改；Filer 不轮询，由 `api.watchRemoteEdit` 建立双向同步；路径被删除/重命名后旧 watch 由后端回收。

### 8.5 删除、进度与 footer

- **删除确认**：`pendingDelete` 记录条目与 remoteId，渲染 `DeleteEntryDialog`（单文件/文件夹/符号链接/批量标题，最多列出 5 项其余汇总）；确认后 `removeEntries(entries, remoteId)`。
- **执行**：`activity.beginWork()` 保持活动状态；多文件或目录/批量时 `beginTransfer("delete", ...)` 在 footer 显示进度；逐项调用 `api.sftpRemove` / `api.localRemove`（递归删除子项，带 progress 与 cancel token）。单项失败不立即中断，最终汇总失败列表并刷新；部分成功或用户取消也会再次 `load()`；删除进度按已移除项计数而不是字节数；单文件快速删除可不显示 footer transfer。
- **Filer footer**（`.filer-footer`，`:1790`）：
  - 有 transfer：显示 `TRANSFER_LABELS` 映射（upload/download/sync/delete/stage/copy 等）的标签、当前文件名、已处理/总数量或字节、进度条（`filer-transfer-indeterminate` 动画用于未知总量）、速度/附加 meta 信息以及取消按钮；取消后条目标记 cancelled；
  - 无 transfer：显示拖放提示、最后错误信息，或选区数/总条目数统计；
  - `filerActivity.ts` 管理每源活动状态、取消令牌与完成/失败后的自动隐藏计时，避免 footer 常驻占用。

### 8.6 FtpPane：独立双栏文件工作区

`FtpPane`（`src/components/FtpPane.tsx`）用于 `ftp` / `sftp` 文件会话标签；它会**替代终端**渲染在标签槽位中，且同一标签保持挂载以便目录与传输在切换标签/窗格时不丢失。

- **整体结构**（`:412-605`）：`.ftp-workspace`（按活动状态 `.is-hidden`）内部：
  - `.ftp-session-state is-{tab.state}`：connecting 显示 `Connecting to {protocol}…`，unavailable 显示 `{protocol} unavailable` 等状态；
  - `.ftp-dual-pane`：左/右两个 `FileBrowser`（`FileBrowser` 组件 `:614` 起），远端栏标题 `{protocol} Server` + `user@host`，本地栏 `Local Computer` / `This device`；中间 `.ftp-transfer-rail` 两个按钮：`← Upload`（本地选中 → 远端）与 `Download →`（远端选中 → 本地）；
  - 底部 `.ftp-transfer-status`：现用传输时显示方向、名称、`transferred/total`、进度条、百分比、错误信息与取消按钮；无传输时各栏自己的 footer 显示条目数、选中数、当前路径。
- **每个 FileBrowser 工具栏**：Home、Parent、路径输入（Enter 跳转 / Esc 还原）、Refresh、远端/本地操作按钮（新建文件夹、重命名、删除）。新建与重命名使用原生 `window.prompt`（按代码习惯），删除用原生 `ask` 警告确认；本地删除是破坏性操作同样确认。
- **传输语义**：使用与 Filer 共享的 `fileSelection.ts`（`clickMode`/`selectEntry`/`typeToSelect`/`batchCollisions`/`replacePrompt`）。多选逐项传输；发送前用 `batchCollisions` 检测目标冲突并一次询问；`FtpPane` 内部维护 `TransferState` 记录方向、名称、进度、status、错误。目录列表按非 UTF-8 处理时给出友好错误（`friendlyFtpError`）。
- **竞态处理**：每次加载/切换标签使用 request generation 计数防止过期响应覆盖当前目录；`active` 为 false 时保留状态但隐藏 DOM；卸载/切换会话时取消进行中的传输。
- **与 Filer 的关系**：FtpPane 只服务文件会话标签；SSH shell 会话的 Filer 面板提供类似能力但布局不同（单列表 + footer）。两者共用的文件列表选择/冲突逻辑均在 `src/fileSelection.ts`，图标使用同一 `FileIcon`。

---

## 9. Sender 命令面板

Sender 面板（`src/components/panels/SenderPanel.tsx:92`）默认停靠在底部槽，可展开为完整面板或折叠成 42px 高紧凑 Quickbar。它与后端保存的 `SavedCommand` 库、作用域系统、逐会话发送引擎和定时重复调度器联动。

### 9.1 状态与作用域模型

- **SavedCommand**（`src/types.ts:260`）：`{id, name, text, ending: LineEnding, scope: CommandScope, color?: string|null}`。`LineEnding` 为 `"none" | "lf" | "crlf"`。命令文本最大长度与数量上限由 UI/后端约束；面板常量 `MAX_SAVED_COMMANDS = 1000`，达到上限后禁用保存并提示。
- **作用域（`src/senderScope.ts`）**：`global`、`kind`、`group`、`profile` 四级；`scopeChain(scope, groups, profiles)` 由外层到内层生成匹配链（global → kind → 组祖先链 → profile），命令在 Sender 面板按当前目标/选中标签上下文过滤显示。`scopeLabel` 生成人类可读描述（含删除后失效的 scope 处理）。
- **保存层级记忆**：`loadSaveLevel` / `storeSaveLevel` 存 `edgeterm.senderSaveLevel`，默认 `"global"`；点击 Save/Update 时打开 scope picker（按 global → kind → 外层到内层 group → profile 逐级选择目标位置）。`scopeForLevel(chain, level)` 在当前作用域链取对应层；若偏好层级不存在（例如当前标签无 group），向上回退到更宽层，最终回退 `global`。组/会话被删除后，引用它的作用域命令由后端移动或清理（前端删除确认会统计受影响命令数量）。
- **颜色（`src/senderColors.ts`）**：`SENDER_COLORS` 8 色名称 `red/orange/yellow/green/teal/blue/purple/pink`；`senderColor`/`senderColorValue`/`senderColorStyle` 映射到 CSS 变量 `--tag-<name>`（主题自适应），`color: null` 使用默认外观。
- **库刷新**：store 中 `libraryVersion` 在导入/保存/删除/外部刷新后递增；面板 effect 监听它重载命令并在编辑对象失效时清空编辑。`bumpSenderLibrary()` 供数据导入后调用。

### 9.2 紧凑 Quickbar 与展开布局

- **紧凑态（`compact` / `canCompact`）**：仅当底栏只包含 Sender 且 `senderExpanded === false` 时出现；高度 42px。结构：
  - 左侧标题（点击展开/管理入口）；
  - 水平可滚动的命令标签条（`.sender-quick-tag`，高度 26px，鼠标滚轮横向滚动）；标签颜色来自 `--tag-*` 或自定义色样式；左键点击立即发送该命令到当前目标；右键弹出该命令菜单：`Edit`、`Send Repeatedly`、`Color` 子菜单（8 色 + 默认）、`Line ending` 子菜单（None/LF/CRLF）、`Scope` 信息/选择、`Delete`；
  - `More` 按钮打开 `.sender-more-menu` 浮层：搜索框过滤最多显示 100 项并显示计数；运行定时任务时显示 `Stop repeat`；运行普通发送时显示 `Stop sending` 按钮；菜单项可点击发送、右键/更多操作；
  - `Expand` 按钮展开面板（`onExpandedChange(true)`）。
- **展开态**：底栏高度 160px 初始（范围 80–600；仅 Sender 展开时 120–600）。从上到下：
  - 顶部一行：标题、`Ending` 下拉（none / lf / crlf）、`Target` 下拉（Current Session / All Sessions）、`New` / `Continue editing` 动作、收起按钮；
  - 命令编辑区 `.sender-compose`：多行 textarea 或单行；Enter 发送、Shift+Enter 换行（IME 组合期间忽略 Enter）、Esc 取消编辑；右侧 `Clear` 清空文本、`Send`/`Stop`（发送中切换为停止）、定时开关 `Repeat` 按钮显示运行状态（`.sender-repeat-toggle.is-running`）、`Save` 或 `Update` 按钮（编辑已有命令时）；
  - 定时配置条 `.sender-repeat`（展开或运行中显示）：`every N seconds`（1–86400，默认 60）、`times N`（0–100000，默认 0 = 无限，运行中显示剩余/倒计时与 `Stop repeat`）；运行中显示倒计时提示；
  - 保存作用域选择器 popover（点击 Save/Update 弹出）：层级列表 global/kind/group/profile，记忆上次层级；
  - 命令库列表：分页显示 `COMMANDS_PER_PAGE = 24` 项/页，上一页/下一页、页码与总数；每行命令标签（颜色、名称/首行）、tooltip 200ms 延迟显示完整命令文本与作用域（`overflowTooltip`）；点击发送、右键菜单（Edit/Send Repeatedly/Color/Line ending/Scope/Delete）；当前编辑中的命令高亮。
- **命名与校验**：保存时标签名最多 80 字符并去除换行；空文本/仅空白不可保存；达到 1000 上限时禁用保存并提示。

### 9.3 发送引擎与定时重复

- **命令拆分（`src/senderUnits.ts`）**：`buildUnits(text, ending)` 把多行文本拆成行单元，按 line ending 归一化行尾；空行也保留为独立单元；`firstLine` 用于紧凑标签显示；`endingLabel` 本地化。
- **逐会话发送（`src/senderSend.ts`）**：
  - `newStopSignal()` 创建可取消的停止信号（Abort 风格）；
  - `sendUnits(targetIds, units, ending, stop)` 对每个目标会话**并行**建立独立发送队列；每会话逐行发送，等待屏幕出现 shell 提示符（`terminalPrompt.ts` 识别）或 `LINE_TIMEOUT_MS = 30000` 超时后再发下一行；相邻行间隔 `LINE_GAP_MS = 100`；
  - 发送通过活动控制器 `writeSessionInput`/`term.input` 写入；若会话处于 busy/非 connected 则跳过并记录；tmux 集成时写到当前活动 pane 对应控制器；
  - 停止信号可中断当前等待与后续发送；同一 Sender 面板一次仅允许一个运行中的普通发送任务或定时任务。
- **定时重复（`src/senderSchedule.ts`）**：
  - `REPEAT_LIMITS = { minEvery: 1, maxEvery: 86400, minTimes: 0, maxTimes: 100000 }`；`clampRepeat` 夹取输入；持久化键 `edgeterm.senderRepeat`（JSON `{every,times}`，默认 `{every:60,times:0}`）；`loadRepeatSettings`/`storeRepeatSettings`；
  - `startSchedule({commandText, ending, scope?, target, every, times, stop})`：模块级单例 + `useSyncExternalStore`，面板隐藏/折叠不会停止定时；同一时刻只允许一个调度，启动前先停旧调度；启动后**立即发送首轮**，之后每 `every` 秒一轮；`target === "current"` 固定发起时的活动会话 ID（若该标签关闭则自动停止；若暂时非 connected 则该 tick 跳过），`target === "all"` 每轮重新枚举当前所有已连接且非文件会话的标签；达到 `times` 次数自动停止；单轮发送失败只记录 `console.error`，不终止调度；手动 Stop 或全部目标失效即结束；
  - `useSchedule()`/`stopSchedule()` 是面向组件的订阅与停止句柄；定时状态在面板卸载、标签关闭或应用退出时清理；错误（无目标、命令文本空）通过通知提示。

---

## 10. 终端行为

### 10.1 控制器、渲染器与生命周期

- **栈**：`terminal.ts` 基于 xterm.js 6，加载 FitAddon、Unicode11Addon、WebLinksAddon、WebglAddon；`imePatch.ts` 修正 IME 组合输入时序；`terminalRegistry.ts` 以 tab id 为键维护控制器映射（`setController`/`getController`/`allControllers`/`disposeController`）；`tmux` 额外有 pane 级虚拟控制器 id（`${tabId}:tmux:${pane}`）。
- **xterm 配置**：`allowProposedApi: true`、`allowTransparency: true`、`lineHeight: 1.25`、`minimumContrastRatio: 4.5`、`drawBoldTextInBrightColors: true`、`macOptionIsMeta: true`、`rightClickSelectsWord`（`menu` 模式为 true，`copyPaste` 模式为 false，避免右键粘贴前先选中单词）；Unicode11 addon 激活 `"11"` 版本；字体栈由 `fontStack("mono", bufferFontFamily, symbolFontFamilies, systemMonoFamily)` 合成。
- **WebGL 与回退**：最多同时保留 6 个活跃 WebGL 上下文（`WEBGL_MAX_TERMINALS`，超出释放最久未显示者，重新可见时按需重载）；创建失败或上下文丢失时回退 DOM 渲染器，2 秒（`WEBGL_RECOVERY_DELAY_MS`）后尝试恢复，60 秒窗口内最多恢复 3 次（`WEBGL_RECOVERY_LIMIT`），超限后停留在 DOM；兼容模式（`compatibilityMode`）强制 DOM 渲染并禁用背景图/透明/闪烁/部分 CSS 动画/滤镜。
- **fit 与性能**：`fit()` 最多重试 10 帧确保容器尺寸稳定后调用 fitAddon；resize 回传 `onResize(cols, rows)` → `actions` 调 `api.resizeSession`；tmux 模式延迟/受控 resize（先经 tmux 布局）；`ensureController` 在创建时设置 cols/rows、字体、scrollback、主题、编码、backspace、locale、各功能开关与回调，再注册到 `terminalRegistry` 并创建 `TmuxSession`（本地/SSH 均可）。长输出后的后台语义着色在 `BACKLOG_QUIET_MS = 200` 后按 `BACKLOG_SLICE_MS = 8` 分片补齐；滚动条在 3000ms 无操作后隐藏（`.is-scrollbar-idle`）；`imePatch.ts` 修补 xterm 组合输入处理；终端右键菜单（Copy/Paste/Select All/Clear Buffer/Reveal Working Directory 等）由 `TerminalPane.tsx` 提供并共享 `ContextMenu`。
- **主题与背景**：控制器 `setTheme(theme, opacity)` 更新 xterm `ITheme`、查找高亮、语义调色板与表面色；`opacity < 100` 且无兼容模式时把 xterm 背景置透明并在宿主表面叠加带 alpha 的背景色，CSS `--terminal-background-image`/`data-background-fit` 在最外层 `.app` 显示图片；gutter 使用主题变量。
- **锁定**：`setLocked(true)` 禁输入、隐藏光标、清空通知；用于连接中/关闭后；锁定状态下 Enter 触发重连（见 §2.4）。

### 10.2 输入、粘贴、复制与右键

- **数据入口**：`onData` 把用户键入/粘贴数据交给 `callbacks.onData`（actions 中 `writeSessionInput` 重试 20/60/150ms，持续失败只提示一次 `[input not sent: session is busy]`）；编码由后端按 profile encoding 处理；终端输出经 base64 解码、`TextDecoder` 流式解码（按 profile encoding）或 tmux 路由后 `write`。
- **filterKey**：`attachCustomKeyEventHandler` 接入 `filterKey`，集中处理 §2.4 中锁定 Enter、补全列表导航、查找 Esc、Alt+方向键、^H 模式 Backspace、应用快捷键 copy/paste/selectAll 与 macOS 旧 ⌘ 键吞掉。其规则是：copy/paste/selectAll 在终端内直接执行；其他匹配返回 false 让窗口级处理器继续；普通 Ctrl/Alt+字母不主动拦截交给 shell（保留 readline/bash 控制字符语义）。
- **复制**：`copySelection()` 获取选区并写剪贴板：macOS/Windows 经后端命令 `write_clipboard_text`（避免 WebView 在非用户手势下拒绝写剪贴板），其他平台用 `navigator.clipboard.writeText`，失败通过 `.transfer-notice` 显示 `Copy failed: …`。`copyOnSelect` 开启时仅在**鼠标拖选结束**（`onSelectionMouseUp`，且选区确由鼠标设置）自动复制，查找/程序设置的选区不触发复制；平台默认 `!IS_MAC`。WebLinks 插件负责 Ctrl/⌘ 点击打开链接（经 opener）。
- **粘贴**：`paste(text)` 先判危险控制字符（ESC 与除 Tab/CR/LF 外的 C0/C1 控制符，`hasUnsafePasteControls`）：危险输入**无论 `pasteWarning` 是否关闭都要求确认**；若没有 confirmer（测试/尚未接线的窗格）则剥离控制符后粘贴。普通多行（忽略末尾单个换行后行数 > 1）或长度 > `PASTE_WARNING_CHARS = 2048` 在 `pasteWarning` 开启时弹警告（`needsPasteWarning`）。确认经 App 的 `PasteWarningDialog`（预览 6 行 × 120 列、行数/字符数、可勾选“Don't warn me again”关闭 `pasteWarning`），确认回调直接 `controller.writePaste(text)` 写原始文本（xterm `paste`，自动 bracketed paste）；取消丢弃并把焦点归还终端。从剪贴板读取文本：macOS 经后端 `read_clipboard_text`（WebKit 限制），其他平台 `navigator.clipboard.readText()`，失败显示 `Paste failed: …`；锁定状态下粘贴被 xterm 忽略。
- **右键与中键**：`rightClickAction` 为 `menu` 时打开终端上下文菜单（Copy/Paste/Select All/Clear Buffer/Reveal Working Directory/Split/Close 等由 TerminalPane/App 提供）；`copyPaste` 时若 `copyOnSelect` 未先把选区复制走，右键有选区则复制、否则粘贴；`rightClickSelectsWord` 仅 `menu` 模式开启。macOS 固定 `menu`。中键点击调用 `pasteFromClipboard()`；在某个程序启用了鼠标上报（`isMouseTracked()`，如 vim/tmux/htop）时，普通点击/中键/右键菜单让位给程序，非 macOS 的 Shift+点击仍可用于本地选择。终端右键菜单与菜单栏共享 `ContextMenu`。

### 10.3 查找与 SearchOverlay

- **搜索引擎**：`src/terminalFind.ts`（自研 `TerminalFind`，替换 xterm search addon）对 xterm 逻辑行（合并软换行、跨普通/回滚缓冲）实现查找；`terminalSearch.ts` 定义 `FindOptions{caseSensitive, wholeWord, regex}`、`DEFAULT_FIND_OPTIONS`、`compileQuery`（非正则时转义元字符）、`queryError` 校验非法正则、`findInText`；`WORD_SEPARATORS` 定义全词边界（修复 search addon 在首个命中位于长词内时放弃整行及 `^` 锚定错误）。`SEARCH_HIGHLIGHT_LIMIT = 1000`，仅前 1000 个匹配高亮并计数，UI 显示 `1000+`。所有匹配与当前匹配用顶层 decoration 且互不重叠，当前匹配通过 xterm selection 呈现（可直接 Copy，下一次搜索从点击处继续）；Find in Selection 范围用底层 decoration 仅对可见行着色。输出停止 `REFRESH_DELAY_MS = 200` 后重算；`bufferChanged`/resize/滚动 marker 跟踪裁剪；`resultIndex/resultCount` 回调给覆盖层，非法正则显示 `Invalid regex`。
- **SearchOverlay**（`src/components/SearchOverlay.tsx`）：
  - 仅挂载于活动窗格上方（`.terminal-search`，跟随窗格矩形）；文件会话返回 `null`。
  - 打开时取终端当前**单行**选区作为初始 query（多行选区忽略）并立即搜索；清空 query 会清除高亮但保留 “Find in Selection” 范围；关闭时若焦点在查找框内把焦点还给终端。
  - 选项：Match Case / Match Whole Word / Use Regular Expression / Find in Selection。前三项存入模块级 `lastOptions` 以在关闭重开后保留，`inSelection` 不保留；切换时触发增量搜索（`incremental = true`），当前匹配尽量保持。
  - `Find in Selection` 调用 `controller.setSearchScope(!was)`，无选区时失败并显示 `No selection`；scope 开启后高亮选择范围；搜索范围通过 `SearchResults` 计数显示为 `x/y` 或 `No results`。
  - 输入变化即时 `runSearch(true, true)`；Enter/Shift+Enter 上下一个；快捷键 Find/Find Next 在输入框内由本地匹配模拟（因为窗口级忽略 input 事件）；标题栏/关闭按钮/Esc 关闭；Tab 切换标签时若旧 session 有高亮会清除，避免显示过期数字。
  - 查找框内键位见 §2.4；Alt+C/W/R/L 只在框聚焦时生效，终端中仍为 readline 键。

### 10.4 Shell 集成、提示符、命令活动、历史与补全

- **OSC 序列解析**（`src/terminal.ts`）：
  - OSC 7（`file://host/path`，Terminal.app/WezTerm/fish 等）、OSC 1337（`CurrentDir=path`，iTerm2）、OSC 9（`9;path`，ConEmu/Windows Terminal）解析当前工作目录并缓存 `reportedCwd`；`revealCwdInFiler` 优先采用 tmux cwd，再 SSH 后端 `reportedCwd` 或 `api.sessionCwd`，本地优先 `api.sessionCwd` 失败后使用 OSC7 且校验主机名匹配；Windows 盘符路径 `/C:/...` 转 `C:\...`。
  - OSC 133 A/B/C/D（FinalTerm/iTerm 语义提示符标记）用于精确识别命令开始、输出、命令结束与提示符；进入 alt screen 时隐藏 gutter 并处理清屏。
  - OSC 52 剪贴板写入由 `osc52.ts` 解析 base64 载荷并交由策略处理（见下）。
  - CRT 清屏：CSI `J`（ED2/ED3）时同步清理/刷新语义缓存。
- **提示符识别**（`src/terminalPrompt.ts`）：启发式识别 shell 提示符（bash/zsh/fish/powershell/cmd、常见 `$`/`#`/`>`、`user@host:path$`、root/普通用户、续行提示符）以及数据库/交互式 REPL 提示符（MySQL `mysql>`、PostgreSQL `psql` `=#`/`=>`、Python `>>>`/`...`、Node、R 等）、设备提示符（Cisco 等），用于 Sender 逐行等待下一行、补全判断与活动状态。`isAiSessionCommand`（`src/aiTools.ts`）识别 AI/agent CLI（`claude`, `codex`, `gemini`, `aider`, `cursor-agent`, `copilot`, `amp`, `opencode`, `crush`, `goose`, `qwen`, `droid`, `openhands`, `grok` 及包装命令如 env/sudo 等），AI 模式下用 `AI_QUIET_MS = 2000` 静默判定回合结束，而不是依赖 shell 提示符；`onCommandStarted`/`onCommandCompleted` 回报 store 的 `markCommandStarted`/`markCommandCompleted`，并带上 `activityKind: "command" | "ai"`。
- **历史与建议**（`src/history.ts`）：全局 `CommandHistory` 单例在内存镜像后端持久历史（`api.listCommandHistory` / `recordCommand` / `deleteCommandHistory` / `clearCommandHistory`），条目为 `{command, host, count, lastUsed}`，最多保留 `MAX_ENTRIES = 5000` 条，超出时淘汰 `lastUsed` 最旧项；同一 `{command, host}` 再次执行时 `count++` 并更新时间；同一命令文本可能在多个 host 各有一条。`suggestionsEnabled` 开启时在启动加载并在输入锚点有效时请求建议：
  - 输入停止 150ms 后触发；过滤右侧提示符，忽略以空格开头或 >500 字符的输入；`input.trim().length < MIN_INPUT (2)` 不弹；候选必须包含输入且 `command.length >= input.length + MIN_GAIN (3)`（避免补全收益低于打字成本的项）；
  - 评分 `matchStart === 0 ? PREFIX_BONUS (4e15) : 0` + `entry.host === host ? HOST_BONUS (2e15) : 0` + `lastUsed`；同一命令文本取最高分出现；降序排序后截取 `MAX_SUGGESTIONS = 8` 条；每条携带 `matchStart` 用于高亮输入匹配段；
  - 弹窗被动展示；按 ↓ 进入列表选中，↑/↓ 导航、Enter/Tab 接受、Esc 关闭并记录 `dismissedInput`、Shift+Delete（macOS 另有 Shift+⌫）遗忘该条（跨 host 删除整个命令文本）；设置关闭时停止捕获、清空/隐藏弹窗。
  - 补全弹窗渲染在终端 host 内（`.term-suggest`），接受时把剩余文本经 xterm 输入写回；`setSuggestions(false)` 即时关闭。
- **清屏与滚动缓冲**：`CSI J` 被 `registerCsiHandler` 接管：正常缓冲区 ED2 在未识别为 shell `clear` 时保留回滚历史（`scrollOnEraseInDisplay` 让内容推入历史，避免 `top` 等全屏程序清掉历史）；ED3（drop scrollback）置 `shellClearing` 并 `scrollbackErased()` 重置行号从 1 开始，仅在 Linux 顺序 `ED2+ED3` 或 macOS 顺序 `ED3+ED2` 相邻出现在同一 chunk 时识别为 `clear`；备用屏幕上的清屏按普通擦除。回滚裁剪用 marker 精确计数，`firstLineNumber` 与 `lineTimes` 随之更新，`LINE_TIME_SLACK = 4096` 才压缩数组。命令 `clear` 调用 `controller.clear()`（`clearBufferAndMetadata`，清 xterm 与行时间/行号、使查找失效）。
- **Gutter**：`gutterMode` 为 `off|line|time|both`，默认 `both`。每行显示 `[HH:MM:SS.mmm]` 时间戳（空为 `[--:--:--.---]`，`--gutter-time-fg`）和/或绝对行号（`--gutter-line-fg`）；备用屏幕隐藏 gutter；光标行 `.is-cursor` 高亮；DOM 单元在 xterm render tick 后按 `--gutter-cell` 对齐，`off` 不占宽且触发 `fit()` 重算列数；清屏/回滚设置变更时重绘。`FontSizeDialog` 可改 `terminalScrollback` 0–1,000,000，默认 20,000，`setScrollback` 即时更新各控制器。

### 10.5 剪贴板与 OSC 52

- **策略**：`ProgramClipboardMode = "ask" | "allow" | "deny"`，默认 `ask`；store 键 `edgeterm.programClipboard`。
- **解析**：`parseOsc52(data)` 解析 `OSC 52 ; <targets> ; <base64>`，支持 `c`/`p`/`s`/`0` 等选择器与 `?` 查询；仅接受合法 base64/UTF-8 文本；targets 为空/`c` 等有效选择器才处理，**只支持写入、从不回复读取请求**（不向程序泄漏系统剪贴板内容），非法 base64 丢弃。
- **处理链**：
  - `deny`：静默丢弃，不询问不写入；
  - `allow`：直接写剪贴板（macOS/Windows 经后端 `write_clipboard_text`，其他平台 `navigator.clipboard.writeText`，失败显示 `Copy failed: …` notice）；
  - `ask`：首次写入触发 `onConfirmClipboardWrite(text)` → store `clipboardPrompt` → `ClipboardWriteDialog` 显示预览（最多 6 行 × 120 列、字符数），Enter 允许 / Esc 拒绝，允许可勾选“总是允许”把设置 `programClipboard` 改为 `allow`；允许后调用 `controller.allowProgramClipboard(text)` 写剪贴板并把焦点还终端，同时把当前会话标记为已授权（`programClipboardAllowed`），同一会话后续免问；拒绝则丢弃该次，后续仍会再次询问。
  - 关闭会话/组件卸载时清理未决 prompt。
- 复制方向（终端 → 剪贴板）由 `copySelection`/`copyOnSelect` 负责，不走 OSC 52 策略；粘贴（剪贴板 → 终端）走 §10.2 警告流程。

### 10.6 编码、Locale、Backspace 与串口

- **Encoding**：xterm.js 只读 UTF-8；`src/encodings.ts` 提供 `TERMINAL_ENCODINGS`（UTF-8、gb18030、gbk、big5、shift_jis、euc-jp、euc-kr、windows-1252、windows-1251、koi8-r 等），标签按 WHATWG 编码标签归一化。后端把会话原始字节发给前端；前端先让 XMODEM/ZMODEM sentry 处理原始字节，普通输出再经 `feed()`：`setEncoding(label)` 为每个非 UTF-8 会话创建流式 `TextDecoder`（`createOutputDecoder`，`stream: true` 处理跨块多字节字符），每次连接重新设置并丢弃上次残留半字符；UTF-8/未知值 decoder 为 null，直接把字节交 xterm。键盘输入由前端以字符串发给后端，由后端按同一编码标签编码后写入会话；`profile.encoding` 为 null 表示 UTF-8。
- **Locale**：`profile.locale` 校验 `LOCALE_NAME`，本地 shell 作为 `LANG` 环境变量；SSH 反向请求服务器 `LANG`（需 `AcceptEnv LANG`），不设置则继承默认。
- **Backspace**：`profile.backspace === "controlH"` 时 `ctlH` 模式，xterm 内 Backspace/Ctrl+Backspace 交换 `\x08`/`\x7f`（见 §2.4）。
- **串口会话**：由后端 `serial` 协议驱动，前端以普通 Terminal 渲染；`listSerialPorts` 列出设备描述；波特率支持常用值下拉或自定义正整数（1–4,000,000，校验整数 1..0xffffffff），数据位 5–8、停止位 1/2、校验 none/odd/even、流控 none/software/hardware。会话对话框摘要显示 `8-N-1 · 115200` 等。

### 10.7 文件传输：XMODEM / ZMODEM

- **入口**：Session 菜单 → File Transfer 下四项：`Send via XMODEM…`（128B 块）、`Send via XMODEM-1K…`（1024B 块）、`Receive via XMODEM…`、`Cancel Transfer`。用户从菜单显式启动，前端先通过原生打开/保存对话框选文件或保存路径，然后调用控制器/后端传输接口。发送/接收期间禁用冲突操作（同标签不可同时开始第二路），终端内 `.transfer-notice` 显示状态。
- **`src/terminalTransfer.ts`**：控制器与后端之间传输的共享接口与状态种类 `active|success|error`、通知文本（本地化 “Sending XMODEM…” 等）、进度与取消；`TerminalController` 的 `write` 在 transfer active 时按路由交给 xmodem/zmodem 控制器而不是直接写入 xterm（避免二进制协议误显示/被终端解释）。
- **XMODEM（`src/xmodem.ts`）**：
  - 支持标准 XMODEM（128 字节块 + checksum）与 XMODEM-CRC（CRC-16/XMODEM，poly `0x1021`，初值 0）以及 XMODEM-1K（1024 字节块）；自动在接收时先探测 CRC 请求（`'C'`）按 `DEFAULT_TIMING` 重试：`crcRequestMs 3000`、`crcRequests 3`、`blockMs 10000`、`interByteMs 2000`、`purgeQuietMs 1000`、`crcProbeMs 300`、`handshakeMs 60000`。
  - 控制字符：SOH/STX/EOT/ACK/NAK/CAN，CAN 取消序列 8×CAN + 8×Backspace；`MAX_ERRORS = 10` 次重试后中止；接收末块不足 128/1024 用 `^Z` (0x1a) 填充；`SHORT_TAIL_BYTES = 896` 用于判断短尾处理。
  - `XmodemTransfer`（纯协议状态机）与 `XmodemController`（会话绑定）：`send(blockSize 128|1024)`、`receive`、`cancel`、`isActive`、`sessionEnded`、`dispose`；通过后端分块文件 I/O API（`FILE_CHUNK_SIZE = 1 MiB` 的 `XmodemFile` 读写/取消，不把整个文件读入内存）传输；检测到 YMODEM 文件头（而非纯 XMODEM 块）或接收端请求 YMODEM-G 流式 `G`（0x47）时给出明确“不支持”错误并取消；结束时设 transfer notice 为成功/失败，清状态并恢复终端输入；进度按百分比/字节格式化写入 `.transfer-notice`（如 `ZMODEM: 45% (1.2 MiB / 2.6 MiB)`）。
- **ZMODEM（`src/zmodem.ts` + `zmodem-js`）**：
  - 基于 `zmodem.js` 的 `Sentry` 检测/解析协议；`ZmodemController` 绑定控制器，把手动发送/接收状态与 `Sentry` 事件桥接。
  - 接收/发送：`to_terminal` 时将 zmodem 帧之外的数据写终端，首握手二进制字节被抑制避免乱码；`sender` 队列按 1 MiB 分块刷新，30 秒对端确认超时，维护 outbound queue，直到 `ZFIN` 完成；`on_detect` 请求确认后建立会话；接收时对每个 offer 选择保存路径（原生保存对话框/批量规则），经 `api.zmodemCreateFile` 打开本地文件 + `BufferedFileWriter` 分块写入，拒绝/跳过时 `offer.skip`；发送时选择本地文件（支持多文件/目录展开由后端或 `zmodem` API 提供），按安全文件名与大小校验（拒绝 Windows 保留名 `con/prn/aux/nul/com1..9/lpt1..9`、路径穿越、非法字符、超限大小），读取后端分块发送。
  - 取消（CAN 序列）、会话结束、`dispose` 都会关闭文件句柄、取消后端操作并清理 transfer notice；错误以 `error` 通知显示（7000ms 后隐藏），成功以 `success` 显示（4500ms 后消失），active 状态常驻直到完成/取消。
- **tmux 限制**：tmux 集成激活时原生 XMODEM/ZMODEM 不能与 pane 字节流共存，启动传输会提示 “Use SFTP for file transfers while tmux integration is active.”（`src/terminal.ts:1541` 附近）。
- 传输过程中终端不接收普通输入（由控制器锁定/路由），gutter/查找/语义重绘不干扰二进制数据；`isTransferActive()` 为真时拒绝启动另一传输，Sender 也跳过该会话；tmux/多会话下每标签独立传输状态；连接断开经 `sessionEnded()` 中止并保留 controller 供重连。

### 10.8 tmux 集成

- **模块**：`src/tmux.ts`（`TmuxSession` 实现 `TmuxSessionBridge`、`restoreTmuxPane`）、`src/tmuxClient.ts`（控制模式命令队列、`sendTmuxBytes`）、`src/tmuxProtocol.ts`（布局解析 `parseTmuxLayout`/`tmuxLeaves`、字节流分帧 `TmuxStream`/`TmuxPaneStream`、`tmuxId`/`tmuxBytes`）、`src/tmuxRegistry.ts`（注册桥接与订阅）、`src/useTmux.ts`（React hook）、`src/components/TmuxWorkspace.tsx` / `TmuxPane.tsx`（视图）。
- **启动**：`ensureController` 为支持 tmux 的本地/SSH 会话创建 `TmuxSession`，先锁定基础控制器，`TmuxSession.start()` 发控制命令、发布初始 snapshot（`windows/activeWindow/activePane/connected/error`），通过 `TmuxStream` 解析控制模式输出（`%output`, `%layout-change`, `%window-add/close/renamed`, `%session-changed`, `%exit` 等）。
- **窗格映射**：每个 tmux pane 对应一个虚拟控制器 id（`${sessionId}:tmux:${paneId}`），通过 `TmuxPaneStream` 与 `restoreTmuxPane` 恢复历史、alt screen、光标/输入模式、滚动区域、鼠标/括号粘贴模式，然后喂入实时输出；React `TmuxWorkspace` 按 snapshot 布局渲染 tmux 窗口与窗格，分离的 pane 视图持有自己的 xterm 实例。
- **拆分/输入/关闭**：`splitSession` 对 tmux 会话调用 `tmux.split(side)`；`sendTmuxBytes` 将键盘输入按活动 pane 发送到后端；`actions.revealCwdInFiler` 从 tmux 状态取当前 pane cwd；标签关闭/dispose 时发送/清理 `deleteTmux`、停止定时刷新与控制客户端。布局变化先更新 `setRemoteSize` 再处理后续输出，避免旧网格重排。

---

## 11. 其他视图与功能模块

### 11.1 数据导入导出（`src/dataTransfer.ts`）

- **统一容器**：`.edgeterm` 文件（纯 JSON），后端 `APP_DATA_EXTENSION` 同时强制；前端 `withDataExtension` 在保存对话框未自动追加扩展名时补上；过滤器名 “EdgeTerm data”。
- **会话导出 / 导入**：
  - `exportSessions()`：默认文件名 `EdgeTerm-Sessions-YYYY-MM-DD.edgeterm`；调 `api.exportSessionData(path, isoTimestamp)`；异常经原生 `message` 显示 `Export Failed` / `Export failed: {error}`。
  - `importSessions()`：选文件 → `api.readAppData(path)` 先解析 → 若 profiles/groups/senderCommands 全空报 “This file contains no sessions.” → 生成摘要 `describeSessions`（如 “2 sessions, 1 Sender command”）→ 原生 `ask` 确认，说明同 id 替换、不删除其他项、数据文件不含密码、同 id 条目仅在 host/user/protocol/auth 未变时保留已存密钥，否则需重新输入 → `api.importAppData(data)` → `store.loadProfiles()` → `store.bumpSenderLibrary()` 通知 Sender 刷新；失败显示 `Import Failed`。
- **设置导出 / 导入**：
  - `exportSettings()`：默认 `EdgeTerm-Settings-YYYY-MM-DD.edgeterm`；`store.exportSettings()` 快照经 `api.exportSettingsData` 写出；不包含 host/profile/凭据。
  - `importSettings()`：读取 `AppData`，要求 `data.settings` 为非数组非空对象，否则报 “This file contains no settings.”；确认后 `store.applySettings(settings)`；不修改会话数据；逐字段校验，畸形/未知字段忽略，未提供字段保留现值。
- **会话导入与 profile 合并**：后端负责 id 冲突替换、sender 命令上限跳过并写入 `DataSummary.skippedSenderCommands`；前端 `bumpSenderLibrary()` 后 Sender 重新加载。
- **SSH config 导入**：`importSshConfig()` 先用 `api.defaultSshConfigPath()` 定位 `~/.ssh/config`，打开文件选择器，读取 `api.readSshConfig(path)` 得到 `SshConfigEntry[]` 预览；若 `entries.length > 0` 写入 store `sshConfigImport` 打开 `SshConfigImportDialog`。对话框列出 alias/目标/端口/用户/认证摘要，已存在同 alias 默认不勾选（导入会改变其目标），可选导入到的分组，确认后逐个 `upsertProfile`/后端导入并汇总结果（新增/覆盖/跳过），失败给出错误。

### 11.2 自动更新（`src/updater.ts` + `UpdateDialog.tsx`）

- `useUpdater()` 状态机：`idle → checking → up-to-date | available{currentVersion,version,body?,date?} | error{message}`；安装时 `downloading{version,downloaded,total?}` → `installing{version}`。启动时读取 `getVersion()` 与 `portableMode()`；非 DEV 环境延迟 1500ms 静默检查（失败只 `console.warn`，不弹窗）；手动检查（菜单 Help → Check for Updates…）设置 `showCheckResultShown` 并显示 `checking`/错误/已是最新。
- `checkForUpdates(showResult=true)` 对并发调用共享 `checkPromiseRef`，`check({ timeout: 20_000 })`；发现更新时关闭旧 `Update` 对象再保存新引用；卸载时关闭 update；失败/成功后清理 promise。
- `UpdateDialog` 根据 phase 显示：检查中、无更新、发现新版本（版本号/日期/更新说明 Markdown 文本）、下载中进度条（按 80ms 节流更新，显示下载字节/总字节）、安装中、错误；`downloading/installing` 时不可通过 Esc/背景点击 dismiss，按钮隐藏/禁用；其他阶段可 dismiss/稍后。
- `installUpdate()`：`portable` 模式下不运行 NSIS 安装器，而是 `openUrl(https://github.com/o-i-i-o/EdgeTerm/releases/latest)` 并关闭/清理 update（避免便携版被静默转成安装版）；非便携调用 `update.downloadAndInstall` 回调累计 `contentLength`/`chunkLength`，完成后状态置 `installing`，`relaunch()` 重启应用；异常关闭 update 并进入 `error`。
- 菜单项 `Check for Updates…` 调用 `updater.checkForUpdates()`；`UpdateDialog` 常驻 App 顶层，`state.phase !== "idle"` 时渲染。

### 11.3 崩溃报告与错误边界（`src/crashReport.ts`、`ErrorBoundary.tsx`）

- **未捕获错误缓冲区**：`recordUncaught(summary)` 保存最近 `MAX_RECORDED = 10` 条单行摘要（超出丢弃最旧）；`installGlobalErrorHandlers()` 在 `window` 上监听 `error` 与 `unhandledrejection`：前者取 `event.error ?? event.message` 与 `filename:lineno`；后者取堆栈第二行 caller；记录并 `console.error`，返回卸载函数。`main.tsx` 启动时安装，`App` 卸载/测试可移除。
- **`describeError`**：`Error` 返回 message/stack；其他值 `String()`；`toString` 抛异常时返回 `"unprintable error"` 防止二次崩溃。
- **`describeCrash({error, componentStack})`**：生成可复制文本，包含标题 `EdgeTerm crash report`、ISO 时间、`navigator.userAgent`、message、stack、React component stack、以及之前的未捕获错误列表。
- **`ErrorBoundary`**：捕获渲染期异常，渲染 `.crash-screen`（整屏替换 UI）；错误消息取 `describeError`；提供 `Copy details`（写剪贴板，反馈 Copied/Failed）、`Retry`（重置边界重新渲染）与 `Close`/退出按钮（Windows/Linux 无原生装饰，崩溃屏承担唯一关闭出口，调用 Tauri `exit`）；`role="alert"`。该组件是 `main.tsx` 顶层包裹，位于 `App` 之外。

### 11.4 字体、文本溢出提示与平台适配

- **字体（`src/fonts.ts`）**：`MONO_FONT_FAMILY`/`UI_FONT_FAMILY` 基名、`MONO_CANDIDATES`/`UI_CANDIDATES` 回退链、`fontStack(role, family, symbols, systemMono)` 组合用户选择 + 系统等宽（Linux `systemMonospaceFamily`）+ 最多 `SYMBOL_FALLBACK_LIMIT = 2` 个 Nerd Font 符号回退字体 + 平台 fallback；`applyFonts(mono, ui, symbols, systemMono)` 写 CSS 变量 `--font-mono` / `--font-ui`。
- **字体探测**：`isFontInstalled` 用 canvas 测量探测；`installedFonts()` 扫描系统字体（`listSystemFonts`）；`fontChoices()` 生成对话框候选并保留已保存但未安装的字体；符号回退按 `symbolFallbacks` 提取 `Symbols Nerd Font*` 类字体供终端补全图标字形。`FontSizeDialog` 中选择字体/字号，Live preview 不持久化直到 Apply。
- **溢出提示（`src/overflowTooltip.ts`）**：`installOverflowTooltip()` 全局代理 hover，仅当元素实际 `scrollWidth > clientWidth`（或高度溢出）时把 `title`/`data-tooltip` 显示为自绘 tooltip，避免省略号文本无法查看完整内容；支持延迟/定位/隐藏；`main.tsx` 安装。
- **平台（`src/platform.ts`）**：`IS_MAC`/`IS_WINDOWS`/`IS_LINUX`/`IS_DEV` 等；决定默认快捷键、右键策略、字体路径、macOS 标题栏/红绿灯留白、Windows 逻辑坐标转换、快捷键提示格式。
- **图标（`src/components/icons.tsx`）**：包装 Codicons 图标名到 SVG/字体字形，类型 `IconName` 由全项目复用；`FileIcon` 则用 material-icon-theme。

### 11.5 原生对话框、Portal 与通用 UI 控件

- **`nativeDialog.ts`**：导出 `open`/`save`/`ask`/`message` 包装 Tauri 原生 dialog 插件，并在调用前 `await showPointer()` 让隐藏的自绘指针/输入状态恢复，避免原生模态窗口阻塞后指针残留。`ask` 支持 `title/kind/okLabel/cancelLabel`；所有删除、导入确认、重置设置、覆盖冲突等采用原生 `ask`；`message` 用于导出/导入失败、错误提示。
- **`ContextMenu`**：portal 渲染到 body，支持 `MenuItem`：`label`, `action`, `disabled`, `danger`, `checked`, `mark`（radio/check）、`icon`, `swatch`, `shortcut`, `indent`, `heading`, `children`, `separator`；自动视口内定位（`menuPlacement.ts`）、翻转/限高滚动、子菜单 hover 延迟与指针安全三角（`submenuHover.ts`）、键盘导航、外部点击/Esc 关闭、焦点归还。菜单栏、标签、面板行、文件行、终端右键、Sender 标签与“更多”均使用它。
- **`ComboBox`**：可搜索过滤下拉，`comboMatches.ts` 匹配逻辑；用于字体与串口波特率等选择；支持键盘上下/Enter/Esc。
- **通用对话框行为**：`useDialogDrag` 标题栏指针拖动；`dialogAttention` 的 `requestDialogAttention`/`endDialogAttention` 添加 `.is-attention` 并监听 `animationend` 闪烁提醒；`.dialog-backdrop` 点击行为见 §3；`ErrorBoundary`/`UpdateDialog`/`About` 等遵循相同视觉变量；原生对话框负责最后确认。

### 11.6 国际化（`src/i18n.ts`、`zh-CN.ts`）

- 英语原文即 key，`t(key, params?)` 在当前语言为 `zh-CN` 时查 `zhCN[key]` 并插值 `{name}`、`{count}` 等；缺失回退英文；`useT()` 订阅语言变化；`<html lang>` 同步为 `zh-CN`/`en`。
- `UI_LANGUAGE_LABELS` 用于菜单显示自治名（English / 简体中文）；首次启动按 `navigator.languages[0]` 是否 `zh` 开头选择，否则 `en`；localStorage `edgeterm.uiLanguage` 只在用户显式选择后写入；`parseUiLanguage` 容忍非法值。
- 复数/计数：中文无复数变化，代码中用 `{count} sessions` / `1 session` 双 key 并翻译；`t` 带参数替换；日期/时间数字使用 `Intl`/本地格式（`formatDate`/`formatBytes` 在 Filer 等）。
- 测试覆盖：词汇表 key 与源码 `t()` 调用一致性（无缺漏/冗余）、翻译模板占位符一致等。

---

## 12. 状态持久化与数据文件格式

### 12.1 前端 localStorage 键总表

所有前端 UI 偏好位于 `localStorage`，键名及解析函数集中在 `src/store.ts:174-198` 及若干模块常量。值大多为原始字符串（布尔常用 `"on"/"off"` 或 `"true"/"false"` 语义，具体如下表），面板/快捷键/重复设置等为 JSON。

| localStorage 键 | 对应 store 字段 / 模块 | 默认值 | 写入时机 / 备注 |
| --- | --- | --- | --- |
| `edgeterm.uiLanguage` | `uiLanguage`（`i18n.ts`） | 未设置时按系统探测（zh*→zh-CN，否则 en） | 用户选择语言时写；重置时删除 |
| `edgeterm.panelFontSize` | `panelFontSize` | 12 | 9–18 整数；空/非法回默认 |
| `edgeterm.bufferFontSize` | `bufferFontSize` | 14 | 8–32 整数 |
| `edgeterm.panelFontFamily` | `panelFontFamily` | 空（平台默认） | 去空白；空则删键 |
| `edgeterm.bufferFontFamily` | `bufferFontFamily` | 空 | 同上 |
| `edgeterm.terminalScrollback` | `terminalScrollback` | 20000 | 0–1,000,000 |
| `edgeterm.gutterMode` | `gutterMode` | `both` | `off/line/time/both` |
| `edgeterm.panels` | `panels` | `{sessions:true,filer:false,sender:false}` | JSON；显示/隐藏面板时写 |
| `edgeterm.panelDocks` | `panelDocks` | `{left:["sessions"],right:["filer"],bottom:["sender"]}` | JSON；仅当与默认不同时保存，默认时删键；解析时去重/补缺/丢弃未知面板 |
| `edgeterm.theme` | `theme` | `dark` | `dark/light/serialx-dark/serialx-light` |
| `edgeterm.suggestions` | `suggestionsEnabled` | `false` | 存 `on/off`；默认时不建键/可删 |
| `edgeterm.rightClick` | `rightClickAction` | 非 macOS `copyPaste`；macOS 固定 `menu` | `menu/copyPaste`；macOS 导入/设置忽略 |
| `edgeterm.shortcuts` | `shortcuts`（overrides） | 平台默认表 | JSON 仅保存与默认不同的条目；全默认删键 |
| `edgeterm.cursorStyle` | `cursorStyle` | `block` | `block/underline/bar` |
| `edgeterm.cursorBlink` | `cursorBlink` | `true` | 布尔串；仅 `"off"` 为 false（兼容模式另强制关） |
| `edgeterm.pasteWarning` | `pasteWarning` | `true` | 仅显式 `off` 为 false |
| `edgeterm.copyOnSelect` | `copyOnSelect` | `!IS_MAC`（非 mac 为 on） | 存 on/off |
| `edgeterm.programClipboard` | `programClipboard` | `ask` | `ask/allow/deny` |
| `edgeterm.closeConfirmDefault` | `closeConfirmDefault` | `true` | SessionDialog 勾选即时更新；仅影响默认 |
| `edgeterm.quitConfirm` | `quitConfirm` | `true` | View 菜单勾选；存 `off` 关闭 |
| `edgeterm.recordDefault` | `recordDefault` | `false` | SessionDialog 勾选即时更新 |
| `edgeterm.terminalBackgroundImage` | `terminalBackgroundImage` | 空 | 保存后端配置目录中的文件名；删除/重置时清空并让后端删除副本 |
| `edgeterm.terminalBackgroundOpacity` | `terminalBackgroundOpacity` | 100；首次设置背景图且仍为 100 时自动降为 `first: 85` | 0–100 |
| `edgeterm.terminalBackgroundFit` | `terminalBackgroundFit` | `cover` | `cover/contain/repeat` |
| `edgeterm.compatibilityMode` | `compatibilityMode` | `false` | 存 on/off；同步后端启动配置 |
| `edgeterm.senderRepeat` | `senderSchedule.ts` | `{every:60,times:0}`（JSON） | Sender 定时输入变化/启动时写入；clamp 范围 |
| `edgeterm.senderSaveLevel` | `senderScope.ts` | `global` | 保存命令作用域层级记忆 |
| `edgeterm.filerOpenWith` | `FilerPanel.tsx` | `[]`（JSON） | 最近 “Open With” 应用列表，最多 6 项 |

补充：`terminalBackgroundImageUrl` 是运行时由 `api.readBackgroundImage` 读回的 `blob:` URL，不持久化；读取失败自动清空 `terminalBackgroundImage` 避免悬空引用。`panelDocks`/`panels` 的校验在 `panelDock.ts`：未知面板名丢弃、重复项去重、缺失面板放回默认槽，保证每个面板恰在一处。

### 12.2 重置、导入导出与后端托管数据

- **`resetSettings()`**：清空上表所有 `edgeterm.*` 设置键，恢复全部默认（含 panels/docks/shortcuts/主题/右键/剪贴板策略/语言回系统探测），请求删除已保存背景图副本；不删除 profiles/groups/senderCommands（会话数据由 Session 导入或后端管理）。Help → Restore Default Settings… 先用原生确认框说明影响，确认后调用。
- **`AppSettings` 导出结构**：`exportSettings()` 返回 `AppSettings`，字段与 store 设置对应（含 `uiLanguage` 镜像、shortcuts overrides），不含任何会话或凭据；`applySettings(raw)` 逐字段类型/范围校验并调用相应 setter 持久化；对背景图先校验/保存新副本再替换旧文件，失败不破坏现有设置。
- **会话数据（后端存储）**：profiles（含 `SessionProfile` 定义字段）、groups（`SessionGroup`）、sender commands（`SavedCommand`）通过 `src/api.ts` 的 Tauri 命令持久化到配置目录 JSON（与 `credentials.json` 分离，密码/口令不进入数据文件）；具体文件与 Rust 结构见 `docs/gpui/02-backend-analysis.md`。前端启动时 `loadProfiles()` 载入 profiles/groups，`bumpSenderLibrary()`/`listSenderCommands` 载入命令。
- **`.edgeterm` 数据文件格式**（`AppData`，`src/types.ts:276-284`）：`{ app: string, format: number, exportedAt?: string|null, settings?: unknown, profiles: SessionProfile[], groups: SessionGroup[], senderCommands: SavedCommand[] }`。会话导出包含 profiles/groups/senderCommands；设置导出额外带 `settings`（也允许同一容器）；导入时会话与设置入口互不修改另一部分；不包含密码、passphrase 或认证提示答案。导入合并规则：同 id 替换、不删除无关项；Sender 命令超过上限（1000）时跳过多余并返回 `skippedSenderCommands`。
- **设置文件与启动状态**：主题由 `api.setStartupTheme(theme)` 写入后端启动配置，兼容模式 `api.setStartupCompatibilityMode(on)` 同步，背景图文件由后端保存到配置目录；`loadProfiles` 失败/恢复警告走 `api.storeRecoveryWarnings()`，非空时 App 启动用原生 `message` 警告。

---

## 13. 实现要点、边界情况与 GPUI parity checklist

### 13.1 实现要点与边界情况汇总

| 主题 | 关键边界/不变量 | 源码位置 |
| --- | --- | --- |
| 窗格布局 | 分割比例归一化和为 1；重排 clamp 后最小窗格 120px；空窗格在多于一个时移除，唯一窗格保留；焦点移交给相邻窗格 | `src/layout.ts`, `src/store.ts` `settlePane` |
| 标签编号 | `number`（最小未占用正整数）与 `ordinal`（同会话 key 的最小未占用非负序号）终生不变，不重排 | `src/store.ts:100-115, 1160-1195` |
| 面板停靠 | 每个面板恰在一个 dock；隐藏不丢原位置；底栏仅 Sender 时可折叠为 42px；文件会话强制隐藏 Filer；拖动阈值 4px、边缘 25%、槽最小 72px | `src/panelDock.ts`, `src/components/PanelDocks.tsx`, `src/App.tsx` |
| 会话连接 | optimistic 标签先创建；`ensureController` 只有在当前控制器仍是它时才注册 TmuxSession；disconnect 等 `pendingConnects` 完再 close；重连复用控制器/终端缓冲；输入失败重试后只提示一次 busy | `src/actions.ts`, `src/store.ts` |
| 关闭/退出确认 | `requestCloseTabs` 批量确认只弹一次；`confirmClose:false` 的 profile 直接关；ended 标签不确认；`closePrompt` 与 `quitPrompt` 互斥清空；退出确认仅在 live 标签存在且 `quitConfirm` 时 | `src/store.ts:1205-1280`, `src/App.tsx:340-397` |
| 快捷键 | 用物理 `code` 避免 Option 字符/Shift 数字影响；macOS 保留 ⌘X/Q/H/M；数字键留给标签切换；覆盖只存与默认差异；对话框录制冲突自动清空旧命令；输入框内窗口级处理器忽略事件由组件自行处理 | `src/shortcuts.ts`, `ShortcutsDialog.tsx`, `App.tsx` |
| 终端按键 | 普通 Ctrl+字母/Alt+字母不拦截，留给 shell/readline；copy 键无选区且为 Ctrl+字母时放行；macOS 旧 ⌘C/V/A 吞掉；^H 模式下 Backspace 与 Ctrl+Backspace 交换；Alt+方向键恢复 0.6.x 语义；锁定 Enter 重连忽略长按与输入法 | `src/terminal.ts:898-1085` |
| 粘贴安全 | `PASTE_WARNING_CHARS=2048`；多行、超长或控制符触发警告（可永久关）；危险控制符剥离；IME 组合期间的 Enter 不发送 | `src/terminalPaste.ts`, `terminal.ts`, `PasteWarningDialog` |
| OSC 52 | `ask` 下一会话首次询问，允许后该会话免问；`allow` 直接写，`deny` 丢弃；查询 (`?`) 不得泄露剪贴板；最多预览 6×120；取消不写入 | `src/osc52.ts`, `ClipboardWriteDialog`, `terminal.ts` |
| 搜索 | 高亮上限 1000，结果文案 `1000+`；仅单行选区作为初始 query；`inSelection` 不跨开合保留，前三选项保留；切换标签清除旧高亮；非法正则显示 `Invalid regex`；文件会话不显示覆盖层 | `src/components/SearchOverlay.tsx`, `terminalSearch.ts`, `terminalFind.ts` |
| 语义高亮 | 仅普通 buffer 施加整行 band；超过 4000 字符/240 range 跳过；alt screen 不加 band/不对非提示符光标行着色；切换主题全量重着色；serialX 两主题使用独立 highlight 引擎 | `src/semanticColors.ts`, `semanticPaint.ts`, `serialxHighlight.ts` |
| 建议/历史 | 150ms settle；忽略前导空格/超 500 字符；最少 2 字符、最多 8 候选；被动弹窗仅拦截 ↓/Esc，选中后接管 ↑/↓/Enter/Tab；Shift+Delete（mac Shift+⌫）遗忘；关闭设置停止捕获 | `src/terminal.ts`, `history.ts`, `aiTools.ts` |
| AI 活动 | `isAiSessionCommand` 识别 agent CLI 及包装命令；AI 模式 2s 静默判定回合结束；完成状态在非活动标签保持未读直到选中/acknowledge | `src/aiTools.ts`, `store.ts`, `TabStrip.tsx` |
| Filer 数据源 | SSH 但 SFTP 不支持或未连接时拒绝回退本地；offline 明确提示；文件会话强制隐藏 Filer；远端目录不可信需校验文件名/符号链接 | `FilerPanel.tsx`, `fileSelection.ts` |
| Filer 批量传输 | 预检全部冲突后再开始，避免半途失败；符号链接/类型冲突阻断，重名同类型一次 Replace/Merge 确认；mac/win 大小写折叠；上传前重新列目标目录 | `fileSelection.ts`, `FilerPanel.tsx:423-742` |
| 拖放 | 拖出阈值 5px；自身拖出路径不重复上传；Windows 坐标除 dpr；macOS 使用 promised file + `finishPromisedFile`；Win/Linux staging 下载在取消时中止；失焦清理 | `FilerPanel.tsx:742-1050` |
| 删除 | 递归删除带进度；失败项汇总后仍刷新；部分成功/取消也 reload；删除进度按项计；快速单文件可省略 footer | `FilerPanel.tsx:1071-1180` |
| 远程编辑 | 先尝试复用后端已授权本地副本，否则下载并 watch 自动回写；复用按 session/path 校验；打开失败保留错误提示 | `FilerPanel.tsx:1180-1268`, `api.ts` |
| Sender 发送 | 每会话并行、逐行等提示符或 30s 超时、行间 100ms；tmux 发到活动 pane；busy/非连接跳过；`Stop` 中断等待；同一时刻仅一个发送/定时任务 | `senderSend.ts`, `senderUnits.ts`, `SenderPanel.tsx` |
| Sender 定时 | 首轮立即发送；`current` 固定起始会话、`all` 每轮重算已连接非文件会话；会话消失/达到次数自动停止；every 1–86400、times 0–100000；持久化上次设置 | `senderSchedule.ts` |
| Sender 库 | 上限 1000、分页 24；名称 ≤80 去换行；作用域链 global→kind→group→profile；8 色标签主题自适应；导入后 `libraryVersion` 刷新并退出失效编辑 | `SenderPanel.tsx`, `senderScope.ts`, `senderColors.ts` |
| FtpPane | 双栏独立 `FileBrowser`；切换标签保留目录与传输状态（generation 防过期响应）；批量冲突一次确认；非 UTF-8 目录友好报错；卸载取消传输 | `FtpPane.tsx`, `fileSelection.ts` |
| 主题/背景 | 四套主题同时切换 CSS、xterm、查找与语义调色板、启动底色；透明仅在无兼容模式且 opacity<100；背景图 URL 从后端字节生成并回收；文件丢失自动清空设置；兼容模式关闭背景/WebGL/闪烁/部分 CSS | `src/App.tsx:277-371`, `terminal.ts`, `styles.css` |
| 对话框 | 捕获阶段 keydown 阻止全局快捷键；表单点击背景只闪烁；确认类点击背景取消；`UpdateDialog` 下载/安装不可关闭；默认焦点见 §3；Portal 3 个对话框避免 backdrop-filter 包含块问题；原生窗口关闭需确认 | 各 dialog 与 `src/App.tsx` |
| 原生/数据安全 | 数据文件永不含密码/passphrase；导入同 id 仅在 host/user/protocol/auth 未变时保留密钥；导出强制 `.edgeterm`；重置删除背景副本；便携版更新只打开 releases 页面；未捕获错误最多留 10 条随崩溃报告复制 | `dataTransfer.ts`, `store.ts`, `updater.ts`, `crashReport.ts` |
| tmux | 控制模式流解析；pane 映射虚拟控制器；`restoreTmuxPane` 恢复历史/模式；layout-change 先 setRemoteSize 再喂输出；transfer active 时字节直通；`%exit` 清理客户端；dispose 停止刷新 | `tmux.ts`, `tmuxProtocol.ts`, `tmuxClient.ts` |
| 国际化 | 英文原文为 key，缺失回退英文；`<html lang>` 同步；语言只在显式选择后持久化；菜单显示自治名；占位符插值键一致性测试 | `i18n.ts`, `locales/zh-CN.ts` |

### 13.2 GPUI parity checklist

下表把前端行为映射为 GPUI 移植时的验收项；本次仅完成只读分析，状态列 `[ ]` 留待 GPUI 实现与测试时逐项勾选，“验证要点 / 注意”列出易漏点。

| 领域 | Parity 项 | 验证要点 / 注意 | 状态 |
| --- | --- | --- | --- |
| 壳/窗口 | 自定义 `MenuBar` 与 Win/Linux 自绘窗口按钮；macOS 标题栏拖拽区与红绿灯留白 | 拖拽阈值 4px；最大化/还原/全屏状态同步；关窗经 `quitConfirm` + live 标签判断 | [ ] |
| 启动 | 主窗口隐藏启动、前端就绪后显示；Windows 等两帧 `finishMainWindow`；启动恢复警告原生提示 | 恢复警告非空时弹窗；字体/主题/背景首帧应用避免闪烁 | [ ] |
| 停靠布局 | 三面板 `sessions/filer/sender` × `left/right/bottom`；默认 left/right/bottom 与默认可见性；隐藏保留原槽；拖动重停靠与 25% 边缘停靠；槽最小 72px；侧栏 150–720，底栏 80–600（仅展开 Sender 120–600）；Sender 折叠 42px；文件会话强制隐藏 Filer | `panelDock` 规范化（未知丢弃/去重/补缺）；仅非默认存 localStorage；拖动阈值 4px；UI 状态与持久化一致 | [ ] |
| 菜单 | Session/Edit/Search/View/Help 全部条目、动态 check/radio/disabled、快捷键标签动态更新、`Panel Layout` 与主题/语言单选、更新、导入导出、重置 | 菜单条目和禁用逻辑对齐 §2.1；快捷键改绑后菜单文案同步 | [ ] |
| 快捷键 | 17 个可重绑命令的平台默认与冲突校验、固定 ⌘1–9/Alt+1–9、录制对话框、仅存 overrides、捕获阶段/输入框忽略规则 | 物理键 `code` 与字符兼容；mac 保留 ⌘X/Q/H/M；Remove shortcut；冲突自动从旧命令移除并提示 | [ ] |
| 快捷键分发 | 终端内 copy/paste/selectAll 本地执行；其他交全局；Alt+方向键/^H Backspace/锁定 Enter/补全与查找键；mac 旧 ⌘C/V/A 吞掉 | 无选区纯 Ctrl+C 放行；纯 Ctrl/Alt+字母不拦截；列表/对话框/文件/Sender 键行为 | [ ] |
| 工作区/标签 | 分割树比例布局、120px 最小窗格、扁平绝对定位保活会话、空状态与 New Session、窗格聚焦与活动标签、标签编号/序号、拖拽排序与跨窗格拆分/合并、溢出滚动与 All sessions | 移动标签不重建 xterm/FtpPane；空窗格收拢与焦点移交；标签右键菜单全项；批量关闭确认 | [~] 已实现分割布局、标签拖拽排序与跨窗格拆分/合并、标签右键菜单全项、批量关闭确认、溢出横向滚动（滚轮/左右按钮/拖拽边缘自动滚动/All sessions 列表）与活动标签自动滚入视野；标签活动粒子动画已补齐（运行流光线/粒子、完成态底色与爆散） |
| 状态信息 | 明确无全局状态栏；Filer footer、FtpPane footer、终端 transfer notice、标签活动/未读提示、面板 tooltip | （可选新增统一状态栏需单列需求）局部 footer 随传输/选区/错误切换 | [ ] |
| 主题/视觉 | 四套主题 CSS 变量（dark/light/serialx-dark/serialx-light）；xterm ITheme、查找高亮、语义调色板、box-shadow/尺寸；`color-scheme` | 主题切换同时更新 CSS、所有终端、背景/表面色、语义重着色；serialX 两主题用 serialxHighlight 而非 WindTerm 语义 | [ ] |
| 外观设置 | Display Settings 对话框全部字段与范围（字号 9–18/8–32、scrollback 0–1,000,000、光标样式/闪烁、字体候选与回退、背景图格式/透明度 0–100/填充方式、兼容模式） | 首次设背景图 opacity 100→85；清空/替换/取消删除临时副本；字体探测与 Nerd 符号回退；Apply/Cancel/Reset | [~] 已实现字段/范围/Apply/Cancel/Reset/背景图首次 85 与替换删除；Nerd 符号回退（终端字体 fallback，最多 2 个系统符号字体）已补齐 |
| 背景/兼容 | 背景图 blob 读取与回收、丢失自动清空设置；兼容模式 DOM 渲染、关闭背景/透明/闪烁/部分 CSS，并持久启动配置 | 兼容模式强制不透明；失败提示错误；切换时更新已存在控制器 | [~] 已实现背景图渲染/透明度/适配、兼容模式关闭背景/闪烁/强制不透明与持久化；背景副本丢失自动清空设置已补齐 |
| 对话框/覆盖层 | 模态结构、键盘捕获、Enter/Esc/默认焦点、背景点击（表单闪烁/确认取消）、Portal 问题、拖动标题栏；非模态 ContextMenu/ComboBox/SearchOverlay/PanelDropOverlay | 关闭/退出 prompt 互斥；UpdateDialog 下载/安装不可 dismiss；HostKey 默认 Cancel；DeleteEntry 按钮焦点 Enter 特殊处理 | [~] 已实现 Enter/Esc/默认焦点（HostKey 默认 Cancel、PasteWarning 支持不再警告、Update 忽略 Esc）、背景点击（确认类取消/表单闪烁）与标题栏拖动；Update 下载/安装阶段与 DeleteEntry 特殊焦点待补 |
| Session 面板 | 内建 Local Shell；四个分区与组/会话树；过滤；电源按钮随活动标签；profile/group/kind 菜单；复制/移动到分组/删除统计关联 Sender 命令；组递归删除确认；OpenSSH 导入入口 | 组共享类别 ssh/ftp；排序与折叠规则；删除/移动失败处理；新建组展开祖先 | [ ] |
| SessionDialog | 四协议卡与子切换、默认端口联动；公共/各类型字段；认证三选；跳板机环检测与缺失项；legacyCompat 联动 autoSftp；serial 校验；可录制目录；normalized/validate；Save vs Connect 流程；默认复选框即时持久化；失败保留对话框显示错误 | 密码/口令不回显；SSH/SFTP 跳板链闭环排除；Telnet 凭据与明文提示；locale 正则；baud 整数范围；录制字段仅非文件会话；Connect 失败定位 error tab 消息 | [ ] |
| Filer 面板 | 源判定与 offline 不回退；面板头/工具栏/路径栏/列显示阈值与排序；FileIcon/tooltip；选择、type-to-select、右键菜单；新建文件/文件夹；打开/Open With 最近列表；下载/上传/批量冲突预检；本地拖入/拖出（platform 分支）；远程编辑 watch；删除进度与 footer | 符号链接/类型冲突阻断；mac/win 折叠大小写；staged 下载取消；自身拖出过滤；路径输入/Esc；错误与空白菜单 | [~] 已实现选择/type-to-select/自然排序/批量冲突预检与替换确认/Open With 最近列表、material-icon-theme 图标、行 tooltip、路径栏就地编辑与 footer 进度；拖入拖出、远端暂存拖出（大文件等待暂存落盘、松手取消）、远程编辑 watch 与远端 Open With（复用编辑副本+进度+回写监视）已补齐 |
| FtpPane | 双栏 FileBrowser、路径/工具栏、Home/Parent/Refresh、新建/重命名/删除、多选上传/下载、batchCollisions、传输状态与 footer、离线/错误状态、请求 generation | 非 UTF-8 目录错误友好；切换标签保留状态；卸载取消传输；原生 prompt/ask | [~] 已实现双栏 FileBrowser、路径/工具栏、Home/Parent/Refresh、新建/重命名/删除、多选上传/下载、batchCollisions、FtpPane/Filer footer 传输进度条与取消、离线/错误状态；非 UTF-8 目录错误友好、切换标签保留状态、卸载取消传输均已补齐；prompt/ask 以应用内对话框实现 |
| Sender | 紧凑/展开布局、Quickbar 标签横向滚动与右键、More 搜索菜单、Ending/Target、compose 键盘、保存/更新与 scope picker、1000 上限/24 分页、8 色标签与主题色、库刷新清理编辑 | Enter/Shift+Enter/Esc/IME；Save level 记忆；作用域链过滤；导入后 libraryVersion | [~] 已实现紧凑/展开布局、Quickbar 横向滚动与右键菜单、More 搜索菜单、Ending/Target、compose 键盘、保存/更新与 scope picker、1000 上限/24 分页、8 色标签与主题色、库刷新清理编辑；Save level 记忆、IME 提交/组合态按键保护/内联 preedit 文本与导入后刷新库并退出失效编辑已补齐 |
| Sender 发送/定时 | 多会话并行逐行发送、提示符或 30s 超时、100ms 间隔、tmux 活动 pane、busy 跳过、停止；首轮立即发送、every/times 范围与持久化、current/all 区别、会话消失自动停 | 同刻仅一个发送/定时；目标 tab 关闭清理；无目标/错误提示；`Stop repeat`/`Stop sending` 状态 | [~] 已实现按行拆分并行逐行发送、提示符或 30s 超时、100ms 间隔、busy 跳过、停止、首轮立即发送、every/times 与 current/all、会话消失自动停；tmux 活动 pane 已通过统一输入路由接入，tmux cwd 优先已补齐（活动窗格 display-message） |
| 终端渲染 | xterm 6 + Fit/Unicode11/WebLinks/WebGL（LRU 6、失败回退 DOM、2s 恢复、60s 最多 3 次）；兼容模式强制 DOM；fit 10 帧重试与 resize 同步；主题/背景透明；gutter（off/line/time/both，alt 隐藏，光标行）；IME 修补 | 多标签内存与资源回收；tmux 延迟 resize；锁定光标隐藏；清屏清理语义缓存；滚动条 3s idle 隐藏 | [~] 已实现 vt100 渲染、主题/背景透明、gutter、IME 预编辑叠加与 EntityInputHandler 提交/自定义字段内联 preedit/Enter·Esc 防误发、WindTerm 语义着色（提示符/路径/URL/日期/日志级别/权限/差异带/括号配色与行带缓存）、serialX 双主题专用语义引擎（有序模式认领、命名组拆分、药丸/下划线、无行带）；滚动条已实现（点击/拖动）；WebGL、3s idle 自动隐藏未移植 |
| 终端输入/剪贴板 | 输入重试 20/60/150ms 与一次 busy 通知；粘贴警告 2048/多行/控制符与 strip；确认/取消焦点归还；copyOnSelect 平台默认；右键策略 mac 固定 menu；OSC 52 ask/allow/deny 与每会话免问、预览 6×120、查询不泄露 | 粘贴对话框“不再警告”写设置；OSC 52 允许后 `allowProgramClipboard`；`onData` 走编码/后端；输入法期间 Enter 不误发 | [~] 已实现粘贴警告（含“不再警告”写设置）/控制符/OSC 52 ask·allow·deny 与每会话免问、输入法期间 Enter 不误发；输入重试与 copyOnSelect/右键策略待核对 |
| 查找 | SearchOverlay 全行为：初始单行选区、保留前三选项不保留 inSelection、无选区 “No selection”、`1000+`/`No results`/`Invalid regex`、增量、Enter/Shift+Enter、Alt+C/W/R/L（mac ⌥⌘）、Esc 焦点回归、切标签清高亮、只活动窗格上方、文件会话隐藏 | 窗口级快捷键忽略 input，由组件模拟 Find/FindNext；scope 高亮与匹配装饰 colors | [~] 已实现完整缓冲区（含 scrollback）查找引擎与纯匹配单测、Match Case/Whole Word/Regex/Find in Selection、1000 上限与 1000+/No results/No selection/Invalid regex 状态、当前匹配滚动/选区、Enter/Shift+Enter/FindNext/Alt 快捷键、覆盖层四开关与上/下/关闭按钮、切标签清高亮、200ms 输出静默刷新、输入框选中替换与粘贴；软换行逻辑行合并、输入框全选视觉高亮、scope 随 scrollback 裁剪的精确跟踪仍为近似 |
| 终端集成 | OSC 7/1337/9 cwd 解析与 revealCwd 平台/主机校验；OSC 133 A/B/C/D 与提示符/数据库/设备识别；历史/建议（150ms、8 候选、5000 上限、Shift+Delete、无满足最小长度不弹）；AI CLI 识别与 2s 静默、未读 complete；编码/Locale/^H；命令活动粒子 | 本地/SSH/reveal 回退顺序；tmux cwd 优先；Windows `/C:/` 转 `C:\`；AI 命令包装识别；suggestions 关闭时不捕获 | [~] 已实现 OSC cwd/133、提示符/REPL/设备识别、历史建议引擎与弹窗、AI CLI 识别与 2s 静默回合/未读 complete、活动状态；tmux cwd 优先已补齐（活动窗格 display-message） |
| 传输协议 | XMODEM（128/CRC/1K、timing、10 错误重试、短尾 896、CE 取消序列、分块文件 I/O）；ZMODEM（zmodem-js Sentry、1MiB flush、30s 确认、to_terminal 抑制握手字节、逐 offer 保存、保留名/大小校验、取消/dispose）；transfer notice active 常驻/success 4500/error 7000；Session 菜单四项 | 传输期间终端输入锁定/字节路由；单标签单传输；取消清理句柄；用户显式启动；失败/成功通知与取消 | [~] XMODEM 引擎（含 10 项内存互测）与控制器、ZMODEM 基于 `zmodem2` 状态机（握手检测、逐 offer 保存、保留名清洗、取消/dispose、输入锁定/字节路由）、transfer notice 与 Session 菜单四项已实现；多文件发送用单个路径框以 `;`/换行分隔，ZMODEM 无独立 30s 确认计时（由状态机超时重发） |
| tmux | 控制模式协议/布局解析、pane 虚拟控制器与终端状态恢复、窗口/窗格 snapshot、key 输入到活动 pane、splitRight/splitDown 走 tmux、revealCwd 取 tmux cwd、%exit/dispose 清理、layout-change 顺序 | `restoreTmuxPane` 模式完整（alt screen、鼠标、bracketed paste、scroll region）；transfer active 字节直通；订阅刷新节流 | [~] 已接入 `tmuxProtocol`/`tmuxClient`：DCS 流解析、pane 终端与 capture-pane 恢复、窗口/窗格工作区渲染、窗口切换/新建/拆分/关闭/分离、活动 pane 输入路由、resize、layout-change 与 %exit/dispose 清理；恢复已完整覆盖普通屏历史/alt screen/光标与输入模式/滚动区域/鼠标/括号粘贴（batch 查询 + pending 输出），tmux cwd 优先已补齐（活动窗格 display-message） |
| 导入导出/更新 | `.edgeterm` 容器与强制扩展名、会话导入摘要确认与同 id 合并规则/密钥规则、设置导入仅要求 settings 对象且逐字段校验、OpenSSH config 预览/去重/分组、导出失败/导入失败原生提示；更新状态机、1500ms 静默检查、20s 超时、并发共享、80ms 进度节流、portable 打开发布页、下载/安装不可关闭、relaunch | 数据文件不含密码；导入后 `loadProfiles` + `bumpSenderLibrary`；设置导入不改会话；便携版不运行 NSIS；卸载关闭 update | [~] 导入导出已对齐；更新已实现版本比较、1500ms 静默检查、20s 超时与发布页对话框；下载/替换二进制/重启已补齐，`.deb`（pkexec/sudo/dpkg）、`.msi`（msiexec passive）与 `.AppImage`（替换 $APPIMAGE）安装已补齐 |
| 崩溃/错误 | 全局 error/unhandledrejection 记录最近 10 条；ErrorBoundary 整屏崩溃页、复制 `describeCrash` 报告、Retry/Close（Win/Linux 唯一关闭出口）；不可打印 error 安全处理 | 安装/卸载全局处理器；崩溃页 `role=alert`；复制反馈 Copied/Failed；再次渲染异常仍由边界兜底 | [~] 已实现 panic hook 生成 crash-report.txt、整屏崩溃页（报告内容/保存路径/Retry/Close）、最近 10 条错误记录随报告附带与复制反馈；崩溃页 `role=alert` 与再次渲染异常兜底未移植 |
| 字体/i18n/工具 | 字体栈（用户字体 + 系统等宽 Linux 优先 + 最多 2 个 Nerd 符号回退）、canvas 探测、字体候选保留未安装项；i18n 英文为键、缺失回退英文、`<html lang>` 同步、zh-CN 词典完整；overflow tooltip 仅溢出显示；原生对话框前 `showPointer()`；ContextMenu/ComboBox 键盘与定位 | 新增界面文本须补 zh-CN 并保持占位符一致；主题背景图/字体验证时空值清理；Windows 文件对话框扩展名补全 | [~] 已应用面板/终端字体与字号、系统字体探测、补齐 GPUI 源码引用的全部 zh-CN 键；字体栈/Nerd 符号回退已补齐（终端字体，最多 2 个系统符号字体） |
