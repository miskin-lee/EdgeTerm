# 非终端输入框「输入叠字」与「中文预览不显示」问题分析

> 分析范围：`crates/edgeterm-gpui/src/`（当前工作树 `68e30af`）
> 现象：终端之外的输入框（会话对话框、显示设置、Sender、查找、会话过滤、Filer 路径等）键入字符时出现叠字；使用中文输入法时窗口内看不到中文候选/预编辑预览。
> 方式：静态代码链路分析 + 对照 GPUI 0.3（`gpui_platform_linux` X11/Wayland）的输入事件实现 + 本机实际截图核对（界面中文标签可正常渲染，说明并非字体缺失）。

---

## 一、结论速览

| 现象 | 根因 | 关键位置 |
| --- | --- | --- |
| 输入叠字 | 非终端输入框的按键处理没有调用 `cx.stop_propagation()`，同一个 `key_char` 被插入两次：先由 EdgeTerm 自己的 `on_key_down` 插入，随后 GPUI 平台在 KeyDown 冒泡后再次调用 `InputHandler::replace_text_in_range` 插入一次 | `state.rs:3931`、`dialogs.rs:1057`、`sender.rs:1229`、`ime.rs:127`；对照 `gpui_platform_linux` `x11/window.rs:1229-1240`、`wayland/window.rs:1633-1638` |
| 组合输入时更严重的叠字 | IME 组字（`ime_marked` 非空）期间只有 Enter/Escape 被拦截；XIM 转发的字母键仍进入对话框/Sender/查找等分支，把原始拼音字母写进字段，同时字段内又绘制 preedit，形成「实际内容 + 预编辑」叠字 | `state.rs:3937-3943`、`dialogs.rs:1176-1185`、`state.rs:4037`、`state.rs:4087` |
| 中文候选/预览不显示 | `EntityInputHandler::selected_text_range` 恒返回 `None`，`bounds_for_range` 返回整窗 bounds，`character_index_for_point` 返回 `None`；GPUI X11 的 IME 定位（`SpotLocation` / `get_ime_area`）依赖 `selected_text_range`，拿不到光标坐标，输入法的中文候选窗没有正确的锚点（默认落在窗口原点或不再跟随窗口） | `ime.rs:92-99`、`ime.rs:174-191`；对照 `gpui_platform_linux` `x11/window.rs:1299-1311`、`x11/client.rs:852-864`、`x11/client.rs:306-316` |
| preedit 渲染覆盖不全 | 预编辑文本保存在全局 `ime_marked`，只有当字段渲染时以 `focused = true` 调用 `field_parts` 才会显示；终端走另一条 `session.ime_preedit` 渲染路径。`ime.rs:166` 的注释仍写着「自定义字段没有内联 preedit」 | `state.rs:1798-1807`、`ime.rs:149-171`、`ui_terminal.rs:2068-2095`、`ui_dialogs.rs:993-1030` |
| 字体风险（次要） | 主窗口只设置了 `.font_family(self.panel_font_family())`，没有像终端 `terminal_font()` 那样设置 `fallbacks`；当前系统因 cosmic-text 自带 CJK 回退而能显示中文，但换到缺少 CJK 回退字体的系统/自定义字体时，中文会出现方框 | `ui.rs:2337`、`state.rs:3262-3284`、`state.rs:1576-1588` |

---

## 二、叠字根因：KeyDown 文本被投递两次

### 2.1 平台行为（GPUI 0.3）

GPUI 的平台窗口在 KeyDown 之后会把 `keystroke.key_char` 作为文本输入再投递一次，前提是应用没有停止事件传播：

- X11：`gpui_platform_linux-0.3.0/src/linux/x11/window.rs:1223-1240`

```rust
let result = fun(input.clone());      // 先走应用 on_key_down 监听器
...
if !result.propagate {
    return;                           // stop_propagation() 后不再继续
}
if let PlatformInput::KeyDown(event) = input {
    if event.keystroke.modifiers.is_subset_of(&Modifiers::shift()) {
        ...
        if let Some(key_char) = &event.keystroke.key_char {
            input_handler.replace_text_in_range(None, key_char);
        }
    }
}
```

- Wayland 同样在 `wayland/window.rs:1633-1638` 调用 `replace_text_in_range(None, key_char)`。

也就是说：**一次物理按键会同时触发 `on_key_down` 和 `EntityInputHandler::replace_text_in_range` 两个入口**，除非 `on_key_down` 调用 `cx.stop_propagation()`。

### 2.2 EdgeTerm 的现状

- 终端处理函数在入口处停止了传播：
  - `state.rs:4947` `handle_terminal_key`
  - `state.rs:4950` `cx.stop_propagation()`，注释明确写了“Regular keys are delivered here; stopping propagation keeps the platform from also reporting the same key through the IME handler.”
- 其它文本输入分支都没有停止传播：
  - 对话框 / 表单 / 显示设置内联编辑：`dialogs.rs:1057` `handle_dialog_key`（字符插入在 `dialogs.rs:1084-1090`、`dialogs.rs:1192`）
  - 会话过滤：`state.rs:4063-4101`（插入在 `state.rs:4087`）
  - Filer 路径编辑：`state.rs:4005-4061`（插入在 `state.rs:4037`）
  - 查找框：`state.rs:4635` `handle_find_key`（插入在 `state.rs:4772`）
  - Sender 字段：`sender.rs:1229` `handle_sender_key`（插入在 `sender.rs:1344`）
- 这些分支在 `on_key_down` 里都是 `return` 返回（如 `state.rs:3983-3989` 对话框、`state.rs:4103-4110` Sender），所以监听器返回 `propagate = true`。

随后平台继续执行 `replace_text_in_range(None, key_char)`：

```text
ime.rs:127  replace_text_in_range
  └─ focus_kind != Terminal 或 dialog.is_some()
       └─ ime_field_target() == true
            ├─ clear_ime_preedit()
            └─ ime_commit_focused(text)          // state.rs:1806
                 └─ 再次把同一个字符 insert 到当前活动字段
```

### 2.3 结果

- 按一次字母键：`on_key_down` 插入一次 + `replace_text_in_range` 插入一次 → **每个字符出现两次**（如输入 `abc` 得到 `aabbcc`）。
- 中文 IME 组字期间：
  - `replace_and_mark_text_in_range`（`ime.rs:149`）只设置 `self.ime_marked`（`ime.rs:169`），用于在字段里画预编辑。
  - 同一时间平台若仍在组字期间转发带 `key_char` 的 KeyPress（取决于具体输入法的 XIM 行为，见文末可靠性审计），它会进入上述未停止传播的处理器并把原始拼音字母插进字段。
  - 字段渲染时 `field_parts` 又把 `ime_marked` 拼在光标位置（`ui_dialogs.rs:993-1030`、`ui_sender.rs:104-115`、`ui.rs:1581`、`ui_terminal.rs:2334`），于是可能看到「已插入的字母 + 预编辑字母」叠在一起。
- 终端因为先 `stop_propagation()`，所以不叠字，正好对应“除终端外”的现象。

### 2.4 修复建议

1. 在所有自定义文本输入分支入口调用 `cx.stop_propagation()`（或统一在 `on_key_down` 的字段/对话框分支最前面调用一次）：
   - `handle_dialog_key`、`handle_find_key`、`handle_sender_key`、SessionFilter 分支、FilerPath 分支。
   - 注意：停止传播后平台就不会调用 `replace_text_in_range`，但 IME 真正的提交（XIM `handle_ime_commit`、`replace_and_mark_text_in_range`）是独立事件，不依赖 KeyDown 冒泡，仍然可用。
2. 在 `ime_marked` 非空（输入法正在组字）时，除 Enter/Escape/Tab 外的按键不要插入 `key_char`，统一交给 preedit 状态处理。
3. 可增加一个针对字段字符插入的单元测试：模拟一次 KeyDown（带 `key_char`）后，字段内容只应增长一次。

---

## 三、中文预览/候选不显示根因：IME 光标位置链路缺失

### 3.1 GPUI X11/Wayland 的 IME 取位流程

X11 平台在创建输入上下文（IC）和更新输入法位置时，需要应用提供当前文本光标范围与包围盒：

- `gpui_platform_linux-0.3.0/src/linux/x11/window.rs:1299-1311`

```rust
pub fn get_ime_area(&self) -> Option<Bounds<ScaledPixels>> {
    ...
    if let Some(selection) = input_handler.selected_text_range(true) {
        bounds = input_handler.bounds_for_range(selection.range);
    }
    bounds.map(|b| b.scale(scale_factor))
}
```

- `x11/client.rs:852-864`（`enable_ime`）：
  ```rust
  if let Some(scaled_area) = window.get_ime_area() {
      ic_attributes = ic_attributes.nested_list(AttributeName::PreeditAttributes, |b| {
          b.push(AttributeName::SpotLocation, xim::Point {
              x: scaled_area.origin.x + scaled_area.width,
              y: scaled_area.origin.y + scaled_area.height,
          });
      });
  }
  ```
- `x11/client.rs:306-316`（更新位置）同样依赖 `get_ime_area()`。

`SpotLocation` 是输入法（搜狗 / fcitx / ibus 的 XIM 前端）放置中文候选窗、预编辑浮层的锚点。拿不到位置时，候选窗无法锚定到当前输入框（常见表现是不跟随光标或出现在窗口原点）；该 UI 表现属于推论，未做真实输入法实测，见文末可靠性审计。

### 3.2 EdgeTerm 的 `EntityInputHandler` 实现

`crates/edgeterm-gpui/src/ime.rs`：

- `selected_text_range`（`ime.rs:92-99`）恒返回 `None`：
  ```rust
  fn selected_text_range(...) -> Option<UTF16Selection> {
      None
  }
  ```
- `text_for_range`（`ime.rs:82-90`）恒返回 `None`。
- `bounds_for_range`（`ime.rs:174-182`）忽略 range，返回整个 `element_bounds`（全窗口 canvas，见 `ui.rs:2341-2353`）。
- `character_index_for_point`（`ime.rs:184-191`）恒返回 `None`。
- `marked_text_range` 只在 `ime_marked` 非空时返回 `0..utf16_len`（`ime.rs:101-112`），与真实字段光标无关。

因此：
1. `get_ime_area()` 的 `selected_text_range(true)` 永远为 `None` → 无法得到 `bounds` → XIM 创建 IC 时不会带 `SpotLocation`，运行期也不会更新位置。
2. 即使将来有位置查询，`bounds_for_range` 返回整窗 bounds，候选窗会锚在窗口边缘而不是光标处。
3. `character_index_for_point` 返回 `None`，输入法无法把点击反向映射到文本索引，影响候选窗定位与部分平台的重新定位。

### 3.3 与 preedit 渲染的关系

- 终端 preedit：`session.ime_preedit` 在终端光标处单独绘制（`ui_terminal.rs:2068-2095`），不依赖 `field_parts`。
- 非终端 preedit：全局 `ime_marked` 由 `replace_and_mark_text_in_range` 写入（`ime.rs:169`），只在调用 `field_parts(..., focused = true)` 的字段里内联绘制：
  - 对话框字段：`ui_dialogs.rs:993-1030`（`focused = active && dialog.is_some()`）
  - Session 过滤：`ui.rs:1581`（`filter_focused`）
  - Sender：`ui_sender.rs:104-115`（固定 `true`）
  - 显示设置：`ui_settings.rs:143-145`、`ui_settings.rs:228`
  - 查找框：`ui_terminal.rs:2334`（`query_focused`）
- `ime.rs:166` 的注释仍说“There is no inline preedit for custom fields”，说明该路径后来补了绘制但注释未更新。
- 如果焦点字段的 `ime_field_target()` 判定失败（`ime.rs:40-53`：只认显示设置编辑、`form.has_active_text()`、SenderInput/SenderName/SenderSearch、Find/SessionFilter/FilerPath），`replace_and_mark_text_in_range` 会直接丢弃 preedit，不设置 `ime_marked`，窗口内也就完全看不到预编辑文本。

### 3.4 修复建议

1. 让 `selected_text_range` 返回当前活动文本字段的真实光标 UTF-16 范围（至少返回 `cursor..cursor` 或 0..0 的 `UTF16Selection`，视平台对空选区的处理而定），让 `get_ime_area()` 能走通。
2. 让 `bounds_for_range` 根据当前活动字段的屏幕坐标（可在布局时缓存 `Bounds<Pixels>`，如对话框字段 bounds / 输入框 bounds）返回光标矩形，而不是整窗 bounds。
3. `character_index_for_point` 至少返回活动字段的当前光标索引，避免返回 `None`。
4. 排序键：先修好 `selected_text_range` 的 Some 返回（最小改动即可让 XIM 拿到 `SpotLocation`），再补充精确 bounds。
5. 在 `replace_and_mark_text_in_range` 的字段分支中对 `ime_field_target()` 为 false 的情况记录日志（或扩大目标集合），避免 preedit 静默丢失。

---

## 四、次要风险：主窗口字体回退链不完整

- 终端字体带 fallback：`state.rs:3271-3277` 的 `terminal_font()` 会设置 `font.fallbacks = Some(FontFallbacks::from_fonts(self.symbol_fonts.clone()))`。
- 但 `symbol_fonts` 只收集带 Nerd Font 图标的字体（`state.rs:1582-1589` 只按 `font.symbols` 过滤），并不包含 CJK 字体。
- 主窗口渲染根节点只设置：
  - `ui.rs:2337` `.font_family(self.panel_font_family())`
  - `state.rs:3279-3284` `panel_font_family()` 默认取 `terminal_font_family()`（本机 `fc-match monospace` 为 `Noto Mono`）。
- 本机实际截图显示界面中文标签可以正常显示，说明 GPUI 的 cosmic-text 回退在当前环境生效（`Noto Mono` → `Noto Sans CJK SC`），所以本次「中文预览不显示」的直接原因不是字体缺失，而是上一节的 IME 取位链路。
- 不过这是潜在平台差异风险：若将来更换字体或分发到没有 CJK 回退字体的系统，UI 文本会出现缺字。建议给非终端 UI 显式配置 CJK fallback 链（或统一让 `panel_font_family` 使用带 CJK fallback 的 `Font`），与终端字体策略保持一致。

---

## 五、建议修复顺序

1. **叠字**：所有非终端文本输入分支 `cx.stop_propagation()` + 组字期间忽略 `key_char` 插入。改动面小，可立即消除 `aabbcc` 叠字与拼音字母混入。
2. **中文候选定位**：`ime.rs` 实现 `selected_text_range`（返回当前字段光标）与基于字段 bounds 的 `bounds_for_range` / `character_index_for_point`。使 XIM `SpotLocation` 有效。
3. **preedit 目标覆盖**：核对 `ime_field_target` 覆盖所有实际可输入字段；为未命中焦点记录调试信息；处理 `ime_marked` 的清理时机（切换焦点、对话框关闭、点击其它字段）。
4. **字体回退**：为面板 UI 增加显式 CJK fallback 链，覆盖无系统回退的环境。

---

## 六、验证清单

- [ ] 在会话对话框「名称」字段输入 `abc` → 应为 `abc`，无叠字。
- [ ] 在显示设置、Sender、查找框、会话过滤、Filer 路径输入同样验证。
- [ ] 用搜狗/ibus/fcitx 在输入框内输入拼音 → 字段内在光标处显示带下划线的 preedit，候选窗出现在光标附近；确认选择候选后提交的汉字只出现一次。
- [ ] 终端输入与中文 IME 行为保持不变（终端分支已有 `stop_propagation`）。
- [ ] 在未安装 Noto Sans CJK 回退的环境验证中文/中文预览不出现方框。

---

## 七、附：涉及文件索引

| 文件 | 作用 |
| --- | --- |
| [ime.rs](../../crates/edgeterm-gpui/src/ime.rs) | `EntityInputHandler` 实现、preedit 提交与目标判定 |
| [state.rs](../../crates/edgeterm-gpui/src/state.rs) | `on_key_down`、各输入框按键分支、`ime_commit_focused`、字体辅助 |
| [dialogs.rs](../../crates/edgeterm-gpui/src/dialogs.rs) | 对话框表单按键处理 |
| [sender.rs](../../crates/edgeterm-gpui/src/sender.rs) | Sender 字段按键处理 |
| [ui_dialogs.rs](../../crates/edgeterm-gpui/src/ui_dialogs.rs) | 对话框字段渲染（含 preedit 内联绘制） |
| [ui.rs](../../crates/edgeterm-gpui/src/ui.rs) | 主窗口 root 字体与输入处理器挂载 |
| [ui_terminal.rs](../../crates/edgeterm-gpui/src/ui_terminal.rs) | 终端 preedit 渲染 |
| `gpui_platform_linux-0.3.0/src/linux/x11/window.rs` | KeyDown 二次投递 `key_char`、`get_ime_area` |
| `gpui_platform_linux-0.3.0/src/linux/wayland/window.rs` | Wayland 的 `key_char` 二次投递 |
| `gpui_platform_linux-0.3.0/src/linux/x11/client.rs` | XIM `SpotLocation` 创建与更新 |

---

## 八、文档可靠性审计（2026-12-29）

### 8.1 核验方式与可信度分级

| 结论 | 可信度 | 核验依据 |
| --- | --- | --- |
| 非终端输入框未 `stop_propagation()` 时字符被插入两次 | **确定（代码可证实）** | `gpui-0.3.0/src/app.rs:1170` 默认 `propagate_event: true`；`window.rs:6774` 将 `cx.propagate_event` 作为 `DispatchEventResult.propagate` 返回；`x11/window.rs:1223-1240` 与 `wayland/window.rs:1633-1638` 在 `propagate == true` 时对带 `key_char` 的 KeyDown 调用 `replace_text_in_range`；`ime.rs:127-147` → `state.rs:1810` `ime_commit_focused` 再次插入。各非终端分支（`dialogs.rs:1057`、`state.rs:3983-4110`、`state.rs:4635`、`sender.rs:1229`）均无 `cx.stop_propagation()`，而终端 `state.rs:4950` 有。 |
| 组字期间转发键会把拼音字母插入字段 | **条件成立（依赖输入法）** | 代码上只要 IM 在组字时用 `ForwardEvent` 转发 KeyPress，`x11/client.rs:1534-1568` 就会按普通 KeyPress 重新生成 `key_char` 并分发给应用；但具体是否转发由搜狗/fcitx/ibus 的 XIM 策略决定，本次未在本机用真实输入法复现，所以不能断言它是「所有叠字」的唯一/必然来源。 |
| `selected_text_range` 恒 `None` 导致 XIM 没有 SpotLocation | **确定（代码可证实）** | `ime.rs:92-99` 返回 `None`；`gpui-0.3.0/src/platform.rs:2434-2452` 的 `selected_bounds()` 遇到 `?` 直接返回 `None`；`x11/window.rs:1299-1311` 的 `get_ime_area()` 同样以 `selected_text_range` 为前提；`x11/client.rs:852-864` 只有在 `get_ime_area()` 为 `Some` 时才写 `SpotLocation`。 |
| 候选窗不显示/错位的具体表现 | **推论，未实测** | 缺少 `SpotLocation` 会使输入法无法获得光标锚点，但候选窗最终如何显示由输入法/窗口管理器决定。需要在搜狗/ibus/fcitx 环境下做一次实际输入验证。 |
| `bounds_for_range` 返回整窗、`character_index_for_point` 返回 `None` | **确定（代码可证实）** | `ime.rs:174-191` 直接返回 `Some(element_bounds)` / `None`；`ElementInputHandler` 的 `element_bounds` 来自 `ui.rs:2341-2353` 的全窗口 canvas。 |
| `ime_field_target` 对部分字段静默丢弃 preedit 的推断 | **部分推测** | `ime.rs:40-53` 的覆盖清单已包含 Dialog（`form.has_active_text()`）、Display 编辑、Sender 三字段、Find、SessionFilter、FilerPath；未发现明确漏掉的现有文本字段。只有未来新增字段未加入该清单时才会踩到，正文中不应作为现有缺陷的定论。 |
| 界面中文标签渲染正常、非字体缺失 | **已验证（截图 + 独立实验）** | 2026-12-29 用 `ffmpeg -f x11grab` 截取运行中的 EdgeTerm 窗口，菜单/侧栏/对话框标签中文显示正常；另用 cosmic-text 0.19 最小程序验证 `Noto Mono` 对中文会回退到 `Noto Sans CJK SC`。 |
| 面板根节点没有 CJK fallback、终端仅有 Nerd 图标 fallback | **确定（代码可证实）** | `ui.rs:2337` 只设置 `.font_family(...)`；`state.rs:3271-3277` `terminal_font()` 的 `fallbacks` 来自 `state.rs:1582-1589` 仅按 `font.symbols` 收集的字体；`state.rs:3262-3284` 的 `panel_font_family` 默认取终端字体族。属于跨平台潜在风险，不是本机当前现象。 |

### 8.2 本次未做的事

- 未编译/运行测试，未改动源码（仅新增本文档与 README 索引）。
- 未在运行中的 EdgeTerm 里用真实中文输入法复现叠字或候选窗问题，因此「输入叠字」有两层：**确定存在**的 `key_char` 双投递，和**取决于输入法**的组字转发叠字；后者不应写成已实测结论。
- 未验证 Wayland 会话下的实际行为（本机为 X11 `DISPLAY=:0`），Wayland 结论来自 `gpui_platform_linux` 源码对照。

### 8.3 行号基线

- 本文行号按审计时的当前工作树（含 `monitor`/±70 行未提交改动，`state.rs` 已较 `68e30af` 偏移约 +72 行）更新。
- 工作树仍在变动，后续请以函数名定位：`on_key_down`（`state.rs:3969`）、`handle_dialog_key`（`dialogs.rs:1057`）、`handle_sender_key`（`sender.rs:1229`）、`handle_find_key`（`state.rs:4673`）、`handle_terminal_key`（`state.rs:4985`）、`ime_commit_focused`（`state.rs:1813`）、`terminal_font`/`panel_font_family`（`state.rs`）。

---

## 九、修复记录（2026-12-29）

### 9.1 第二轮审计结论

对第一节全部结论做了代码级复核，均成立：

- `gpui_platform_linux-0.3.0/src/linux/x11/window.rs:1217-1240`：`handle_input` 在应用监听器返回 `propagate == true` 时，对 `modifiers.is_subset_of(&Modifiers::shift())` 且带 `key_char` 的 KeyDown 再次调用 `replace_text_in_range`。`handle_ime_commit`（同文件 1245 行起）独立于按键传播，`stop_propagation()` 不影响真正的 IME 提交。
- `x11/client.rs:305-315、849-858、1597-1608`：XIM IC 创建与更新均以 `get_ime_area()`（`x11/window.rs:1299-1311`，依赖 `selected_text_range`）提供 `SpotLocation`。
- `ime.rs` 原 `selected_text_range`/`character_index_for_point` 恒 `None`、`bounds_for_range` 返回整窗，均已确认。
- 正文行号较当前工作树偏移约 +38（`on_key_down` 现位于 `state.rs:3969`），函数名定位仍有效。
- 应用未使用 gpui `actions!`/`KeyBinding`，全部按键由根节点 `on_key_down` 手工分发，因此在各分支停止传播不会影响任何动作派发。

### 9.2 已实施的修复

1. **叠字**（对应 §2.4 建议 1/2）：
   - `on_key_down` 中对话框、查找、FilerPath、SessionFilter、Sender 各分支在消费按键后调用 `cx.stop_propagation()`；剪贴板提示与快捷键录制两个模态分支同样补充，避免按键经 IME 路径漏进终端。
   - 新增组字期守卫：`ime_marked` 非空且 `ime_field_target()` 命中时，除 Enter/Escape/Tab 外的未修饰按键一律 `stop_propagation()` 并丢弃，不再把拼音字母写进字段。
2. **IME 定位**（对应 §3.4 建议 1-3）：
   - `selected_text_range` 返回焦点字段光标的 UTF-16 空选区（新增 `ime_field_caret_utf16`，覆盖对话框表单、显示设置编辑、Sender 五字段、查找、会话过滤、Filer 路径）；顺带把 `ime_field_target` 原先遗漏的 `SenderEvery`/`SenderTimes` 补入目标集合。
   - 新增渲染期探针 `ime_caret_probe`（`ime.rs`）：在焦点字段的光标竖线内放置不可见 canvas，绘制时把光标屏幕 bounds 写入 `ImeFieldCaret` Global；`bounds_for_range` 优先返回该 bounds，终端与无探针目标仍回退整窗 bounds。挂载点：`ui_sender.rs`（`render_text_field` 空值/正文两处光标）、`ui_dialogs.rs`、`ui_settings.rs`（数值/字体两处）、`ui_terminal.rs` 查找框、`ui.rs` 会话过滤。
   - `character_index_for_point` 返回焦点字段光标索引。
3. **注释修正**：`ime.rs` `replace_and_mark_text_in_range` 中“自定义字段没有内联 preedit”的过时注释已更新（preedit 现经 `field_parts` 内联绘制）。
4. **终端锚点**（对应 §9.4 遗留事项，同日追加）：`selected_text_range` 对终端目标返回 `input_buffer` 末端的 UTF-16 空选区；终端 preedit 覆盖层（`ui_terminal.rs`，仅活动面板渲染）内挂载 `ime_terminal_caret_probe`，绘制时把覆盖层 bounds 写入独立的 `ImeTerminalCaret` Global；`bounds_for_range` 在终端目标且组字中（任一会话 `ime_preedit` 非空）时返回该 bounds，避免陈值泄漏。平台侧 `xim_handle_preedit`（`x11/client.rs:1577-1610`）在每次 preedit 事件后会立即重新查询 `get_ime_area()` 并 `set_ic_values` 更新 SpotLocation，因此组字期间锚点会持续跟随光标；首个 preedit 事件查询时探针尚未绘制（回退整窗 bounds），后续事件即锚定光标。

### 9.3 验证

- `cargo fmt --all --check` 无输出；`cargo clippy --workspace --all-targets --locked` 无新增告警（`state.rs:2334` 的 `if_same_then_else` 来自工作树中既有未提交的 monitor 改动，与本次无关）。
- `cargo test --workspace --locked` 全部通过（edgeterm-core 149、edgeterm-gpui 144）。
- 未做真实中文输入法实测：候选窗锚定效果的最终确认仍需按 §六清单在搜狗/ibus/fcitx 下人工验证。

### 9.4 遗留事项

- ~~终端路径的 IME 锚点仍为整窗 bounds~~ 已于同日按 §9.2 第 4 项修复；终端内候选窗跟随光标的最终效果同样待真实输入法实测。
- §四的字体回退链风险未在本次处理（属跨平台潜在问题，非当前缺陷）。
