# 资源监控卡片样式对齐整改方案

> 参考实现：`/home/UNIS/nyaterm-main`（`crates/nyaterm-remote-monitor-gpui` + `crates/nyaterm-ui` + `gpui-kit`）
> 目标实现：`/home/UNIS/EdgeTerm`（`crates/edgeterm-gpui/src/monitor/ui.rs`）
> 日期：2026-12-29
> 范围：仅资源监控面板（system / cpu / memory / disk / network 五张卡片）的视觉与交互对齐；不改协议层、不改主题体系。

---

## 1. 结论摘要

EdgeTerm 的 `monitor/ui.rs` 已经移植了参考实现的骨架（section card 容器、56px 圆环、5px 进度条、两列信息网格、阈值着色），但和 nyaterm 的实现相比仍有系统性的样式偏差，主要集中在 5 个方面：

1. **排版阶梯整体偏小**：参考实现用 rem 阶梯 `11 / 12 / 13 / 14`，EdgeTerm 用的是 `10 / 11 / 12 / 13`（`FS_MICRO` 与 `FS_COMPACT` 各小 1–2px）。
2. **卡片标题缺图标、卡片 action 被降级为纯文本**：参考实现的每张卡片标题行是 `14px mono_icon + 12px 中等标题 + 右侧真实控件（折叠按钮 / 设备选择器）`；EdgeTerm 把 action 画成 `fg_dim` 文本（如 `"4 cores"`、`"3 mounts"`）。
3. **颜色 token 错位**：卡片底色用了 `bg_panel_alt`（参考为 `palette.bg`）、圆环缺少 `surface` 外圈底色、网络指标 tile 用了带边框的 `bg_field`（参考为无边框 `surface` + `p_2`）、高负载阈值色用 `theme.red`（参考为 `#fb7185`）。
4. **缺少组件语义与数据字段**：折叠（collapsible）、逐核行列表、load badge、metric chip、接口速率表、tooltip、数据图表，以及 load average / 内存 available-cached-buffers-swap / 网络速率历史等字段都还没有。
5. **信息架构不一致**：卡片顺序（参考：system → cpu → memory → network → disk）、空态（参考是带图标的居中空面板）、错误/提示文案样式不一致。

关于 gpui-kit：**参考实现并不直接依赖 gpui-kit**，而是通过 `nyaterm-ui` 封装边界间接使用（按钮、下拉、折叠、提示、气泡、滚动条、图标、图表绘制、主题桥接）。gpui-kit 固定到 nyaterm 的 GPUI fork（`Cargo.toml:114-116`，`rev = c29fbac7`），而 EdgeTerm 使用 crates.io 的 `gpui 0.3` + `gpui_platform 0.3`，**无法直接引入**。因此本方案选择「视觉与交互等价复刻，不新增 gpui-kit 依赖」，用裸 gpui 原语实现同规格控件。

---

## 2. 参考实现拆解

### 2.1 文件地图

| 关注点 | 参考位置 | 说明 |
| --- | --- | --- |
| 面板根布局 | `crates/nyaterm-remote-monitor-gpui/src/stats_view.rs:72-157` | `p(10)` + `gap_2` + 卡片顺序 + 错误提示 + 自绘滚动条 |
| 卡片容器 | `stats_view.rs:1616-1647` | `resource_section_card(_with_action)` |
| 信息单元 | `stats_view.rs:1649-1671` | `resource_info_cell`（42 字符截断） |
| 圆环仪表 | `stats_view.rs:1690-1720` + `crates/nyaterm-ui/src/plot.rs:155-215` | `resource_ring_gauge` + `NyaRingGauge` |
| 负载徽标 | `stats_view.rs:1722-1752` | `resource_load_badge` |
| 指标 chip | `stats_view.rs:1754-1777` | `resource_metric_chip` |
| 折叠开关 | `stats_view.rs:1787-1813` | `resource_details_toggle`（Ghost 按钮） |
| 逐核行 | `stats_view.rs:1912-1946` | `cpu_core_row`（dot + bar + percent） |
| 内存明细 | `stats_view.rs:1835-1895` | Free/Buffers/Shared/Swap 行 + swap 进度条 |
| 卡片实现 | `stats_view/system.rs`、`cpu.rs`、`memory.rs`、`disk.rs`、`network.rs`、`history_chart.rs` | 五张卡片 + 趋势图表 |
| 阈值色 / 进度条 | `crates/nyaterm-ui/src/presentation.rs:171-198` | `resource_progress_bar` / `resource_progress_color` |
| 字体阶梯 | `crates/nyaterm-ui/src/typography.rs:15-52` | `UI_MICRO/CAPTION/COMPACT/BODY` |
| 图标 | `crates/nyaterm-ui/src/icons/render.rs:18-32` | `mono_icon`（SVG alpha mask 着色） |
| 空面板 | `crates/nyaterm-ui/src/widgets.rs:158-196` | `empty_panel_with_icon` |
| 主题 token | `crates/nyaterm-ui/src/theme.rs` | `ThemePalette` |

### 2.2 视觉规范（直接可执行的规格）

| 元素 | 规格 |
| --- | --- |
| 面板滚动区 | `p(px 10))`、`flex col`、`gap_2`，卡片按 system→cpu→memory→network→disk 排列 |
| 卡片容器 | `rounded_md`、`border_1`（`border`）、底色 `bg`、`px_3`、`py(10)`、`gap_2` |
| 卡片标题行 | `flex items-center gap_2`：`mono_icon 14px`（`text_muted`）+ 标题（`12px`、`MEDIUM`、`text`）+ 可选 action |
| 信息单元（system） | 标签 `11px`（`text_dimmed`）；值 `13px` 代码字体、`600` 字重、`text`，超长截断到 42 字符 |
| 两列网格 | `grid cols 2`、`gap_x_3`、`gap_y_1`；右列右对齐 |
| 圆环 | 外框 `56×56`、`rounded_full`、底色 `surface`；环宽 `5px`（外半径 27.5 / 内半径 22.5）、轨道 `border`、进度 `usage_color`；居中标签 `13px` 代码字体 `MEDIUM`，按占用率着色 |
| 进度条 | 高 `5px`、轨道 `border`、圆角 `sm`、填充按阈值：`>=0.9 → #fb7185`，`>=0.7 → warning`，否则 `primary` |
| 负载徽标 | `rounded_md`、`border_1`、`bg input`、`px_2 py(6)`、居中；值 `13px` 代码字体 `MEDIUM`；标签 `11px` `text_dimmed`、`mt(2)` |
| 指标 chip | `flex row gap_1`：标签 `11px text_dimmed` + 值 `12px` 代码字体 `text_muted` |
| 磁盘行 | 行间 `pt_2/pb_2` + 底部分隔线 `border`；挂载点 `13px` 代码 `600` 截断 42；百分比 `13px` 代码 `MEDIUM` 阈值色；底部 `总容量（11px dimmed） + Available chip` |
| 网络指标 tile | `rounded_md`、无边框、`bg surface`、`p_2`、`gap_1`；标签行 = `11px` 箭头图标（RX `#3b82f6` / TX `#22c55e`）+ `11px text_muted`；值 `13px`（`UI_COMPACT`）代码 `MEDIUM` 同色 |
| 圆环旁标签（Avg Usage / RAM） | `12px`（`UI_CAPTION`）、`text_muted`；对应值 `13px` 代码 `MEDIUM`、阈值色 |
| 网络接口表 | 表头 `11px text_muted`（接口 `flex_1` / `↓ RX 72px` / `↑ TX 72px`）；行高 `24px`、`12px`；选中行 `bg surface` + `600`；名称 `ellipsis` + tooltip；速率右对齐代码字体着色；超过 5 行限高滚动 |
| 折叠开关 | 幽灵按钮：高 `24px`、`12px`、`text_muted`、chevron 图标（展开 `chevron-down`，折叠 `chevron-right`） |
| 空/加载面板 | 铺满居中、`gap_2`、`px_4`：`24px` 图标（`text_dimmed`）+ `14px` 文案（`text_muted`） |
| 错误提示 | 滚动区顶部一行 `12px` `text_muted` 提示（如「网络刷新失败」） |

### 2.3 交互语义

- **逐核详情**：仅当 `per_core` 非空时出现折叠开关；展开后逐行 `cpu{i}` + 彩色圆点 + 进度条 + 百分比（宽列固定 `2.75rem / 3rem`）。
- **负载徽标**：非趋势模式下 `grid cols 3` 展示 load 1/5/15。
- **内存明细**：开关展开 Free/Buffers/Shared/Swap 四行，swap 有可用总量时追加进度条；`swap_total == 0` 显示「已禁用」。
- **磁盘**：`N mounts` 折叠列表；每行百分比与进度条；底部总容量 + Available chip。
- **网络**：接口折叠列表（默认收起）；接口列表可滚动、悬停 tooltip 说明采样/计数器重置/中断等状态。
- **趋势模式**（`is_trend()`）：CPU/内存/磁盘卡片由圆环切换为折线图；网络卡片显示 RX/TX 双线图 + 峰值提示；卡片头出现设备选择器（磁盘/网卡）。EdgeTerm 当前没有趋势模式，属于可选扩展。

### 2.4 gpui-kit 的角色与对应策略

nyaterm 的架构约定（`nyaterm-main/AGENTS.md:155,294-295`）是：业务 crate 不直接依赖 gpui-kit，统一经 `nyaterm-ui` 暴露组件 API。gpui-kit 在监控卡片中的实际使用如下：

| 参考功能 | gpui-kit 来源 | EdgeTerm 现状 | 整改策略 |
| --- | --- | --- | --- |
| 折叠按钮 `resource_details_toggle` | `gpui_kit::component::button::{Button, ButtonVariants}` + `Disableable / Icon / Selectable / Sizable`（经 `nyaterm-ui::NyaButton`） | 无按钮组件，action 为纯文本 | 裸 gpui 可点击 `div`（id + `cursor_pointer` + hover 变色 + chevron SVG），规格见 2.2 |
| 磁盘/网卡选择器 | `gpui_kit::component::select`（经 `NyaSelect/NyaSelectState`，`appearance(false)`，`120×32`） | 无 | 非趋势模式下不需要；未来做趋势模式再实现轻量选择器 |
| 折叠容器 | `gpui_kit::component::collapsible::Collapsible`（`NyaCollapsible`） | 无 | `when(expanded, ...)` 条件渲染即可，样式按 2.2 |
| 悬停提示 | `gpui_kit::component::tooltip`（`NyaTooltip`） | 已有 `tip(text, theme)`（`src/ui.rs:166`） | 直接复用 `tip()` |
| 登录用户气泡 | `gpui_kit::component::popover`（`NyaPopover`，Bottom/End） | 无数据源 | 本轮不做 |
| 自绘滚动条 | `gpui_kit::component::scroll::ScrollableElement`（`.overflow_y_scrollbar()`） | `overflow_y_scroll` | 可接受；如需与参考一致再做自定义滚动条 |
| 圆环 / 折线图 | `gpui_kit::component::plot`（`IntoPlot / Plot / PathCaches / Arc / Line / ScaleLinear`） | 圆环用内联 SVG；无折线图 | 圆环保留 SVG 实现并修正几何（见 P0-4）；折线图列为 P3 |
| 单色图标 | `gpui-kit-assets` + `nyaterm-ui::icons::mono_icon` | 仅 `assets/ui/*.svg`（arrow/chevron 等），无卡片图标 | 新增 `assets/ui/` 图标并注册到 `ICON_FILES`（`src/file_icons.rs:6669`），加 `mono_icon` 辅助函数 |
| 主题桥接 | `gpui_kit::component::{Theme, ThemeTokens}`，`nyaterm-ui/src/theme_bridge.rs` | 自有 `Theme` 结构 | 不迁移；补一个高负载常量色并统一 token 映射（见附录 A） |
| 本地化 | `gpui_kit::component::locale` 与 `rust_i18n` 同步 | `t(lang, key)` + `locales/zh-CN.json` | 复用现有 i18n，新增 key 需补 `zh-CN.json` |

**不引入 gpui-kit 的原因**：gpui-kit 依赖 nyaterm 打过补丁的 GPUI fork（`Cargo.toml:114-116` 的 git 依赖与 `[patch]`），与 EdgeTerm 的 crates.io `gpui 0.3` 不同源；引入会迫使替换整个 GPUI 运行时，成本远高于按本方案在 `monitor/ui.rs` 内实现同名原语。

---

## 3. 现状与差距

现状文件：`crates/edgeterm-gpui/src/monitor/ui.rs`（754 行），数据模型 `monitor/stats.rs`，采集 `monitor/collector.rs`，远程采集 `monitor/remote.rs`。

### 3.1 已对齐的部分

- `section_card` 的尺寸（`px_3 / py(10) / gap_2`）、圆角、边框、标题字号与字重。
- 圆环尺寸 56px、标签 13px、进度条高度 5px 与轨道色。
- 信息单元「上标签、下代码字体加粗值」的结构。
- 磁盘行分隔线、挂载点与百分比的排布。
- 网络 RX/TX 配色常量（`0x3b82f6` / `0x22c55e`）与格式函数（bytes / 速率 2-1-0 位小数）与参考一致。
- CPU 平均使用率（1 位小数）与圆环百分比（0 位小数）的取值口径。

### 3.2 差距清单（按优先级）

#### P0 — 纯视觉对齐（无数据结构变更）

| # | 差距 | 当前（EdgeTerm） | 参考规格 | 位置 |
| --- | --- | --- | --- | --- |
| P0-1 | 字号阶梯偏小 | `FS_MICRO=10`、`FS_COMPACT=11`、`FS_CAPTION=12` | 11 / 13 / 12（`0.6875 / 0.8125 / 0.75rem` @16px） | `ui.rs:16-19` |
| P0-2 | 代码字体族 | `"Cascadia Mono, Consolas, Courier New, monospace"` | 平台分支：Unix `"JetBrains Mono"`，Windows `"Consolas"`（`presentation.rs:666-672`） | `ui.rs:725` |
| P0-3 | 高负载色不对 | `theme.red`（`0xf85149`） | `#fb7185`；`>=0.7` 用 warning（`theme.yellow`），否则 `theme.accent`（`primary`） | `ui.rs:657-665, 582-598` |
| P0-4 | 卡片缺标题图标 | 无图标 | 14px `mono_icon` + `text_muted` | `ui.rs:465-509` |
| P0-5 | 卡片底色 | `bg_panel_alt`（`theme.surface(bg_panel_alt, has_backdrop)`） | `palette.bg`（EdgeTerm 对应 `bg_panel`） | `ui.rs:476` |
| P0-6 | 圆环无外圈底色 | 只有 SVG 与标签 | `rounded_full` + `bg surface`（EdgeTerm 对应 `bg_panel_alt`） | `ui.rs:511-537` |
| P0-7 | 圆环几何 | `r=24, stroke=4` | 中心半径 25、环宽 5（外 27.5 / 内 22.5） | `ui.rs:539-580` |
| P0-8 | 网络 tile 式样 | 带边框、`bg_field`、`px_2 py(6)`、纯文本 `↓ Receive` | 无边框 `surface`（`bg_panel_alt`）、`p_2`、`11px` 箭头图标 + 标签 `text_muted`、值 `13px` compact | `ui.rs:621-655` |
| P0-9 | 卡片顺序 | system→cpu→memory→disk→network | system→cpu→memory→network→disk | `ui.rs:44-56` |
| P0-10 | 空/加载态 | 居中 `12px` 文本 `fg_faint` | 24px 图标 + `14px` `text_muted`、`gap_2`、`px_4`、`line_height 1.25rem` | `ui.rs:33-42` |
| P0-11 | 信息单元未截断 | 仅 `overflow_hidden` | 42 字符截断（长 OS 串/主机名防撑破） | `ui.rs:600-619` |
| P0-12 | 错误/提示文案 | `theme.red`、无固定位置 | 滚动区顶部一行 `12px` `text_muted` | `ui.rs:78-97` |
| P0-13 | 圆环旁标签字号偏小 | CPU「Avg Usage」、内存「RAM」用 `FS_MICRO`（10px） | 参考用 `UI_CAPTION`（12px）、`text_muted`（`cpu.rs:92-99`、`memory.rs:86-92`） | `ui.rs:168-175, 251-258` |

#### P1 — 结构与交互对齐（现有数据可完成）

| # | 差距 | 参考规格 | 说明 |
| --- | --- | --- | --- |
| P1-1 | 卡片 action 为纯文本，不可交互 | 标题行右侧放真实控件 | `section_card` 改为 `Option<AnyElement>`；新增折叠开关原语 |
| P1-2 | CPU 无逐核折叠列表 | 折叠开关 + 逐核行（dot + bar + percent） | 现有 `per_core` 可直接用；替换现在常驻的迷你条带 |
| P1-3 | CPU 无 load 徽标 | 三列网格 1/5/15 负载 | 依赖 P2 数据字段（`load_average`） |
| P1-4 | 磁盘底部格式 | `总容量 + Available chip` | 由 `total_gb - used_gb` 可算出 available，无需等 P2 |
| P1-5 | 磁盘卡 action 成了纯文本 `N mounts`；空列表整卡被隐藏 | 非趋势模式下参考**没有**卡片 action，直接平铺磁盘行（`disk.rs:28-31`）；空列表行内显示 `-`（`resource_empty_value`）；折叠开关与选择器只在趋势模式出现（属 P3） | 去掉磁盘卡 action；空列表时渲染 `-` 占位 |
| P1-6 | 网络接口为平铺拼接行 | 表头 + 24px 行 + 列宽 72px + 选中态 + tooltip + 5 行限高滚动 | 速率由历史采样计算，现有逻辑可复用；折叠开关复用 P1-1 |
| P1-7 | 系统卡回落值/uptime 格式 | 主机名回落 `remote`；天数用「N days」；<1 天用 h/m | 调整 `format_duration` 与文案 |
| P1-8 | 缺少 tooltip | 接口名、登录会话等悬停说明 | 复用 `src/ui.rs:166` 的 `tip()` |
| P1-9 | 面板签名 | 交互需要 `cx` | `render_monitor_panel(&self, theme, cx)`，调用点 `src/ui_dock.rs:23` |
| P1-10 | 新增文案未本地化 | 所有新增 key 需补 `locales/zh-CN.json` | 见附录 C |

#### P2 — 数据模型扩展（支持参考卡片的完整内容）

| # | 缺口 | 需新增字段 | 数据来源 |
| --- | --- | --- | --- |
| P2-1 | 无 load 1/5/15 | `CpuSnapshot.load_avg: (f32, f32, f32)` | 本地 `sysinfo::System::load_average()`（返回 `LoadAvg { one, five, fifteen }`）；远程 `/proc/loadavg` 前三列 |
| P2-2 | 内存只有 used/total | `available_mb / cached_mb / buffers_mb / shared_mb / swap_used_mb / swap_total_mb`（`Option<u64>`，未知为 `None`） | 本地 sysinfo 0.39 **只提供** `available_memory()/free_memory()/total_swap()/used_swap()`，没有 `cached()/buffers()/shared()`；Linux 需直接解析 `/proc/meminfo` 的 `MemAvailable/Cached/Buffers/Shmem/SwapTotal/SwapFree`，其它平台保持 `None`；远程脚本同样读 `/proc/meminfo` |
| P2-3 | 磁盘只有 used/total | `available_gb`（可由 `total-used` 推导，建议显式保存以匹配 df 口径） | 本地 `available_space()`；远程 `df -kP` 第 4 列 |
| P2-4 | 网络无速率状态/历史 | 速率从 `MonitorHistory` 推导即可，不强制落库；若要对齐「采样中 / 计数器重置 / 中断」，需在快照保留计数器状态 | 现有历史已足够渲染速率；状态提示可选 |
| P2-5 | 内存 chips / 明细 / swap 条、CPU 负载徽标 | 依赖 P2-1、P2-2 | 完成后在 UI 补齐；另注意参考的内存占用率口径是 `used / (used + available)`（`nyaterm-remote-ops/src/stats.rs:124-127`），EdgeTerm 目前是 `used / total`，要对齐需统一口径 |

#### P3 — 可选（与本轮「样式对齐」解耦）

- 趋势模式：圆环 ↔ 折线图切换（`NyaLinePlot` 等价物可用内联 SVG `polyline` 或 `canvas` 实现）、时间轴标签、`-N s/-N m` 刻度。
- 卡片头设备选择器（磁盘 / 网卡）与选中接口高亮。
- 登录用户弹出气泡。
- 自绘滚动条（参考在接口列表超过 5 行时出现）。
- 背景图下单色/透明表面策略：EdgeTerm 已有 `theme.surface(color, has_backdrop)`，本轮沿用，不新增参考里的 `transparent_surface` 概念。

---

## 4. 整改方案（分阶段任务）

### Phase 0：统一视觉 token 与原语（`monitor/ui.rs`）

1. **字号阶梯**：`FS_MICRO 10→11`、`FS_COMPACT 11→13`；`FS_CAPTION=12`、`FS_RING_LABEL=13` 保持不变。
2. **字符串/字体**：`mono_font()` 按参考的意图改为「优先使用已配置的等宽字体」；不要硬编码 `"JetBrains Mono"`（EdgeTerm 未内置该字体，缺失时会静默回退）。建议复用 `EdgeTermApp::terminal_font_family()` 或保留多级 fallback，仅把顺序调成与参考相近（见 6.3 风险）。
3. **阈值着色**：统一定义 `const CRITICAL: u32 = 0xfb7185;`，`usage_color()` 与进度条填充共用同一函数：`ratio >= 0.9 → CRITICAL; >= 0.7 → theme.yellow; else theme.accent`。删除 `resource_progress_bar` 里单独传 `color` 的分支，改为内部按 ratio 计算，避免「圆环与进度条不同色」。
4. **`mono_icon` 原语**：新增
   ```rust
   fn mono_icon(path: &'static str, color: u32, size: f32) -> gpui::Svg {
       gpui::svg().size(px(size)).flex_none().path(path).text_color(rgb(color))
   }
   ```
   并在 `assets/ui/` 新增卡片图标（system/server、cpu/resources、memory/processes、disk/storage、network），注册到 `src/file_icons.rs:6669` 的 `ICON_FILES`。
5. **卡片容器重构**：`section_card` 签名改为
   `fn section_card(theme, has_backdrop, icon: Option<&'static str>, title, action: Option<AnyElement>, body) -> Div`；
   标题行固定：可选 14px 图标（`fg_dim`）+ 标题（12px MEDIUM `fg`）+ action；底色从 `bg_panel_alt` 改为 `theme.surface(theme.bg_panel, has_backdrop)`。
6. **圆环**：外层补 `rounded_full` + `theme.surface(theme.bg_panel_alt, has_backdrop)`；SVG 参数改为 `cx=cy=28, r=25, stroke=5`；同步修改 `ring_svg_*` 三个测试（半圆断言改为 `A 25 25 0 0 1`）。
7. **信息单元**：新增 `truncate_chars(s, 42)`，文案超长截断并保留 `overflow_hidden`；标签色保持 `fg_faint`（对应参考 `text_dimmed`）。
8. **网络 tile**：去掉边框与 `bg_field`，改 `rounded_md + bg_panel_alt + p_2 + gap_1`；标签行改为 `mono_icon("ui/arrow-down.svg" / "ui/up.svg", color, 11.0) + 11px fg_dim 标签`；值 `13px` 代码 `MEDIUM` + 对应色。
   同时把 CPU「Avg Usage」/内存「RAM」标签从 `FS_MICRO` 调到 `FS_CAPTION`（12px）。
9. **面板根布局**：卡片顺序调整为 network 在 disk 之前；加载态改为居中空面板（24px 图标 + 14px `fg_dim`）；错误文案改为 `12px` `fg_dim`，置于滚动区顶部（保留 `theme.red` 仅用于致命错误，普通刷新失败用 muted）。
10. **i18n**：新增 key 同步写入 `locales/zh-CN.json`。

**验收（Phase 0）**：`cargo check -p edgeterm-gpui` 通过；`cargo test -p edgeterm-gpui`（含更新后的 `ring_svg` 测试）通过；静态比对 2.2 表格逐项打钩。

### Phase 1：卡片结构与交互（数据不变）

1. **折叠状态**：在 `MonitorState` 增加
   ```rust
   #[derive(Default)]
   pub struct MonitorExpanded {
       pub cpu_cores: bool,
       pub memory_details: bool,
       pub disks: bool,
       pub network_interfaces: bool,
   }
   ```
   切目标时重置；`render_monitor_panel` 接收 `cx: &mut Context<EdgeTermApp>`，调用点 `ui_dock.rs:23` 同步。
2. **折叠开关原语**：
   ```rust
   fn details_toggle(id, label, expanded, theme, on_click) -> Stateful<Div>
   // height 24, caption 12, fg_dim, hover -> fg; 左侧 chevron svg 12px
   ```
3. **CPU 卡片**：action 换成折叠开关 `"{n} cores"`（`per_core` 非空才显示）；展开后渲染逐核行列表（行高 22px；`cpu{i}` 宽 44px 右对齐 11px 代码 `fg_dim`；6px 彩色圆点；`flex_1` 进度条；百分比宽 48px 右对齐 11px 代码 `fg_dim`），移除现有常驻迷你条带；底部说明按参考改成 `"{cores}C"` 或 `"sampling"`。
4. **磁盘卡片**：`render_monitor_panel` 不再因 `disks.is_empty()` 跳过磁盘卡，空列表用 `-`（`fg_faint`）占位；action 改为折叠开关 `"{n} mounts"`；每行底部改为 `总容量（11px 代码 fg_faint）+ 指标 chip（Available / 可用容量）`。
5. **网络卡片**：接口区改为折叠开关（文案对齐参考：`Interface rates ({count})`）+ 表格表头 + 24px 行；行内 `↓ RX / ↑ TX` 各 `72px` 右对齐着色代码字体；名称 `flex_1 ellipsis` + `tip()` 悬停；接口数 > 5 时限高 `120px` 滚动；保留聚合 RX/TX 的两张 tile（P0-8 后）。
6. **系统卡片**：主机名兜底 `remote`（新增 i18n）；uptime 按参考：`>=1 天` 显示 `N days`，否则 `Xh Ym`。
7. **共享格式化**：`format_bytes / format_bps` 与参考逐字一致，保留；新增 `format_optional_percent_decimal`（已有 `format_optional_percent` 即 1 位小数，可直接复用）。

**验收（Phase 1）**：手动跑起应用，在 Monitor 面板确认展开/收起、hover 提示、超长挂载点/网卡名截断生效；`cargo test -p edgeterm-gpui` 通过。

### Phase 2：数据模型扩展与完整内容

1. `monitor/stats.rs`：`CpuSnapshot` 增加 `load_avg: (f32, f32, f32)`；`MemorySnapshot` 增加 `available_mb / cached_mb / buffers_mb / shared_mb / swap_used_mb / swap_total_mb`（`Option<u64>`，表示未知）；`DiskSnapshot` 增加 `available_gb: f64`。
2. `monitor/collector.rs`：补齐上述字段。`load_average()` 用 `sysinfo::System::load_average()`（返回 `LoadAvg`）；内存细分在 Linux 上解析 `/proc/meminfo`（sysinfo 0.39 无 `cached()/buffers()/shared()`），其它平台置 `None`。
3. `monitor/remote.rs`：脚本追加 `loadavg` 读取（`/proc/loadavg` 前三个字段）与 `/proc/meminfo` 的 `MemAvailable/Cached/Buffers/Shmem/SwapTotal/SwapFree`；`df -kP` 取第 4 列可用空间；解析器与单测同步更新。
4. UI：
   - CPU 卡片：非趋势部分的负载徽标 `grid cols 3`（1/5/15）。
   - 内存卡片：details 开关 + 明细行（Free/Buffers/Shared/Swap，未知显示 `—`）+ swap 可用时进度条；底部 chip 行 `Available / Cached`。
   - 内存圆环中心的百分比、进度条、used/total 文本保持与参考一致（参考对 `swap_total == Some(0)` 显示「已禁用」）。
5. 与后端解耦的纯函数（`usage_color`、`format_resource_*`、`truncate_chars`）补充单元测试。

**验收（Phase 2）**：本地与 SSH 会话下 Monitor 面板字段完整；`cargo test --workspace` 通过；`remote.rs` 解析测试覆盖缺失字段与 swap 禁用。

### Phase 3（可选）：趋势图表与选择器

- 在 `MonitorHistory` 上为 CPU/内存/网络构造时间序列（CPU/内存取百分比；网络取相邻采样差 / 间隔），用内联 SVG 折线绘制（轨道色 = `border`，主色 = `accent`/`success`/RX/TX 色），加入「圆环 ↔ 图表」切换；网络图表加图例与峰值文案。
- 磁盘/网卡的选择器在卡片头出现（`120×32`，圆角边框、字段底色），替代字符串展示。
- 若后续引入这套状态，注意 `StatsPresentationState` 的折叠字段与选中设备字段在切目标/断线时重置。

---

## 5. 任务拆分与工作量

| ID | 阶段 | 主要文件 | 内容 | 验收 |
| --- | --- | --- | --- | --- |
| T0-1 | P0 | `monitor/ui.rs` | 字号、字体、阈值色、进度条统一 | 静态规格核对 |
| T0-2 | P0 | `monitor/ui.rs`、`assets/ui/*`、`file_icons.rs` | `mono_icon` + 卡片图标资产 | 图标渲染正确 |
| T0-3 | P0 | `monitor/ui.rs` | `section_card` 重构（图标/action/bg token） | 五张卡片一致 |
| T0-4 | P0 | `monitor/ui.rs` | 圆环几何与底色、测试更新 | 单测通过 |
| T0-5 | P0 | `monitor/ui.rs` | 信息单元截断、网络 tile、卡片顺序、空/错误态 | 手工比对 |
| T1-1 | P1 | `monitor/mod.rs`、`monitor/ui.rs`、`ui_dock.rs` | 折叠状态 + `cx` 接入 + 开关原语 | 可点击展开/收起 |
| T1-2 | P1 | `monitor/ui.rs` | CPU 逐核列表、磁盘可用 chip、网络接口表、系统卡文案 | 手工比对 + 单测 |
| T1-3 | P1 | `locales/zh-CN.json` | 新增文案本地化 | 中文文案齐全 |
| T2-1 | P2 | `monitor/stats.rs`、`collector.rs`、`remote.rs` | load / 内存细分 / 磁盘 available 数据 | 解析与采集单测 |
| T2-2 | P2 | `monitor/ui.rs` | 负载徽标、内存 chips/明细、swap 条 | 手工比对 |
| T3-1 | P3 | `monitor/ui.rs`、`history_chart` 等价物 | 趋势图表与选择器 | 可选 |

建议合并为 2 个提交：`feat(gpui): align resource monitor card visuals`（Phase 0）与 `feat(gpui): align resource monitor card interactions`（Phase 1），Phase 2 单独提交通知数据层变更。

---

## 6. 验收标准

### 6.1 自动化

```bash
cargo check -p edgeterm-gpui
cargo test -p edgeterm-gpui          # 含 ring_svg、usage_color、格式函数单测
python3 scripts/check-i18n.py        # 若新增字符串在扫描范围内，确保 locale key 齐全
```

### 6.2 视觉比对清单

- [ ] 卡片底色 = `bg_panel`（有背景图时仍走 `surface(..., has_backdrop)` 半透明）。
- [ ] 五张卡片标题均有 14px 图标 + 12px 中等标题。
- [ ] 微字号 11px、紧凑字号 13px、标题 12px、空态 14px。
- [ ] 圆环 56px、外圈底色、5px 环宽、居中标签随负载变色。
- [ ] 进度条在 70% / 90% 换色，且与圆环/百分比同色。
- [ ] 网络 tile 无边框、底色为次级表面、带箭头图标。
- [ ] 卡片顺序 system → cpu → memory → network → disk。
- [ ] 空/加载态居中图标 + 文案；错误提示固定在滚动区顶部。
- [ ] 折叠开关 hover 变色、chevron 随状态切换。
- [ ] 长文本（挂载点、主机名、OS）截断不乱版。

### 6.3 风险与注意

- `ring_svg` 改几何会改变既有测试断言，需同步更新（属于实现行为修正，不削弱覆盖）。
- 新增图标需嵌入 `ICON_FILES`（`include_bytes!`），否则 `svg().path()` 取不到资源。
- 有背景图时半透明 `Rgba` 与不透明 `rgb` 的调用点要统一走 `theme.surface(...)`，避免局部不透。
- 远程脚本必须保持 POSIX `sh` + `awk`，新增字段在缺失时允许回落为未知，不阻塞其余字段。
- 若未来尝试引入 gpui-kit：先确认它可基于 EdgeTerm 的 crates.io `gpui 0.3` 编译；当前 pin 面向 nyaterm 的 GPUI fork，不建议直接替换。
- 字体：EdgeTerm 没有内置 JetBrains Mono，硬编码该字体会导致无字体机器上回退到系统默认。实现时应使用 `terminal_font_family()`（用户已配置的等宽字体）或在 CSS 风格的 fallback 链里保留多级后备；验收时在未装该字体的机器上确认布局不塌。
- 图标资产：新增 5 个卡片图标需确认来源与许可（不要无出处地复制 nyaterm 的 SVG）；如不便新增，可先用现有 `assets/ui/` 图标中语义最接近的一个，并接受与参考的图标差异。
- 圆环/界面与参考存在实现差：参考用 gpui-kit 的 `PlotArc`（贝塞尔圆弧，可能带圆角端帽），EdgeTerm 用内联 SVG 的 `A` 弧；允许亚像素级差异，不要求逐像素一致。

---

## 附录 A：参考 token → EdgeTerm token 映射

> 说明：参考默认深色主题是 `github-dark`（`bg #0d1117`、`primary #3b82f6`），EdgeTerm 默认深色是 `#181818` / `#0078d4`。下表对齐的是**语义角色**，不是逐位 hex；除高负载阈值 `#fb7185` 这类写死的强调色外，其余都应取各自主题 token。

| 语义 | 参考 `ThemePalette` | EdgeTerm `Theme` | 备注 |
| --- | --- | --- | --- |
| 卡片背景 | `bg` | `bg_panel` | 经 `surface(.., has_backdrop)` |
| 次级表面（圆环底、网络 tile、选中行） | `surface` | `bg_panel_alt` | |
| 输入/徽标底 | `input` | `bg_field` | load badge |
| 边框/进度轨道/分隔线 | `border` | `border` | |
| 主文本 | `text` | `fg` | |
| 次级文本 | `text_muted` | `fg_dim` | 标题 action 文本、网络标签、明细值 |
| 弱化文本 | `text_dimmed` | `fg_faint` | 微标签、空值 |
| 正常负载色 | `primary` | `accent` | |
| 警告负载色（≥70%） | `warning` | `yellow` | |
| 危险负载色（≥90%） | `0xfb7185`（硬编码） | 新增 `CRITICAL = 0xfb7185` | 与 `theme.red`（0xf85149）区分 |
| 成功色（趋势图用） | `success` | `green` | 本轮仅图表用 |

## 附录 B：参考排版阶梯

| 语义 | 参考常量 | 计算值（16px 根） | EdgeTerm 目标 |
| --- | --- | --- | --- |
| UI_MICRO | `rems(0.6875)` | 11px | `FS_MICRO = 11.0` |
| UI_CAPTION | `rems(0.75)` | 12px | `FS_CAPTION = 12.0` |
| UI_COMPACT | `rems(0.8125)` | 13px | `FS_COMPACT = 13.0` |
| UI_BODY | `rems(0.875)` | 14px | 空态文案 `14.0` |
| 权重 | `MEDIUM` / `SEMIBOLD` | 500 / 600 | 同 |
| 行高（逐核行） | `rems(1.375)` | 22px | 同 |

## 附录 C：需新增的本地化 key（文案直接取参考的 en.json）

| 参考 key（`resourceMonitor.*`） | 英文文案 | 中文（zh-CN） |
| --- | --- | --- |
| `available` | Available | 可用 |
| `cached` | Cache | 缓存 |
| `memoryDetails` | Details | 详情 |
| `memoryFree` | Free | 空闲 |
| `memoryBuffers` | Buffers | 缓冲区 |
| `memoryShared` | Shared | 共享 |
| `memorySwap` | Swap (used / total) | 交换（已用 / 总计） |
| `swapDisabled` | Not enabled | 未启用 |
| `mountPoints` | Mount points (%{count}) | 挂载点（%{count}） |
| `interfaceRates` | Interface rates (%{count}) | 各网卡速率（%{count}） |
| `networkInterface` | Interface | 网卡 |
| `noNetworkInterfaces` | No interfaces available | 暂无可用网卡 |
| `Load1` / `Load5` / `Load15` | 1 min / 5 mins / 15 mins | 1 分钟 / 5 分钟 / 15 分钟 |
| `day` / `days` | %{count} day / %{count} days | %{count} 天 |
| `system` / `hostname` / `arch` / `os` / `uptime` | System / Hostname / Architecture / OS / Uptime | 与现有 EdgeTerm 文案对齐 |

> EdgeTerm 的 `scripts/check-i18n.py` 只扫描 `src/*.rs`（非递归），`src/monitor/ui.rs` 中的字符串不在门禁内；新增 key 仍需手工补 `crates/edgeterm-gpui/locales/zh-CN.json`，占位符保持与英文一致。

## 附录 D：关键原语示意（可直接落地）

```rust
// 卡片标题：14px 图标 + 12px 标题 + 可选 action
fn section_card(
    theme: Theme,
    has_backdrop: bool,
    icon: Option<&'static str>,
    title: impl Into<String>,
    action: Option<gpui::AnyElement>,
    body: impl IntoElement,
) -> gpui::Div {
    div()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(theme.surface(theme.bg_panel, has_backdrop))
        .px_3()
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .when_some(icon, |row, path| row.child(mono_icon(path, theme.fg_dim, 14.0)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_size(px(FS_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(theme.fg))
                        .child(title.into()),
                )
                .children(action),
        )
        .child(body)
}

const CRITICAL_LOAD_COLOR: u32 = 0xfb7185;

fn usage_color(ratio: f32, theme: Theme) -> u32 {
    if ratio >= 0.9 {
        CRITICAL_LOAD_COLOR
    } else if ratio >= 0.7 {
        theme.yellow
    } else {
        theme.accent
    }
}
```

> 折叠开关、metric chip、逐核行等原语的规格见 2.2；实现时保持与 `section_card` 同层放在 `monitor/ui.rs` 底部（现有宏/辅助函数旁），不引入新依赖。

---

## 修订记录（审计）

本方案已按源码二次核对，修正了初稿中的以下不准确处：

1. 网络指标 tile 的值字号由 `12px` 修正为 `13px`（参考 `network.rs:126` 用 `UI_COMPACT_REMS`）；同时补入此前遗漏的「CPU Avg Usage / 内存 RAM 标签为 12px `UI_CAPTION`」（`cpu.rs:97`、`memory.rs:90`），Plan 0 新增对应项 P0-13。
2. 磁盘卡片：参考的非趋势模式（EdgeTerm 当前形态）**没有** `N mounts` 折叠开关，只有趋势模式才有 `NyaCollapsible` + 选择器；整改改为「删除纯文本 action，平铺磁盘行」，折叠留给 P3。
3. sysinfo 0.39 不提供 `cached()/buffers()/shared()`（已核对 registry 源码）；本地方案改为解析 `/proc/meminfo`，其它平台置 `None`，并明确 `LoadAvg` 的 `one/five/fifteen` 字段。
4. 内存占用率口径差异（参考 `used / (used + available)` vs EdgeTerm `used / total`）列入 P2 说明。
5. 字体与图标补充风险说明；附录 C 换成参考的真实英文/中文文案；附录 A 增加「对齐语义而非 hex」说明。
6. 网络接口折叠文案对齐参考的 `Interface rates (N)`，而非初稿的 `N interfaces`。
