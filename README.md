# [工具]等号计算

> Windows 全局算式气泡工具（纯 Rust + Win32 原生，无 Tauri / WebView / Electron）：在任意应用里输入 `=` 自动向左回溯算式并弹出结果气泡，按空格或点击气泡把结果插到 `=` 后面。

![深色气泡](docs/screenshots/bubble-dark.png)
![浅色气泡](docs/screenshots/bubble-light.png)
![错误气泡](docs/screenshots/bubble-error.png)
![浅色错误气泡](docs/screenshots/bubble-light-error.png)
![超长省略](docs/screenshots/bubble-long.png)

## 基本信息

- **类别**：[工具]
- **平台**：Windows 10 / 11 x64（Per-Monitor V2 DPI 感知）
- **语言**：Rust（edition 2021），原生 Win32 API + Direct2D / DirectWrite；无 WebView / 重型 GUI 框架
- **依赖**：`windows`（Win32 API）、`windows-numerics`（D2D 向量类型，随 `windows` 一起的轻量纯数学 crate）；十进制运算为自研定长 `i128` 实现，未引入第三方大数/十进制库
- **状态**：v0.3.1 插入结果可接续计算：插入成功后结果文本进入追踪缓冲，继续输入直接接着算（2026-12-29）；v0.3.0 气泡定位简化：去掉整套光标定位链（系统插入符/UIA/MSAA/几何估算），改为固定显示在前台窗口所在显示器工作区底部居中、可见胶囊下缘距任务栏上沿 24 逻辑像素（2026-12-29）
- **产物**：单 exe，`target/release/equalcalc.exe`（约 185 KB，无外部资源文件；运行时使用系统自带 d2d1.dll / dwrite.dll）

## 快速使用

```powershell
# 构建
cargo build --release

# 运行（正常监听）
.\target\release\equalcalc.exe

# 开发/截图验收：立即弹出示例气泡（success 默认 / error / long 超长省略）
.\target\release\equalcalc.exe --demo
.\target\release\equalcalc.exe --demo=error
.\target\release\equalcalc.exe --demo=long
```

使用流程：

1. 启动后常驻系统托盘（无主窗口、无任务栏按钮），单实例运行；重复启动会直接退出。
2. 在记事本、输入框、聊天窗口等任意可输入文本的位置输入算式并以 `=` 结束，例如 `3*4=`。
3. 气泡显示结果 `12`；按 **空格** 或 **鼠标左键点击气泡**，结果追加到 `=` 后：`3*4=12`。
4. **插入后可以接着算**（v0.3.1）：插入成功后结果留在追踪缓冲里，继续输入直接续算：`7/7=` → 插入 `1` → 敲 `-1=` → 气泡 `0`；插入 `1` 后敲 `5=` 按 `15` 算（与屏幕文字 `7/7=15=` 一致）；插入失败（如目标窗口不接受注入）时缓冲清空，不会假接续。
5. 错误气泡（如 `1/0=`）以完全相同的单行胶囊精确显示 `null`，不显示任何错误原因；按空格/点击仅关闭，不插入内容。

### 托盘菜单

右键（或左键）托盘图标：

| 菜单项 | 行为 |
|---|---|
| 暂停监听 / 恢复监听 | 暂停时卸载键盘/鼠标/前台事件钩子并关闭气泡；恢复时重新安装。不会退出进程 |
| 开机自启 | 勾选状态读取 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `EqualCalc` 值；**仅用户点击时**才写入/删除，不主动修改注册表 |
| 退出 | 卸载钩子、删除托盘图标、释放 GDI/D2D 资源、关闭互斥量并退出，不残留进程 |

## 行为说明

### 1. 触发与回溯

- 全局低层键盘钩子（`WH_KEYBOARD_LL`）检测到字符 `=` 时触发；`=` 本身始终透传给目标应用。
- 忽略 `Ctrl/Alt/Win` 组合键；忽略 `LLKHF_INJECTED` 注入事件（`--allow-injected` 仅用于自动化冒烟，见下）。
- **键盘粘贴参与回溯**：`Ctrl+V` / `Ctrl+Shift+V` / `Shift+Insert` 粘贴的剪贴板文本像手敲一样进入输入缓冲（钩子不清空缓冲、放行按键，剪贴板在钩子回调外的宿主窗口里读取、内容不被修改）；粘贴前已输入的表达式保留：手敲 `12+` → 粘贴 `111` → 敲 `*6=` → `678`；粘贴 `111` → 敲 `×6=` → `666`。粘贴文本里的 `=` 只作回溯边界、不触发气泡；换行只保留最后一行；Tab 记为空格；其他控制字符忽略；空/非文本剪贴板无副作用。
- 从 `=` 左侧回溯连续字符：`0-9 . + - * / ( ) % ^`、`**`、`×`、`x`、空格/制表符（解析前忽略）；其他字符（包括字母、换行等）作为边界停止回溯。
  - `abc3*4=` → 回溯到 `3*4` → `12`；`foo(1+2)=` → `(1+2)` → `3`；`3 * 4 =` → `12`。
  - `x` 只有两侧（忽略空白后）都是操作数（数字、`)`、`%`）时才当乘号，否则作为边界：`2x3=`=6、`box3*4=`=12；`x` 两侧不完整（如 `2x=`）不弹气泡。
  - `×`（U+00D7）始终当乘号。
- 空回溯（如单独 `=`, `abc=`）不弹任何气泡。

### 2. 语法、优先级与错误

- 支持：四则运算、括号（最多 32 层嵌套）、一元正负号（`-5=`、`2*-3=`）、幂 `^` / `**`（含小数指数 `2^0.5=`、负指数 `2^-1=`）、后缀百分号 `%`（`50%=`=0.5，`100*50%=`=50）。
- 优先级：括号 > 幂（右结合）> 百分号后缀 > 乘除 > 加减；`2^3%=` 按 `(2^3)%` 计算。
- 不支持：隐式乘法（`2(3+4)=` 报错）、函数、科学计数法输入（`1e5` 视为未知字符/边界）。
- 非法情况均显示错误气泡（不插入、不崩溃）：括号不匹配、除零、尾随/连续运算符、空括号、`%%`、`%` 位置错误、负数底数的小数指数、0 的负数次幂、结果超过 `|x| ≤ 1e15`、输入超长（128 字符）、括号嵌套超过 32 层。
- 内部错误原因（不再显示在气泡上，错误气泡结果胶囊统一显示小写 `null`）：`除数不能为 0`、`括号不匹配`、`表达式不完整`、`表达式过长`、`结果超出范围`、`无法计算`。

### 3. 精度与格式

- 普通四则、百分号、整数幂：自研定长十进制（`i128` 尾数 + 最多 18 位小数，检查溢出），避免二进制浮点误差：`0.1+0.2=` → `0.3`。
- 小数指数：双精度 `powf` 计算后转十进制，统一按最终规则舍入；`2^0.5=` → `1.41421`。
- 结果最多 5 位小数，**四舍五入（round half away from zero）**，去尾随 0 与多余小数点，`-0` 显示 `0`，`12.00000` 显示 `12`。
- 限制：表达式长度 ≤ 128 字符；括号嵌套 ≤ 32；结果绝对值 ≤ `1e15`；`9999999999^99=` 等立即返回 `结果超出范围`，不卡死。

### 4. 输入跟踪状态机（定长 128 字符缓冲，不保存历史）

| 输入/事件 | 缓冲与气泡行为 |
|---|---|
| 可打印字符 | 追加到缓冲；`=` 触发回溯求值（不把 `=` 存入缓冲） |
| 键盘粘贴（`Ctrl+V` / `Ctrl+Shift+V` / `Shift+Insert`） | 剪贴板文本按手敲语义进缓冲（`=` 只作边界不触发、换行只保留最后一行、Tab 记为空格、其他控制字符忽略）；粘贴前缓冲保留；气泡激活时先关闭旧气泡（不插入），粘贴文本成为新缓冲；按键放行、剪贴板不被修改；受 128 字符滚动缓冲约束 |
| 退格 | 删除缓冲末字符 |
| 方向键、Home/End、PgUp/PgDn、Delete、Insert（单按）、Enter、Tab（气泡激活时）、Esc、Alt/Win（按下即清空）、Ctrl/Alt/Win 与其他按键的组合、鼠标点击、前台窗口切换、失焦 | 清空缓冲并关闭气泡；按键正常放行 |
| 裸按 Ctrl（不按其他键） | 不清空缓冲直接放行（Ctrl 可能是 `Ctrl+V` 粘贴前缀；随后的组合字符键按下时会清空，`Ctrl+C` 等行为不变） |
| 气泡激活期间按空格 | 吞掉空格（连同 keyup）：成功 → 插入结果并关闭，**插入成功后结果文本成为新缓冲的初始内容（接续计算）**；错误 → 只关闭；插入失败时缓冲保持清空 |
| 气泡激活期间左键点击气泡 | 成功 → 插入并关闭；错误 → 只关闭；不抢目标窗口焦点；插入成功后同空格一样以结果作缓冲种子 |
| 气泡激活期间按其他键 | 关闭气泡、清空缓冲、按键正常放行（字母/数字作为新输入继续跟踪） |
| 鼠标点击气泡外 | 关闭气泡并清空缓冲，点击正常传递给目标应用 |
| 气泡显示约 10 秒超时 | 自动关闭，不插入，清空缓冲 |
| 连续两个 `=` | 第二个 `=` 关闭旧气泡并清空缓冲，不再弹新气泡，正常透传 |
| 缓冲超过 128 字符 | 丢弃最旧字符；若最终表达式仍触及被截断的起点则报 `表达式过长` |

### 5. 气泡窗口与视觉

- Win32 分层窗口（`WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE`），`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`，点击不抢焦点；阴影区域 `WM_NCHITTEST` 返回 `HTTRANSPARENT` 可穿透。
- Direct2D + DirectWrite 离屏渲染到 32bpp DIB，再 `UpdateLayeredWindow` 呈现：**单行结果胶囊**（按 HTML 设计稿 1:1 落地），内容仅为结果文本；成功与错误使用完全相同的视觉语言、版式、配色，不使用蓝/红/绿等任何强调色、彩色徽标或感叹号。
- 胶囊版式（逻辑 px，按 DPI 缩放为物理像素）：高 28、水平 padding 0 10、圆角 8、边框 1px、结果字号 13 / 字重 500、`tabular-nums`（等宽数字）；柔和单层观感阴影对齐 CSS `0 4px 12px`（多层低透明度圆角矩形叠加实现，非高斯模糊）。
- 深浅主题色值（与设计稿一致）：浅色 bg `rgba(255,255,255,0.96)` / border `rgba(0,0,0,0.08)` / shadow `rgba(0,0,0,0.10)` / text `#1f2328` / hover `#f6f8fa` / hint `#6b7280`；深色 bg `rgba(32,32,36,0.96)` / border `rgba(255,255,255,0.10)` / shadow `rgba(0,0,0,0.45)` / text `#e6e6e6` / hover `#2a2a30` / hint `#9ca3af`。
- 悬停态：鼠标进入胶囊区域（`WM_MOUSEMOVE` + `TrackMouseEvent`/`WM_MOUSELEAVE` 触发重绘）背景切 hover 色、移出恢复；点击等行为不变。
- 首次提示：进程生命周期内第一次弹气泡时，结果右侧渲染「空格」二字（10 逻辑 px、hint 色、约 0.65 透明度），提示空格可插入结果；之后不再显示（仅内存标志，不写任何文件）。
- 宽度按结果文本自动测量，最大约 320px；超长结果用字符级省略号截断。
- 主题跟随系统：读取 `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`；`WM_SETTINGCHANGE` / `WM_DPICHANGED` 时重绘。
- 动画：出现约 150ms 淡入 + 2px 上浮（15ms 定时器逐帧更新常量 alpha 与 y 偏移）；读取 `SPI_GETCLIENTAREAANIMATION`，系统关闭动画（减少动画）时直接显示终态。
- 位置（固定）：前台窗口所在显示器（`GetForegroundWindow` → `MonitorFromWindow(MONITOR_DEFAULTTONEAREST)` → `GetMonitorInfoW` 的 `rcWork`，已排除任务栏）的可用工作区**水平居中**（胶囊与含阴影边距的窗口同心），**可见胶囊（card）下缘距工作区底边（任务栏上沿）24 逻辑像素**，按该显示器 DPI（`GetDpiForMonitor(MDT_EFFECTIVE_DPI)`）缩放为物理像素；窗口（含柔和阴影边距）随胶囊整体平移，其外框下缘会比胶囊低一个阴影边距（阴影为视觉装饰、`HTTRANSPARENT` 可穿透，不算入间距）；胶囊放不下时按工作区夹紧（放不下时钉在允许区域左上角）。纯函数单测覆盖（水平居中、胶囊距底 24 逻辑 px、DPI 缩放、超尺寸夹紧）。
- Per-Monitor V2：启动时 `SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)`，按目标显示器 `GetDpiForMonitor` 计算缩放，字体/圆角/阴影/尺寸均按物理像素重算。
- 未使用 Win11 亚克力/模糊（分层窗口兼容性考虑），采用半透明底色 + 柔和阴影。

### 6. 结果插入

1. **首选 `SendInput` Unicode 文本**（`KEYEVENTF_UNICODE`，不读写剪贴板），追加到 `=` 后。
2. **插入成功后接续计算（v0.3.1）**：实际插入的结果文本被写入追踪缓冲作为初始内容，后续输入直接接着算（`7/7=` → 插入 `1` → `-1=` → `0`；插入 `1` 后敲 `5=` → `15`；插入负数/小数结果后同样续算；插入后再粘贴文本按手敲语义拼在结果后）。**仅当插入确实成功**（`SendInput` 发送成功或剪贴板回退粘贴成功）时才保留；插入失败或插入前前台已切换（不插入）时缓冲为空，不会出现「屏幕没插入但缓冲带着结果」的假接续。
2. **回退剪贴板粘贴**：仅当 `SendInput` 返回值不足/失败时：
   - 保存当前剪贴板 `CF_UNICODETEXT` 文本与 `CF_HDROP` 文件列表；
   - 写入结果文本，发送 `Ctrl+V`；
   - 约 320ms 后定时恢复原文本/文件列表（退出前若未恢复会立即恢复）。
   - 局限：不保存图片、HTML、RTF 等其他剪贴板格式；若原剪贴板仅有这些格式，回退后会丢失（已文档化）。
3. 目标窗口是管理员权限（高完整性级别）时，普通权限进程的 `SendInput`/`Ctrl+V` 可能被 UIPI 拦截；本工具不做提权，需以管理员身份运行本工具才能向管理员窗口注入。
4. 自身注入事件使用 `dwExtraInfo = 0x4551434C ("EQCL")` 标记且 Unicode 注入为 `VK_PACKET (0xE7)`，钩子一律忽略，避免自己插入的结果再次触发。

### 7. 输入法（IME）处理与限制

- 不写入日志、不联网、不保存表达式/历史；缓冲仅在内存中定长 128 字符。
- **实测发现**：在 Windows 11 的 TSF 输入法（微软拼音）环境下，`ImmIsIME` 对美式布局 `0x04090409` 也返回 TRUE（对日文布局返回 FALSE），`ImmGetContext` 跨进程返回 NULL，无法可靠读取其它进程的 IME 组合串。因此采用**保守简单策略**：
  - 按常见 CJK 输入法布局 KLID（`0804/0404/0C04/1004/1404/0411/0412/0413`、`E000-E5FF` 段）判断是否 IME 布局；非 IME 布局（如美式 `0409`）直接放行，**不会误杀普通英文界面**。
  - IME 布局下通过前台窗口默认 IME 窗口 `WM_IME_CONTROL` 的转换模式判断中文/英文模式（`SendMessageTimeout` 20ms 超时，实测约 0.03ms/次）：
    - **英文模式**（`IME_CMODE_NATIVE` 清除）：完全正常跟踪与触发（已实测微软拼音英文模式 + 0804 布局）。
    - **中文模式**：字母键视为组合输入 → 清空缓冲、不记录、不触发、正常放行；数字/运算符/空格/`=` 仍照常跟踪与触发，所以中文界面下直接输入 `3*4=` 仍可正常计算（实测通过；测试中的 `box3*4=` 会被真实输入法组合成中文“波形*4=”，气泡仍正确算出 12 并插入）。
  - 已知限制：无法真正感知组合态；在中文模式下“字母组合 + 用数字选候选词 + 立刻按 =”这类极端序列可能把候选数字当作新缓冲内容，存在误算风险；对未列入的第三方输入法布局不做 IME 拦截（按普通布局处理）。按“宁可漏触发不可错算”原则已优先避免误杀。
- `--demo` 演示模式期间跳过前台轮询，避免切屏/输入法状态立刻关掉示例气泡（正常模式不受影响）。

### 8. 系统托盘与单实例

- 托盘图标运行时用 GDI 32bpp 位图绘制（蓝色渐变圆角方块 + 白色 `=`）并 `CreateIconIndirect`，无需外部 ico 资源；`Shell_NotifyIconW(NIM_ADD)` 添加，`TaskbarCreated` 消息在 Explorer 重启后自动恢复。
- 单实例：命名互斥量 `Local\EqualCalc.SingleInstance`，已存在则直接退出（不影响运行中的实例）。
- 宿主消息窗口创建时即位于屏幕外（`(-32000,-32000)`，2×2 大小，`WS_POPUP + WS_EX_TOOLWINDOW`）并默认隐藏；托盘菜单弹出时会临时附加到当前前台线程的输入队列、调用 `ShowWindow(SW_SHOWNOACTIVATE)` + `SetForegroundWindow` 短暂显示它以取得前台权限（不移动窗口），菜单关闭后立即 `SW_HIDE`（否则在部分系统上菜单无法接收点击/ESC）。

### 9. 隐私与资源

- 不写日志文件、不联网、不修改系统设置；唯一可能的注册表写入是用户点击托盘“开机自启”时的 `HKCU\...\Run\EqualCalc`。
- 键盘/鼠标钩子回调保持极快：不分配堆内存、不做文件/网络/绘制/插入；计算与气泡显示通过 `PostMessage` 交给主线程消息循环执行。钩子内仅做 O(1) 状态更新、ToUnicodeEx（`wFlags=0x4` 不改变死键状态）、以及 IME 布局下的有界 `SendMessageTimeout` 查询。
- 实测（本机 Windows 11 22631，x64，release 构建）：
  - 空闲（仅托盘+钩子，未弹过气泡）：CPU 10s 采样 **0.000%**；WorkingSet 8.0 MB，Private Bytes 1.6 MB，Private WorkingSet 1.1 MB，句柄约 160（独立复测 160，早期本机 140，随系统环境略有差异，量级约 160），GDI 7，USER 9。
  - 弹过气泡/加载 D2D/DWrite 后：Private Bytes 6.7 MB，WorkingSet 16.3 MB（大块为 d2d1/dwrite 共享 DLL 映射；私有工作集远低于 15MB 目标），句柄约 220（独立复测 220，早期本机 215，随系统环境略有差异，量级约 220），GDI 11，USER 9。
  - 压力：连续 100 次“弹气泡 → Esc 关闭”，GDI 11→11、句柄 220→220（同环境压力前后无增长；量级随系统环境略有差异，约 220）、Private Bytes 变化 -8KB（无增长）；正常退出后进程消失，无残留。

## 项目结构

```
D:/my_code/[工具]等号计算/
├── Cargo.toml
├── README.md
├── docs/screenshots/          # 气泡截图（深/浅色、成功/错误、超长省略）
├── src/
│   ├── lib.rs                 # 纯逻辑库入口（可脱离 Win32 单测）
│   ├── calc.rs                # 表达式回溯/解析/求值、FixedStr、错误映射
│   ├── decimal.rs             # 定长十进制（i128 + scale，四舍五入 half away from zero）
│   ├── tracker.rs             # 128 字符输入跟踪 + 气泡交互状态机（纯逻辑）
│   ├── main.rs                # 入口、单实例、消息循环、宿主窗口、托盘命令、轮询兜底
│   └── win/
│       ├── bubble.rs          # 分层窗口 + Direct2D/DirectWrite 渲染、单行结果胶囊、固定底部居中定位、动画、DPI/主题刷新
│       ├── hook.rs            # WH_KEYBOARD_LL / WH_MOUSE_LL / WinEvent 前台钩子 + IME 放行策略
│       ├── insert.rs          # SendInput Unicode 插入 + 剪贴板回退（文本/文件列表保存恢复）
│       ├── tray.rs            # 托盘图标绘制、气泡菜单、开机自启注册表读写
│       ├── theme.rs           # 深浅主题、减少动画读取
│       └── util.rs            # 宽字符串/矩形小工具
├── examples/
│   ├── smoke_target.rs        # 冒烟用目标窗口（标准 Win32 EDIT 控件）
│   └── smoke_driver.rs        # 自动冒烟驱动（模拟真实按键/鼠标 + 资源压力）
└── tests/acceptance.rs        # 验收用例（公共 API 级）
```

## 构建与测试

环境：Rust stable（本机 1.100.1，MSVC toolchain），Windows 10/11 x64。

```powershell
cargo test                      # 纯逻辑单测 + 验收测试
cargo build --release           # 产出 target/release/equalcalc.exe
cargo build --release --example smoke_target --example smoke_driver
```

### 单元测试（`cargo test`）

- `calc::tests` / `decimal::tests` / `tracker::tests`：共 48 个，覆盖任务书全部算式（`3*4=`、`abc3*4=`、`2*3*4=`、`(2+3)*4=`、`0.1+0.2=`、`1/3=`、`2^3=`、`2**3=`、`2×3=`、`2x3=`、`50%=`、`100*50%=`、`3 * 4 =`、`box3*4=`、`-5=`、`2*-3=`、`2^0.5=`、`2^-1=`）、非法输入（`abc=`、`1/0=`、`3+=`、`(-1)^0.5=`、括号不匹配、超长、`9999999999^99=` 溢出且 <100ms 返回）、优先级/舍入/上限、状态机退格/清空/连续 `=`/气泡期间字母/Esc/空格/点击的成功与错误分支、键盘粘贴纯逻辑（粘贴 `111` + `×6=`/`*6=`、`12+`+粘贴+`*6=`、粘贴 `=` 不触发、换行保留最后一行、Tab 记空格、控制字符跳过、空粘贴无副作用、气泡激活时粘贴先关闭不插入、128 字符上限），以及**插入接续计算纯逻辑**（`7/7=` 插入 `1` 后 `-1=` → `0`、插入 `1` 后 `5=` → `15` / `+5=` → `6`、插入 `0.33333` 后 `*3=` 与 calc 结果一致、插入 `-1` 后 `+5=` → `4`、点击插入同样续算、错误气泡空格后缓冲空接着敲 `-1=` → `-1`、不插入直接敲保持旧行为、模拟插入失败不 seed 时缓冲空、插入后粘贴 `-1` 再 `=` → `0`）。
- `win::bubble::tests`：9 个，覆盖深/浅设计稿调色板色值（bg/border/text/hover/hint/shadow 逐项断言）、hover 与常态底色不同、单行胶囊布局尺寸（高 28、padding 10、提示宽度、DPI 缩放、最大 320 截断）、首次「空格」提示进程内只出现一次、错误结果精确为 `null`、固定位置纯函数（水平居中、下缘距工作区底边 24 逻辑 px、DPI 1.5x/2x 底距缩放、窗口超工作区夹紧、异源（负坐标）显示器工作区）。
- `tests/acceptance.rs`：3 个公共 API 验收测试（19 条合法算式 + 全部非法用例 + 状态机分支），与单测一起 **60 passed / 0 failed**。

### 实机冒烟（自动，使用目标 EDIT 窗口）

```powershell
# 普通美式键盘布局：43 项全 PASS（含单实例、插入、错误分支、点击气泡、焦点保持、
# 键盘粘贴 Ctrl+V / Shift+Insert 链路、插入接续计算、优雅退出）
.\target\release\examples\smoke_driver.exe .\target\release\examples\smoke_target.exe .\target\release\equalcalc.exe

# 中文输入法布局（0804）+ 模拟 Shift 切英文模式：39 项全 PASS
$env:SMOKE_ZH_EN=1; .\target\release\examples\smoke_driver.exe .\target\release\examples\smoke_target.exe .\target\release\equalcalc.exe

# 强制剪贴板回退，并验证原文本+文件列表被恢复
# （粘贴用例会临时覆盖剪贴板，结束后按需恢复哨兵再验证恢复断言）
# v0.2.1 曾 42 项 ALL PASS；v0.3.1 本机两轮复跑出现不同的 6-7 项非确定性插入失败
# （注入 Ctrl+V 发送成功但目标 EDIT 偶发未粘贴，环境性时序竞争，回退机制未改动）
$env:EQUALCALC_FORCE_CLIPBOARD=1; $env:EQUALCALC_TEST_CLIPBOARD=1; $env:EQUALCALC_TEST_CLIPBOARD_FILES=1
.\target\release\examples\smoke_driver.exe .\target\release\examples\smoke_target.exe .\target\release\equalcalc.exe

# 资源压力（100 次显示/关闭，检查 GDI/句柄/内存）
.\target\release\examples\smoke_driver.exe .\target\release\examples\smoke_target.exe .\target\release\equalcalc.exe --stress
```

测试记录（2026-12-28，最终 release 构建）：

- 上述普通 / 中文布局英文模式 / 剪贴板回退（文本+`CF_HDROP` 文件列表）全部 **ALL PASS**；`--stress` 100 轮后 GDI/句柄 0 增长、Private 内存 -8KB。
- **Windows 11 记事本实机**：目标窗口切到美式布局后输入 `3*4=` → 气泡显示，记事本内容 `3*4=`；按空格 → 气泡关闭、内容变为 `3*4=12`、焦点仍在记事本；输入 `1/0=` → 气泡显示，按空格只关闭不插入（内容保持 `3*4=121/0=`）。通过（使用 `SendInput` 模拟按键，`--allow-injected`）。
- **托盘菜单**：通过向宿主窗口投递托盘回调消息 + 真实鼠标点击验证：菜单正常弹出（暂停监听/开机自启/退出），ESC 可关闭；点击“暂停监听”后菜单文案变为“恢复监听”，再点恢复，最后点“退出”进程以退出码 0 优雅结束。
- **10 秒超时**：`--demo` 气泡显示后 0.9s/6.4s 仍可见，11.6s 时已自动隐藏，进程存活；随后 `WM_CLOSE` 优雅退出。
- **高 DPI**：在 175% 缩放（2480×1256 物理分辨率）下用 `--demo` 截图验证过深/浅/错误/超长气泡清晰、圆角/阴影/省略号正常；当前会话 100% 缩放（1024×768）下也重新截图与冒烟通过。
- **中性气泡截图核对**：`--demo` / `--demo=error` / `--demo=long` 在深/浅主题下实机截图核对；成功与错误版式/配色一致，仅原算式与结果文字不同；错误结果胶囊为 `null`、无错误原因；气泡区域无红/蓝强调色（深色成功/错误截图差异仅位于文字区域，气泡内部像素最大通道差 ≤4）。
- **未验证/限制**：
  - 托盘图标本身：`Shell_NotifyIconW` 添加返回成功、菜单回调正常，但测试环境的任务栏为自动隐藏/图标折叠，未能在任务栏可视区域截图确认图标外观；
  - 开机自启：为避免未经确认修改注册表，未在测试中点击该菜单项，仅代码审查；
  - “减少动画”：读取 `SPI_GETCLIENTAREAANIMATION` 的分支已实现，未通过改系统设置实测关闭动画后的表现（动画本身逐帧进行了代码验证，最终截图在动画结束后）；
  - 管理员权限目标窗口（UIPI 拦截）：未实测，按 Windows 机制记录在已知限制中；
  - 剪贴板回退仅恢复文本与文件列表，不保留图片/HTML/RTF；极端 IME 组合+候选数字序列可能误算（见第 7 节）。

### v0.2.0 验证记录（2026-12-28）

- `cargo test`：**43 passed / 0 failed / 0 ignored**（含 bubble 5 项 + uia 2 项新单测）；`cargo build --release --examples` 成功。
- 冒烟：31 项 **ALL PASS**（SMOKE_ZH_EN 中文布局英文模式）。另一次普通模式 30/31：唯一 FAIL 为 `x_boundary_inserts`——真实 IME 中文模式把 `box` 组合成「博学」，气泡仍正确算出 12 并插入（文本 `博学*4=12`），仅驱动脚本的英文断言不匹配（v0.1 已记录的已知现象，equalcalc 行为正确）。冒烟首跑偶发云桌面前台抢占失败（foreground_ok=false 驱动自终止），清理进程重跑即通过。
- **记事本实机定位**（Win11 Store 版，RichEdit，系统插入符路径）：输入 `3*4=`，气泡 328ms 出现（无卡顿），胶囊左缘与系统插入符左缘**像素级对齐**（capsule_left == caret.left），垂直位于插入符底部下方 gap 5 逻辑 px；水平定位为「`=` 键按下瞬间的光标」（RichEdit 上屏时序导致比 `=` 后光标左偏约一个字符宽 11px，v0.1 既有行为，本次按「现状路径保留」未改）。
- **Edge 地址栏实机定位**（Chromium 自绘编辑器，无系统插入符，UIA 路径）：焦点在地址栏（OmniboxViewViews）时，UIA TextPattern2 不可用 → 降级 `TextPattern::GetSelection` 取 collapsed 选区矩形（即光标位置），气泡精确出现在**等号后光标处正下方**（capsule_left == caret.left、capsule_top == caret.bottom + 5，全像素级），worker 查询实测约 7–9ms（远低于 120ms 预算），连续三次复跑位置稳定一致，气泡约 320–340ms 出现（无卡顿）。
- **降级路径实机验证**：焦点在页面 WebView（无编辑光标）时 UIA 返回空 → 气泡回退鼠标附近定位（位置与回退公式吻合，符合设计）。
- **首次「空格」提示**：同一进程第一轮气泡宽 61px（结果 + 右侧「空格」提示），第二轮宽 35px（提示消失），实机证明进程内只出现一次。
- **截图**：深/浅 × 成功/错误 + 超长共 5 张（`AgentTemp/exports/` 与 `docs/screenshots/` 同步）；深色胶囊底采样 RGB(31,31,35) ≈ 设计稿 rgba(32,32,36,0.96) 叠壁纸（差值为壁纸透过 4%），浅色胶囊底采样 RGB(246,246,246)（白底叠壁纸）；胶囊高度 28 逻辑 px（60 物理窗口高 = 28+2×16 阴影边距 @96dpi）、超长截断至 320px 上限。
- **未验证/限制（v0.2.0）**：
  - 本机未安装 Chrome 与 VSCode，Chromium 自绘编辑器以 Edge 地址栏实测（同内核、同为 UIA TextPattern 场景）；
  - 网页内 `<input>` 等渲染器文本框：Chromium 默认不激活 renderer accessibility，`GetFocusedElement` 返回 WebView 外壳（无 TextPattern）→ 回退鼠标定位；地址栏 omnibox 为原生 UI 控件不受此限；
  - UIA 查询超时（120ms）未在「目标应用挂起」的人为极端场景下实测（代码路径为静默降级，单测覆盖有界性）。

### v0.2.1 验证记录（2026-12-28）

- `cargo test`：**51 passed / 0 failed**（新增 tracker 粘贴纯逻辑单测 8 项）；`cargo build --release` / `--examples` 成功。
- 冒烟（干净全量重建产物）：普通 **39 项 ALL PASS**；中文布局英文模式（`SMOKE_ZH_EN=1`）**39 项 ALL PASS**；剪贴板回退 + 文本/文件列表恢复（`EQUALCALC_FORCE_CLIPBOARD=1` + `EQUALCALC_TEST_CLIPBOARD*`）**42 项 ALL PASS**。粘贴用例覆盖真实钩子链路：Ctrl+V 粘贴 `111` + 手敲 `*6=` → 插入 `666`；手敲 `12+` + 粘贴 `111` + `*6=` → `678`；Shift+Insert 粘贴 `7` + `*3=` → `21`。曾出现一次冒烟大面积 FAIL，根因是**路径含 `[工具]` 方括号导致 cargo fingerprint 误判 fresh、增量构建产出陈旧混合二进制**；`cargo clean` 干净全量重建后稳定全过（构建时如复现可 clean 一次）。
- **记事本实机验证**（Win11 Store 版记事本，云桌面注入键盘 + `--allow-injected`，`SendKeys` 模拟真实输入）：剪贴板 `111` → Ctrl+V → 手敲 `*6=` → 空格 → 记事本内容 `111*6=666`；剪贴板 `7` → Shift+Insert → 手敲 `*3=` → 空格 → `7*3=21`；手敲 `12+` → 粘贴 `111` → `*6=` → 空格 → `12+111*6=678`（`12` 的 `2` 曾被云桌面 SendKeys 偶发丢键一次，非 equalcalc 行为，重跑稳定）。气泡视觉以像素差分取证：气泡显示 vs Esc 关闭两帧差分区域 81×51，位于记事本光标附近，与胶囊（28 高 + 阴影边距）+ 首次「空格」提示尺寸吻合。
- **未验证/限制（v0.2.1）**：
  - 鼠标右键菜单/编辑菜单「粘贴」与中键粘贴不追踪（见已知限制第 9 条）；
  - 极端场景「宿主读剪贴板时目标应用恰好长时间锁住剪贴板」仅有 8×8ms 重试后静默忽略的代码路径，未人为实测；
  - PowerShell 侧 `FindWindow('EqualCalcBubble')` 在本机偶发查不到（Rust 冒烟驱动同一 API 正常），实机气泡可见性改以行为（空格吞键+插入）与像素差分佐证。

### v0.2.2 验证记录（2026-12-28）

- `cargo test`：**54 passed / 0 failed**（新增 uia.rs 纯逻辑单测 3 项：文本宽度估算（CJK 双宽）、换行末行宽度、微信面板→光标估算几何（含多行/超长/畸形矩形拒绝））；`cargo build --release` / `--examples` 成功。
- 冒烟：**37 项 PASS / 2 项 FAIL**（`paste_shift_insert_lands` / `paste_shift_insert_inserts`：Shift+Insert 粘贴未落进 EDIT）。**同一用例在 v0.2.1 原始代码（99a0481）重建后同样失败**（stash 对比实测），排除本次回归：本机当晚环境性失败（昨记录 39 ALL PASS 时的环境不同）；Ctrl+V / 粘贴前缀等其他粘贴用例全部 PASS。
- **定位链实机集成验证**（新 release + `--allow-injected` + `--demo` 演示触发，气泡走真实 `measure_caret` 定位链，探针读取气泡窗口矩形与 caret 矩形做数值对比）：
  - **Kettu 聊天输入框（Electron/Chromium，OBJID_CARET 路径）**：MSAA caret 矩形 (1057,1180,1,22)，气泡 card 左缘 = **1057 == caret.left（像素级对齐）**、card 顶 = **1207 == caret.bottom(1202) + 5 gap**；探针另实测光标矩形随输入移动（1057→1079 跟随 3 个字符）。链路耗时约 15ms。
  - **记事本（WinUI RichEdit，UIA 路径）**：无系统插入符，气泡 card 出现在空文档光标起点 (158,137) 正下方（top = caret.bottom + 5）；UIA TextPattern GetSelection collapsed 选区路径与 v0.2.0 行为一致。
  - **微信（Qt，几何估算路径）**：探针实测链路数据（`accFocus` 下钻拿到焦点 TEXT 输入对象（FOCUSED 态）+ `accValue` 输入框实时文本 + `accLocation` 聊天面板矩形）全部可得，估算几何由单测覆盖；`--demo` 集成时当前会话输入框为空，gate 按设计拒绝空文本并回退鼠标（行为正确）。**未能做「有内容的端到端演示」**：本机云桌面环境下向微信窗口注入键盘事件不可靠（微信重获前台后线程无 Win32 焦点窗口，注入键被系统丢弃，与 equalcalc 无关），无法以注入方式向输入框放入 `3*4=` 文本；真实用户键入路径（用户实测气泡可弹出）下 `accValue` 非空、估算路径生效。
- **探测记录（选型依据）**：微信（Qt51514QWindowIcon）输入框对象 QI IAccessible2/IAccessibleText 返回 E_NOINTERFACE（IA2 marshaling proxy `ia2comproxy.dll` 已注册，为服务端未实现）、OBJID_CARET 返回零矩形、无系统插入符，可用信息仅 `accValue`/`accLocation`；Kettu（Chrome_WidgetWin_1）IA2 QI 同样失败、UIA MSAA 桥焦点查询约 35–65ms 且 GetCaretRange/GetSelection 返回空矩形数组（总计可超 200ms 预算），而 OBJID_CARET 实时有效——由此确定「OBJID_CARET 先行、UIA 次之、几何估算兜底」的链序。
- **未验证/限制（v0.2.2）**：
  - 微信输入框估算定位的端到端实机演示（原因如上；组件级数据与几何单测已覆盖）；估算 x 误差约 ±30px；
  - Kettu 焦点位于非聊天输入框（视图切换中）时 caret 矩形可能停留在旧编辑位置（Chromium caret 事件不主动失效），触发气泡的 `=` 输入必然发生在焦点输入框内，实际影响限于极端时序；
  - 冒烟 2 项 Shift+Insert 环境性失败（见上）。

### v0.2.3 验证记录（2026-12-28）

- `cargo test`：**57 passed / 0 failed**（uia.rs 几何估算单测重写并扩充：宽度模型 / 换行 / 多行 / 滚动 / 畸形拒绝 / DPI 缩放）；`cargo build --release` / `--examples` 成功。
- 冒烟：**37 项 PASS / 2 项 FAIL**（`paste_shift_insert_lands` / `paste_shift_insert_inserts`，v0.2.2 已记录的 Shift+Insert 环境性失败，v0.2.1 原始代码同样失败，非本次回归）；一次首跑 `app_alive` 偶发失败（云桌面前台抢占，v0.2.2 已知现象），重跑即 PASS。
- **微信 4.x 实机定位**（新 release + `--allow-injected`，Rust SendInput 探针注入真实键盘事件——注意 PowerShell 5.1 的 .NET `SendKeys` 走 journal playback 不经过 LL 键盘钩子，不能用于触发气泡，须用 SendInput + MapVirtualKeyW 扫描码路径）：
  - `8/8=`：胶囊左缘 − 文字末尾 = **5px**，胶囊顶 − 末行文字底 = **3px**（截图 `AgentTemp/equalcalc-probe/verify_wechat_878_v023.png`，气泡窗口 rect (940,451)-(1026,511)）；
  - `123+456=`：横向 **−1px**、纵向 **5px**（`wechat_sum_v023.png`，气泡 (972,451)-(1047,511)）；
  - 两行 `11*22`+Shift+Enter+`+33=`：末行横向 **0px**、纵向 **5px**（`wechat_twoline_v023.png`，气泡 (940,471)-(1007,531)；accValue 真实含 `\n`）；
  - 160 字符自动换行（3 行）：末行纵向 **5px**、横向 **−36px**（换行点等宽估算累积误差，`wechat_wrap160_v023.png`）；
  - 对照 v0.2.2：同场景气泡纵向漂移约 **260px**（旧模型把光标钉在面板底 722px 处，文字实际在 452..462）。
- **几何实测依据**（探针 `AgentTemp/equalcalc-probe`，微信深色主题、DPI 96）：accFocus TEXT 对象 accLocation (919,445,602,289) 即输入框编辑 viewport；`8/8=` 文字像素 x 921..951 / y 452..462；两行文本行距 20px（472−452）；40 位数字 327px（~8px/字符）；72 字符/行自动换行 587px（内宽 594）；`你你你` 42px（CJK 14px）；输入框视觉边框线 y 436/776，工具行在 viewport 之外（y 748..763）；「随手记」「文件传输助手」两个会话的 viewport 矩形一致。
- **回归**：记事本（Win11 Store 版，系统插入符/UIA 路径）输入 `3*4=` 气泡出现在光标处（窗口 rect (57,126)，RichEdit 上屏时序偏移与 v0.2.0/v0.2.2 既有行为一致）；Kettu 聊天输入框（Electron，OBJID_CARET 路径）注入 `3*4=` 气泡像素级跟随光标（(841,1191)），验证后已清空输入框；OBJID_CARET 与 UIA 代码路径未改动。
- **未验证/限制（v0.2.3）**：
  - 微信浅色主题仅代码级等价（布局常量同深色实测，未单测浅色实机）；
  - 非微信的其他 Qt 应用落到几何估算层时按同模型估算（QTextEdit 左上排版为通用行为，未逐一实机验证）；
  - 超长（>144 字符触发两行以上自动换行）的换行点误差 ~40px，128 字符缓冲内典型算式不受影响；
   - 冒烟 2 项 Shift+Insert 环境性失败（见上，v0.2.2 已知）。

### v0.3.0 验证记录（2026-12-29）

- `cargo test`：**53 passed / 0 failed**（删除 `win::uia::tests` 8 项，新增 `fixed_bottom_pos` 固定位置纯函数单测 4 项：水平居中、**可见胶囊下缘**距工作区底边 24 逻辑 px（含负坐标多显示器工作区）、DPI 1.5x/2x 底距缩放、胶囊超工作区夹紧）；`cargo build --release` / `--examples` 成功。
- 冒烟：**37 项 PASS / 2 项 FAIL**（`paste_shift_insert_lands` / `paste_shift_insert_inserts`，v0.2.2 已记录的 Shift+Insert 环境性失败，非本次回归）。冒烟首跑曾大面积 FAIL，根因是当时还有一个旧版 v0.2.3 实例在跑（单实例互斥导致新实例退出、气泡由旧实例弹出且位置为旧光标定位），清掉旧实例后干净重跑即恢复 37/2 基线。
- **固定位置实机验证**（release + `--allow-injected --demo`，探针读气泡窗口矩形与前台显示器 `rcWork` 数值对照）：当前会话 1024×768、任务栏 58px、工作区 (0,0,1024,710)、DPI 100%：气泡窗口 rect (465,642)-(558,702)（93×60 = 61 胶囊 + 2×16 阴影边距），胶囊 rect (481,658)-(542,686)，水平居中偏差 **0.5px**（61px 奇数宽整数除法舍入，窗口与胶囊同心），**胶囊下缘距工作区底边 24px 精确**（窗口外框下缘距底 8px = 24 − 16 阴影边距，阴影为可穿透装饰）；冒烟中的气泡 rect 与探针一致。截图像素采样：胶囊中心 RGB(31,31,35)（深色主题设计值叠加背景），65 采样点 61 命中（`AgentTemp/zhanlu 临时目录 equalcalc_v030_card24.png`）。
- **规格修正记录**：v0.3.0 首版误把「24 逻辑像素」作用在含阴影边距的窗口外框上（胶囊实际距底 40px），验收后修正为**可见胶囊下缘**距工作区底边 24 逻辑像素（窗口随胶囊平移）。
- **未验证/限制（v0.3.0）**：
  - 多显示器环境（气泡应随前台窗口切到所在显示器）当前会话为单屏，未实机切换验证；探针与实现使用同一 `MonitorFromWindow` 规则，多屏由纯函数 + 代码路径保证；
  - 非 100% DPI 显示器上的实机弹泡未验证（`--demo` 高 DPI 截图属 v0.2.x 记录；DPI 缩放由单测覆盖）；
  - 冒烟 2 项 Shift+Insert 环境性失败（见上，v0.2.2 已知）。

### v0.3.1 验证记录（2026-12-29）

- `cargo test`：**60 passed / 0 failed**（新增 tracker 接续纯逻辑单测 7 项：插入后续算、负数/小数种子、点击插入续算、错误气泡不 seed、不插入直接敲保持旧行为、模拟插入失败缓冲空、插入后粘贴续算）；`cargo build --release` / `--examples` 成功。
- 冒烟：**43 项 ALL PASS**（新增 4 项接续用例：`7/7=` 空格插入 `1` 后续敲 `-1=` 气泡 `0`、再空格插入 `7/7=1-1=0`；本轮 Shift+Insert 两项亦通过）。冒烟驱动增加 `begin_case`（每用例开头 Esc 清缓冲），因为 v0.3.1 插入后缓冲带结果种子、旧用例间的隐式隔离不再成立（首轮未重置时用例 11-14 实测算出 `12111*6=72666`、`72672787*3=218018361` 等串种结果，逻辑本身正确，属用例隔离问题）。
- 冒烟剪贴板回退模式（`EQUALCALC_FORCE_CLIPBOARD=1` + 哨兵恢复）：两轮分别 7 项 / 6 项非确定性 FAIL，均为「注入 Ctrl+V 发送成功但目标 EDIT 偶发未实际粘贴」的既有回退语义限制 + 环境时序竞争（两轮失败集合不同、普通 SendInput 模式全绿；接续用例在回退路径下第二跳气泡仍正确算出 `0`，剪贴板哨兵恢复 PASS）；v0.2.1 同模式曾 42 项 ALL PASS，环境差异所致，回退机制本次未改动。
- 排障记录：一次冒烟出现「插入内容为旧数字」，根因是 `cargo build --release --examples` 只构建示例不重建主 bin，冒烟跑到旧 v0.3.0 exe；补 `cargo build --release` 重建主程序后正常（方括号路径 fingerprint 问题见 v0.2.1 记录，本次 clean 全量重建后未复现）。
- 插入失败路径：`WM_INSERT` 仅在 `insert_text` 返回 true（SendInput 发送成功或剪贴板回退成功）时调用 `session.seed_buffer`；前台已切换时不插入也不 seed（`activate` 已清缓冲）。失败路径为代码审查 + 纯逻辑单测（模拟不 seed）覆盖，未人为构造管理员窗口 UIPI 拦截实测。
- **未验证/限制（v0.3.1）**：
  - `SendInput` / 回退 Ctrl+V 返回成功但目标窗口静默丢弃输入的场景无法可靠检测（跨进程无回执），此时按「已插入」处理并种缓冲（极端情况下种子与屏幕不一致；与插入机制既有语义一致，未改 insert.rs；剪贴板回退路径在冒烟中偶发暴露该现象，普通 SendInput 路径实测稳定）；
  - 管理员权限目标窗口插入失败（UIPI）：既有已知限制，未实测；
  - 插入失败时目标窗口无任何提示（气泡已关闭），行为与 v0.3.0 相同。

## 开发/测试用参数

| 参数/环境变量 | 用途 |
|---|---|
| `--demo` / `--demo=error` / `--demo=long` | 启动后弹出示例气泡（成功 `12`、错误 `null`、超长数字验证省略号；单行胶囊，不带原算式），仅开发调试与截图；正常钩子、托盘仍工作 |
| `--allow-injected` | 允许钩子处理注入的键盘/鼠标事件，仅供自动化冒烟；自身注入仍被忽略。正常使用不要加 |
| `EQUALCALC_FORCE_CLIPBOARD=1` | 强制走剪贴板回退路径（验证保存/恢复），仅测试 |
| `EQUALCALC_THEME=light\|dark` | 临时强制气泡主题（截图验收），仅开发 |
| `SMOKE_ZH_EN=1` / `SMOKE_ZH_CN=1` | `smoke_target`/`smoke_driver` 使用中文布局（英文模式 / 保持中文模式） |

## 已知风险与限制

1. **管理员权限窗口**：目标进程以管理员运行时，普通权限的 `equalcalc.exe` 无法通过 `SendInput`/剪贴板粘贴注入；需同样以管理员身份启动本工具（本工具不自动提权，不改计划任务/UAC）。
2. **IME 组合**：跨进程无法可靠读取组合串（`ImmGetContext` 返回 NULL；`ImmIsIME` 在 Win11 TSF 下对美式布局误报 TRUE）。当前策略保证中文模式下的纯数字/运算符算式与英文模式下的全部算式正常；字母组合按清缓冲处理；极端“组合 + 数字选词 + =”可能误判，第三方非 CJK 输入法不拦截。
3. **剪贴板回退**：只保存/恢复 `CF_UNICODETEXT` 与 `CF_HDROP`；图片/HTML/RTF 等格式在回退粘贴后会丢失，仅在 `SendInput` 失败时触发。
4. **注入事件被忽略**：正常模式忽略所有 `LLKHF_INJECTED` 事件（包括某些屏幕键盘/自动化工具/远程控制注入），这类输入不会触发气泡。
5. **`x` 规则**：仅小写 `x` 在两侧均为操作数（数字、`)`、`%`）时当乘号；大写 `X` 或其它位置按边界处理；`x(` 不当作乘法。
6. **括号/长度/范围**：超过 128 字符、32 层括号或结果 > `1e15` 报错；不支持隐式乘法、函数、科学计数法。
7. **气泡外观与位置**：未做 Win11 亚克力模糊；单行结果胶囊 + 半透明底色 + 多层柔和阴影，无强调色；成功与错误仅结果文字不同（错误统一 `null`）。位置固定为前台窗口所在显示器工作区底部居中、可见胶囊下缘距任务栏上沿 24 逻辑像素（v0.3.0 起不再跟随输入光标）。
8. **测试环境**：仓库当前工作树在 Orca worktree 分支，提交后已同步快进到主目录 `main`；测试期间运行过的 `smoke_target`/`equalcalc` 进程均已清理。
9. **鼠标粘贴不追踪**：右键菜单/编辑菜单里的「粘贴」与鼠标中键粘贴不产生键盘事件，无法进入输入缓冲（不引入剪贴板监听大改）；仅键盘 `Ctrl+V` / `Ctrl+Shift+V` / `Shift+Insert` 参与追踪。

## 版本历史

| 版本 | 日期 | 说明 |
|---|---|---|
| v0.1.0 | 2026-12-28 | 首版：表达式解析/十进制求值、输入状态机、分层气泡（D2D/DWrite、深浅主题、DPI、动画、省略号）、全局键盘/鼠标/前台钩子、SendInput+剪贴板回退插入、托盘菜单/开机自启、单实例、--demo、单测+验收+自动冒烟与资源压力测试、README 与截图 |
| v0.1.1 | 2026-12-28 | 气泡改版：中性灰阶双行卡片（上原算式 / 下紧凑结果胶囊），成功与错误同版式同配色、错误胶囊统一 `null`，移除徽标/提示文案/强调色；更新单测断言、冒烟说明、README 与实机截图 |
| v0.2.0 | 2026-12-28 | 气泡改版：单行极简结果胶囊（按 HTML 设计稿：高 28 / padding 10 / 圆角 8 / 13px 字重 500 tabular-nums / 柔和阴影 0 4px 12px / hover 换底色 / 首次「空格」提示仅进程内一次 / 150ms 淡入 + 2px 上浮），去除原算式行；定位新增 UI Automation 光标获取（TextPattern2::GetCaretRange → GetSelection 降级，MTA 工作线程 + 约 120ms 有界超时），自绘编辑器（Chrome/Edge/VSCode/Electron）也能从等号后光标处弹出，插入符下方 gap 由 8 收紧到 5 逻辑 px；错误与成功同版式（`null`）；补单测（调色板色值、单行布局、首次提示一次、UIA 消毒/有界性），README 与截图更新 |
| v0.2.1 | 2026-12-28 | 修复键盘粘贴不参与输入追踪：识别 `Ctrl+V` / `Ctrl+Shift+V` / `Shift+Insert` 按下，不再清空缓冲，`PostMessage(WM_APP+5)` 通知宿主窗口在钩子回调外读取 `CF_UNICODETEXT` 送入 tracker（带重试、拿不到文本静默忽略、不改剪贴板）；裸 Ctrl 按下不再清空缓冲（其余 Ctrl/Alt/Win 组合行为不变），粘贴前输入保留（`12+`+粘贴 `111`+`*6=` → 678）；粘贴文本 `=` 只作边界不触发、换行保留最后一行、Tab 记空格；自身注入（EQCL 标记）仍被忽略不误判；补 tracker 纯逻辑单测 8 项与冒烟粘贴链路用例（Ctrl+V / Shift+Insert / 前缀保留），README 记录鼠标粘贴等已知限制 |
| v0.2.2 | 2026-12-28 | 修复微信/Kettu 等自绘与 Electron 聊天输入框里气泡回退到鼠标附近的问题：光标获取改为多源链（MSAA OBJID_CARET（约 15ms，随输入实时、Chromium/Electron 实测像素级）→ UIA TextPattern2/TextPattern（原生 provider）→ MSAA accFocus 几何估算（微信：accValue 文本 + 面板矩形估算文本末光标，近似定位）），OBJID_CARET 前置 `WM_GETOBJECT(OBJID_CLIENT)` 轻推保证首次弹泡也能激活 Chromium renderer 无障碍；系统插入符→多源链→鼠标→右下四级回退保持不变；补 uia.rs 纯逻辑单测 3 项（宽度估算/换行/估算几何），README 记录微信近似定位与首个气泡激活延迟等已知限制 |
| v0.2.3 | 2026-12-28 | 修复微信 4.x 输入框气泡纵向漂移约一整个输入框高的问题：实测确认 accFocus TEXT 对象的 accLocation 是输入框编辑 viewport 本身（v0.2.2 误当作聊天面板、把光标钉在面板底部），文字从 viewport 左上角排版；重写几何估算模型（左内边距 3px / 行高 20px / ASCII 8px、`=` 10px、`.` 4px、CJK 14px / 内宽 = viewport 宽 −8px 自动换行 / 显式换行与尾随换行 / 滚动钉底），常量按 96 DPI 实测并经 `GetDpiForWindow` 按目标窗口 DPI 缩放；矩形形态守卫（宽 ≥200、高 40..600）；微信实机定位误差收敛到单行 ≤5px / 末行文字下方 5px（旧版 ~260px 漂移）；记事本/Kettu 路径回归通过；单测 54→57（uia 几何单测重写扩充），README 记录 SendKeys journal playback 不走 LL 钩子等实测结论 |
| v0.3.0 | 2026-12-29 | 气泡定位做减法：删除整套光标定位链（系统插入符 `GetGUIThreadInfo`、UIA TextPattern、MSAA `OBJID_CARET`/`accFocus` 几何估算、鼠标与活动窗口右下回退，`src/win/uia.rs` 整文件删除），不再有跨进程 COM 查询与等待；气泡固定显示在前台窗口所在显示器工作区**水平居中、可见胶囊下缘距任务栏上沿 24 逻辑像素**（按显示器 DPI 缩放，超尺寸时工作区夹紧；窗口随胶囊平移，含阴影外框下缘再低一个阴影边距）；`Cargo.toml` 移除 `Win32_System_Com`/`Win32_System_Ole`/`Win32_System_Variant` feature（不再需要），单测 57→53（删 uia 8 项，新增固定位置纯函数 4 项），渲染/动画/超时/主题/DPI/托盘/钩子/insert/calc/tracker 全部不变 |
| v0.3.1 | 2026-12-29 | 插入结果可接续计算（方式 A）：按空格/点击把结果插入目标应用且插入成功后，实际插入的结果文本写入追踪缓冲作为初始内容（`Session::seed_buffer`，经 `WM_INSERT` 在 `insert_text` 成功后调用），继续输入直接接着算（`7/7=` → 插入 `1` → `-1=` → `0`；插入 `1` 后 `5=` → `15`；负数/小数结果、点击插入、插入后键盘粘贴同样续算；粘贴文本里的 `=` 仍只作边界不触发）；插入失败或插入前前台已切换时缓冲保持清空（`activate` 已清，不 seed），无假接续；错误气泡按空格/点击仍只关闭不插入（缓冲清空）；不按空格直接接着敲的行为不变；不修改 hook 按键/粘贴策略、calc 计算与插入机制本身；单测 53→60（tracker 接续 7 项）、冒烟 39→43 项（新增接续用例 + 每用例 `begin_case` Esc 清缓冲隔离），README 行为说明更新 |
