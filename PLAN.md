# ClipLens 开发进度盘点与实施计划

> 2026-12-25 更新：**自有扩展体系（v0.2）已实现——替代原计划的「WebView2 沙箱跑 JS」方案，改用 QuickJS 按需即用即毁。**
> - **为什么改用 QuickJS 而不是 WebView2 沙箱**：用户核心红线是内存占用（不希望像 MioClip 那样涨到 30~80MB）。每个 WebView2 沙箱窗口都会拉起独立的 `msedgewebview2.exe` 渲染/GPU 进程（常驻几十 MB），而 QuickJS 在每次点击时用独立 worker 线程新建 `Runtime + Context`、跑完即销毁，**空闲时引擎常驻内存为 0**，也不新增任何 WebView2 进程或窗口。
> - **开发前已完成完整备份**（见 `D:\ClipLens-backups\2026-12-25_0822_pre-extension\`、zip 备份与 git 标签 `pre-extension-baseline`），绝不覆盖已安装的 `D:\Program Files\ClipLens\`。
> - 落地内容：`src-tauri/src/ext.rs`（清单、权限、参数、DPAPI 密钥、原子安装/更新回滚、zip 防路径穿越、目录热重载、URL 来源更新）、`src-tauri/src/ext_js.rs`（QuickJS 沙箱 + 同步宿主桥 `cliplens.*` + 超时/内存中断 + 内置 TextEncoder/btoa polyfill）、`ui/js/ext_settings.js` + `settings.html`（扩展管理页 + 4 模板 + AI 开发规范一键复制）、`ui/js/toolbar.js`（通用折叠子菜单与扩展路由）。
> - 内置「AI 写作」迁移为 `ai-writing` 内置扩展（提示词逐字复用 `config::writing_action`）；MioClip `Config.yaml` 导入转换器推迟到后续按需再做。
>
> 2026-12-24 09:12 更新：**v0.1.2 修复第二个根因：点击工具条动作后应用假死、后续划词不再弹出（同步命令里创建 WebviewWindow 导致主线程死锁）。v0.1.1 的修复保留，见第六节补充。**
>
> 2026-12-24 08:55 更新：**v0.1.1 已修复「划词弹出不稳定」（提前处理 Phase 2 首项，根因与验证见第六节）。**
>
> 2026-12-23 20:50 更新：**Phase 3 已执行（release exe + NSIS 安装包 + README 齐备），v0.1 待哥哥实机验收。**
> - release 构建成功（6.1MB）；NSIS 安装包 `bundle/nsis/ClipLens_0.1.0_x64-setup.exe`（1.91 MiB）；README 已完成。
> - 扩展性三条决策已拍板（见第五节）：WebView2 沙箱跑 JS、自研格式优先、先 v0.1 验收打包再 v0.2。
>
> 2026-12-23 20:10 更新：**Phase 0 与 Phase 1 代码及编译已完成，进入手动验收阶段（G2 前）。**
> - MSVC Build Tools（含 Win11 SDK 10.0.26100）安装完成；项目已绑定 `stable-x86_64-pc-windows-msvc` override。
> - 修复了自有 Rust 代码的 47 处编译差异（Emitter trait、`state()` 返回 `&'static AppState`、`CF_*` 移至 `Win32::System::Ole` 并转 u32、`GlobalFree`/`CloseHandle` 在 Foundation、Result 类型标注与闭包引用层级、channel 借用迭代）。
> - `cargo check` 与 `cargo build` 均 0 错误 0 警告通过，产出 `src-tauri/target/debug/cliplens.exe`（约 18MB）。
> - 启动冒烟测试通过：进程稳定运行不 panic、托盘与工具条窗口初始化正常、正确生成 `%APPDATA%\ClipLens\config.json`。
> - `npx @tauri-apps/cli@2.13.1` 可用，Phase 3 打包可直接使用。
>
> 2026-12-23 19:22 更新：哥哥已拍板 **MSVC 一次到位 + 核心闭环优先**。
> - 图标已生成：`src-tauri/icons/icon.ico`、`icon.png`（墨蓝 + 琥珀金放大镜）。
> - 已补齐：`ui/js/bubble.js`（含 toast 自动隐藏、钉住、复制）、`ui/ai.html`（含 `window.md` 与代码块复制，已通过 Node 语法与 XSS 转义测试）。
> - 已改进：新增 `show_toast` 命令让动作报错可见；默认黑名单加入终端/mstsc/keepass；设置页增加国内快译与黑名单提示。
> - 进行中：MSVC Build Tools 与 `stable-x86_64-pc-windows-msvc` 工具链安装中，装完跑 `cargo check` / `cargo build`。

> 盘点时间：2026-12-23 19:15
> 项目定位：Windows 全局划词工具条 + AI 助手（Tauri 2 + Rust 后端 + 原生 HTML/CSS/JS 前端，无 Node 前端构建链，通过 `withGlobalTauri` 直接调 IPC）。

---

## 一、当前进度盘点

### 1. 总体判断
- **代码完成度：约 80%–85%**（后端主体、设置页、工具条、AI 流式会话逻辑均已写出）。
- **可运行交付度：0%**。截至目前**从未编译出可执行文件，也未启动验证过一次**。
- 本次已实际执行 `cargo check` 验证：依赖下载正常，但在编译 `parking_lot_core` 时因 **`dlltool.exe` 缺失**而中断，尚未进入本项目的 Rust 代码检查（因此自有代码中可能还藏着类型/编译错误）。

### 2. 已有成果清单（代码已写完）

| 模块 | 文件 | 已实现能力 |
| --- | --- | --- |
| 程序入口与托盘 | `src-tauri/src/main.rs` | 配置目录初始化（`%APPDATA%\ClipLens\config.json`）、HTTP 客户端、全局状态、工具条窗口、托盘菜单（设置 / 打开配置文件 / 退出）、左键托盘打开设置 |
| 全局钩子与划词捕获 | `src-tauri/src/hook.rs` | `WH_MOUSE_LL` + `WH_KEYBOARD_LL` 低级钩子；拖拽（≥6px）或双击（450ms / 8px）触发；点外部/超距离/Esc/非修饰键自动隐藏；前台进程识别与黑名单过滤；捕获去抖与合并 |
| 剪贴板安全快照 | `src-tauri/src/clipboard.rs` | 打开重试；多格式快照与还原（拒绝有损 GDI 对象以免污染剪贴板）；模拟 Ctrl+C；序列号轮询检测变化；仅当剪贴板未被他人改动时才还原 |
| 窗口定位与置顶 | `src-tauri/src/win.rs` | 工具条、结果气泡、设置页窗口生命周期；`WS_EX_NOACTIVATE` 不抢焦点；显示器工作区边界钳制、底部空间不足时翻转到上方；前端自适应尺寸上报 |
| 内置/命令动作 | `src-tauri/src/actions.rs` | 复制、追加剪贴板、字数统计、打开链接、免 Key 快译（Google gtx）、外部命令（`{{text}}` 参数替换）、开机自启（注册表 `HKCU\...\Run`） |
| AI 流式会话 | `src-tauri/src/ai.rs` | OpenAI 兼容 `/chat/completions`；SSE 流式解析 + 非流式 JSON 容错回退；`reasoning_content` 思考链；90 秒无数据超时；手动停止保留已生成内容；多轮对话；切换服务商/模型重新生成；会话随窗口关闭清理 |
| 配置系统 | `src-tauri/src/config.rs` | JSON 原子写入（tmp+rename）、损坏备份 `.invalid.json`、2 秒轮询热重载、默认 DeepSeek 与 9 个默认动作 |
| 工具条前端 | `ui/toolbar.html`、`ui/js/toolbar.js` | 深色胶囊按钮条、动态尺寸上报显示 |
| 设置页前端 | `ui/settings.html`、`ui/js/settings.js`、`ui/shared.css` | 服务商增删改/启停/Key 显隐、动作增删改/上下排序/启停（内置/AI/命令三类表单）、通用参数（隐藏距离、垂直偏移、黑名单、快译接口、开机自启）、配置错误横幅 |
| AI 窗口前端脚本 | `ui/js/ai.js` | 多轮渲染、思考过程折叠框、Markdown 渲染入口（`window.md`）、流式 rAF 节流渲染、停止/重试、模型切换下拉、置顶切换、划词上下文折叠 |

### 3. 缺口与问题清单（阻塞项优先）

| 级别 | 问题 | 影响 | 证据/位置 |
| --- | --- | --- | --- |
| **P0 阻塞** | **Rust GNU 工具链缺 `dlltool.exe`** | 编译直接失败，产不出 exe。当前装的是 `stable-x86_64-pc-windows-gnu`，本机无 MSVC Build Tools、无 winget、无 MinGW binutils | `cargo check` 报错：`error calling dlltool 'dlltool.exe': program not found`（`parking_lot_core`） |
| **P0 阻塞** | **缺 `ui/ai.html`** | 所有 AI 动作（翻译、解释、问AI）点击后窗口构建失败或空白，AI 核心功能不可用 | `ai.rs:85` 打开 `ai.html`，`ui/` 下不存在 |
| **P0 阻塞** | **缺 `ui/js/bubble.js`** | `bubble.html` 引用了它；没有它结果气泡永远不会调 `bubble_show()`，复制成功提示、字数统计、快译结果都不会弹出 | `bubble.html:44` |
| **P0 阻塞** | **缺图标 `icons/icon.ico` 和 `icon.png`** | `tauri.conf.json` 引用了这两个文件，托盘又 `default_window_icon().unwrap()`；缺失会导致打包报错或运行时 panic | `src-tauri/icons/` 目录不存在 |
| **P1 体验** | `window.md` 未定义 | `ai.js:55` 调用 `window.md(text)`，需在 `ai.html` 内提供安全转义 HTML 的轻量 Markdown 渲染器 | `ui/js/ai.js` |
| **P1 体验** | 动作报错被前端吞掉 | `toolbar.js` 对 `run_action` 失败只 `console.error`，像“选中内容不像链接”“未配置服务商”等错误用户完全看不到 | `ui/js/toolbar.js:19` |
| **P1 安全** | 默认黑名单为空，终端有 Ctrl+C 误中断风险 | 在 Windows Terminal / cmd 中划词未选中文字时模拟 Ctrl+C 会向 shell 发送中断信号；需默认拉黑终端、远程桌面、密码管理器 | `config.rs` `Settings.blacklist` 默认 `[]` |
| **P1 网络** | 默认快译接口国内直连大概率不通 | 用户在国内（南阳），默认 `translate.googleapis.com` 常被阻断；建议保留可配置并明确提示，主推 AI 翻译或更换可达接口 | `config.rs` `d_translate()` |
| **P2 兼容** | 9 个默认按钮一字排开偏宽；管理员程序内无法划词（UIPI） | 小屏/高缩放屏工具条偏宽；任务管理器等高权限窗口里 SendInput 失效，属系统限制需写进说明 | 实测后调优 |
| **P2 细节** | 自有 Rust 代码尚未经过编译器检验 | `windows-sys` 0.59 句柄类型转换、`SetWindowsHookExW` 参数、`w.hwnd()` 等位置可能需修类型 | 工具链修好后跑 `cargo check` 验证 |

---

## 二、关键决策点（请哥哥拍板）

### 决策 1：Rust 构建工具链走哪条路？

| 方案 | 做法 | 下载/占用 | 优点 | 风险 |
| --- | --- | --- | --- | --- |
| **A：MSVC 官方路线（稳妥首选）** | 下载 `vs_BuildTools.exe` 静默安装 C++ 工具负载（`VCTools`），再 `rustup toolchain install stable-x86_64-pc-windows-msvc` 并设为默认 | 下载约 2–3 GB，C 盘占用约 5–7 GB（C 盘当前剩 69 GB，够用） | Tauri 2 + WebView2 在 MSVC 上是唯一官方主力支持路径，后续 `build`、NSIS 打包最省心 | 首次安装下载耗时较长（微软 CDN 国内速度通常不错） |
| **B：保留 GNU + 补 MinGW 工具（轻量快试）** | 下载 MinGW-w64 `binutils`（含 `dlltool.exe`/`ar.exe`）或精简 winlibs，解压到项目 `.tools/` 下，仅构建时加入 `PATH` | 下载约 30–100 MB，免系统安装 | 十几分钟内即可继续 `cargo check` | Tauri/wry 在 windows-gnu 上链接 WebView2 可能遇到坑；若踩坑仍需回退方案 A |

> **建议**：如果今晚想最快看到窗口弹出来，可以先 **B 快速验证 + 后台并行下载 A 兜底**；如果不想折腾两遍，直接 **A 一次到位**（安装等待期间 AI 照样写前端代码，互不耽误）。

### 决策 2：本轮开发范围边界
- **建议 v0.1 先收敛**：把「划词弹条 → 内置动作/命令 → AI 流式对话/追问 → 设置页可配置 → 打包出单 exe/安装包」跑通打磨稳，**不加**历史记录数据库、云同步、OCR 等重功能。
- 可选小增强（成本低、价值高，建议顺手做）：
  - 全局唤起快捷键（如 `Alt+C` 对当前选中文本直接弹条，靠 `RegisterHotKey` 几行代码）；
  - 配置导出/导入 JSON 备份（符合哥哥备份习惯）。

---

## 三、分阶段实施计划

### Phase 0：打通编译环境（P0，前置门槛）
1. 按拍板结果安装 MSVC C++ 工具链并切到 `stable-x86_64-pc-windows-msvc`，或补齐 GNU `binutils`。
2. 用 Python 生成 `src-tauri/icons/icon.png`（256×256 PNG）与 `icon.ico`（内嵌 PNG 的合法 ICO），设计简洁标识（墨蓝圆角方块 + 白色文本光标/放大镜元素）。
3. 验证 `npx --yes @tauri-apps/cli@2 --version`（已确认 npm registry 连通，最新 v2.13.1，可直接跑官方 CLI，无需 `cargo install` 编译 CLI）。
4. 运行 `cargo check`，逐个修掉自有 Rust 模块的编译错误与类型不匹配，直至 **0 error**。
   - **验收门槛 G0**：`cargo check` 全绿通过。

### Phase 1：补齐缺失文件，实现首次完整运行（P0）
1. **新建 `ui/js/bubble.js`**：
   - 启动调 `bubble_ready()` 拉取待显示数据，同时 `listen('bubble-data')` 接收后续推送（双保险不丢消息）；
   - 按 `title / text / toast / pinnable` 渲染；toast 隐藏空标题栏并在约 2.5 秒后自动 `bubble_hide`；普通气泡支持钉住（`bubble_pin`）与关闭（`bubble_hide`）；
   - 渲染后用 `requestAnimationFrame` 测量实际宽高调用 `bubble_show({ width, height })`。
2. **新建 `ui/ai.html`**：
   - 引入 `shared.css` 并补齐聊天页样式（`.msg-user`、`.msg-ai`、`.ai-body`、`.reasoning`、`.msg-context`、`.ai-tools`、`.error-box`、`.hint`、`.stopped-note` 等，匹配 `ai.js` 全部 DOM 结构与 ID：`actionName`、`modelSelect`、`pinBtn`、`msgs`、`input`、`sendBtn`）；
   - 实现 `window.md`：先做 HTML 转义防注入，再支持代码块（含复制按钮更佳）、行内代码、粗体、标题、有序/无序列表、链接、段落换行。
3. **补错误反馈与安全默认值**：
   - Rust 侧新增 `show_toast(text)` 命令（复用 `win::push_bubble`），`toolbar.js` 捕获 `run_action` 错误时调用它弹提示；
   - 默认 `blacklist` 加入 `windowsterminal.exe`、`cmd.exe`、`powershell.exe`、`pwsh.exe`、`mstsc.exe`、`keepass.exe`（若哥哥本地 `config.json` 已生成过，需同步合并说明）；
   - 设置页快译接口下方加一行提示：“默认 Google gtx 接口国内直连可能失败，建议直接用 AI 翻译或自填可用接口”。
4. **首次实机编译与冒烟测试**（AI 编译启动，哥哥手动验收）：
   - `cargo build` 直接产出 `target/debug/cliplens.exe` 运行测试（先不急着打安装包，迭代快）；
   - 验收清单：
     - [ ] 记事本/浏览器里拖选文字弹出工具条，不抢焦点、划词不消失；
     - [ ] 复制（弹 toast）、追加剪贴板（字符数提示）、字数统计气泡、打开链接、外部命令（如 Everything）正常，且剪贴板原内容被还原；
     - [ ] 在设置页填入 DeepSeek Key（或哥哥常用的中转站 OpenAI 兼容接口），测试「翻译」「解释」流式输出、思考链折叠、「问AI」追问、切换模型重新生成、停止保留内容；
     - [ ] 设置页修改动作顺序/启停即时生效；配置文件手改后热加载生效，写错 JSON 有横幅提示且不崩溃；
     - [ ] 点击外部 / 移开鼠标超距 / Esc 隐藏正常；黑名单程序内不弹；托盘菜单设置与退出正常。

### Phase 2：真实软件适配与细节打磨（P1，按实测反馈排期）
1. 按哥哥实测反馈修兼容问题：Chrome/Edge、VS Code、微信、Word、PDF 阅读器、Explorer 等场景下的误触发/不触发/选区丢失。
2. 工具条宽度自适应：最大宽度限制/折行或「仅图标」紧凑模式选项，小屏不遮字。
3. Ctrl+C 细节优化：如只取文本时避免富文本剪贴板闪烁、模拟按键时修饰键状态检查。
4. （可选）全局快捷键唤起（`RegisterHotKey` 注册 `Alt+C`）+ 配置 JSON 导入/导出按钮。
   - **验收门槛 G2**：哥哥日常高频 5–6 个软件中划词稳定可用，连续使用无卡死、无剪贴板污染。

### Phase 3：打包分发与文档收尾（P2）
1. `npx @tauri-apps/cli@2 build --no-bundle` 先出 release 单文件 exe（验证 release profile 下无 `debug_assertions` 差异问题）。
2. `npx @tauri-apps/cli@2 build` 打 NSIS 安装包（`installMode: currentUser` 已配好，免管理员安装）。若 NSIS 下载被网络卡住，提供「便携 zip（exe + 说明）」作为备选交付方式，或配置镜像重试。
3. 开机自启说明：开发期 `current_exe` 指向 `target\debug`，自启必须在 release 固定路径或安装后开启（或在 UI 加提示）。
4. 写简明 `README.md`：安装使用、配置说明、国内 API 建议、常见问题（管理员权限窗口因系统 UIPI 限制无法模拟 Ctrl+C，需以管理员身份运行 ClipLens；终端黑名单防误中断）。
   - **验收门槛 G3**：安装包在哥哥本机干净安装、卸载干净、重启自启正常。

### Phase 3 执行结果（2026-12-23 20:50）
- ✅ release 构建通过：`src-tauri/target/release/cliplens.exe`（约 6.1MB，编译 2m02s，0 错误）。
- ✅ NSIS 安装包产出：`src-tauri/target/release/bundle/nsis/ClipLens_0.1.0_x64-setup.exe`（1.91 MiB，currentUser 安装，装到 `%LOCALAPPDATA%\ClipLens`，开始菜单快捷方式，无桌面快捷方式）。
- ✅ README 完成：`ClipLens/README.md`（安装、首次设置、动作表、配置结构、常见问题、已知限制）。
- ✅ release exe 启动冒烟通过（进程常驻，读取既有 `%APPDATA%\ClipLens\config.json` 无报错）。
- ⏳ 待哥哥手动：用安装包装一次 → 实机验收清单（见 README/下表）→ 卸载干净性 & 开机自启重启验证。
- 注意：冒烟时发现本机还挂着一个旧的 `cliplens.exe`（PID 38948，疑似 20:08 的 debug 实例）。安装/验收前先退出旧实例，避免两个实例同时挂钩子。

---

## 四、执行节奏建议

- **协作模式**：沿用「AI 主导写代码与编译验证 → 哥哥手动实机验收并截图/描述反馈」。
- **并行不等待**：工具链下载/安装期间，AI 同步完成图标、`bubble.js`、`ai.html`、错误提示与安全默认值等所有纯文件工作；工具链一好立刻跑 `cargo check`。
- **改动纪律**：每个阶段完成后在本文档勾选状态，并在工作区记忆日志记录关键决策与踩坑（尤其工具链最终选了哪条路）。

---

## 五、扩展性路线图（v0.2+，2026-12-23 20:42 补，待拍板）

> 哥哥指出：要的是 **MioClip 级扩展性**，不是固定按钮 + 仅「外部命令 {{text}}」。
> 现状差距与本机 MioClip 0.4.0（已安装，扩展包在 `%LOCALAPPDATA%\com.unifan.mioclip\extensions\pkg-*.mioclipext\Config.yaml`）对照：

| 能力 | ClipLens 当前 | MioClip 级目标 |
| --- | --- | --- |
| 动作定义 | 仅 JSON `actions`（builtin / ai / command 三类固定字段） | 扩展包清单声明（名称、图标、版本、说明、选项、动作） |
| 扩展包/安装 | 无，手写 config.json | 文件夹/压缩包安装、启停、卸载、热重载、导出分享 |
| 参数选项 | 无 | 开关 / 单选 / 文本 / 密钥（本地 DPAPI 加密） |
| JS 脚本 | 无 | 轻量 JS 脚本 + 宿主 API（fetch 流式、气泡、剪贴板、打开链接/路径） |
| URL 模板动作 | 无（仅「打开选中链接」） | `https://...?q={{text}}` 模板，含 urlencode |
| 条件显示 | 仅整窗黑名单 | 按选中内容类型（链接/路径/邮箱/数字/代码）、按应用/站点规则 |
| 子菜单/分组 | 无 | 级联悬停子菜单（2–3 层）、拖拽排序 |
| 模板变量 | 仅 `{{text}}` | text/urlencode/clipboard/date/uuid 等 |
| 兼容生态 | 无 | 中期兼容 MioClip `.mioclipext`（Config.yaml + `mioclip.*` shim），PopClip 子集 |

### v0.2 扩展内核（必做，第一优先）
1. 扩展包目录：`%APPDATA%\ClipLens\extensions\<id>\extension.json` + 可选 `main.js`、`icon.svg/png`；`config.json` 只存启用状态、选项值、排序。
2. 清单 `extension.json`：`id/name/version/icon/description/options[]/actions[]`；动作类型 `url / shell / js / ai / builtin`；`requirements`（text/link/path/email...）。
3. 选项 `options[]`：`toggle / select / text / secret`；密钥用 Windows DPAPI 加密存 `local/secrets.json`（不进导出的配置）。
4. JS 脚本运行时：隐藏 WebView2 沙箱窗口 + 独立 capability（仅放行扩展 API）；`cliplens.input.{text,app,url,type}`、`cliplens.options`、`cliplens.copy/paste/toast/bubble/openUrl/openPath`、`fetch`（支持流式）、单次执行超时；脚本 API 刻意做成 `mioclip.*` 镜像，便于日后替换引擎或加兼容层。
5. 模板变量：`{{text}}`、`{{text|urlencode}}`、`{{clipboard}}`、`{{date}}` 等，url/shell/ai 通用。
6. 工具条与设置页：子菜单（hover 展开）、扩展管理页（安装、启停、选项表单、卸载、重载）。

### v0.3 上下文规则
- 选中内容类型识别驱动 `requirements` 显隐。
- 应用/站点规则：按进程名 + 按域名（白/黑名单、通配、regex）控制弹条与动作。
- 常用片段（Snippet，模板变量）。
- 全局快捷键（`RegisterHotKey`，如 Alt+C 对当前选中文本呼出工具条）。

### v0.4 生态与分享
- 扩展导入导出（单文件 `.clx`/zip）。
- MioClip `.mioclipext` 兼容层：YAML 清单解析 + `mioclip.*` API shim（fetch/showBubble/openPath/options），复用其 150+ 扩展；PopClip 仅兼容 url/shell/key 子集。
- 内置扩展索引页 + AI 辅助写扩展（扩展规范模板）。

### 衔接与决策点（✅ 2026-12-23 20:44 哥哥已拍板「按推荐」）
1. **JS 内核路线**：✅ 选 A —— 隐藏 WebView2 沙箱窗口跑 JS（仅放行扩展 API 的独立 capability）。
2. **兼容策略**：✅ 选 A —— 自研扩展格式起步，v0.4 再加 MioClip `.mioclipext` 兼容层。
3. **节奏**：✅ 选 A —— 先完成 v0.1 实机验收并打安装包，紧接着做 v0.2 扩展内核。
4. 备选思路（不采纳）：直接给 MioClip 写扩展；ClipLens 的差异价值在 AI 原生集成与自有扩展体系。

---

## 六、v0.1.1 划词弹出不稳定：根因诊断与修复（2026-12-24）

### 根因 1（主因，已实锤）：隐藏后的工具条旧矩形变成「隐形屏蔽区」
- `hook.rs` 判断「鼠标松开位置是否在自己的工具条/气泡内」时，只看 `GEOM.toolbar / GEOM.bubble` 矩形，不看控件是否可见；工具条隐藏后矩形仍保留。
- 工具条实测宽 707 CSS px（本机 200% 缩放 = 1414 物理 px），选中后在鼠标下方 18px 处弹出并贴边钳制，因此在鼠标附近留下一条近全屏宽、104px 高的隐形死区；紧接着在这些位置划词会被静默忽略。
- 证据：自动化诊断日志出现连续 `suppressed-own-rect ... toolbar_visible=false`；同端点基线 0/5 次弹出。
- 修复：仅当 `TOOLBAR_VISIBLE / BUBBLE_VISIBLE` 为真时才把对应矩形视为「自己的区域」。

### 根因 2（隐患，已预防）：隐藏 WebView 的 `requestAnimationFrame`
- `toolbar.js / bubble.js` 在 `rAF` 里测量 DOM 再调 `toolbar_show/bubble_show`；隐藏的 WebView2 窗口可能暂停/节流 rAF（本次环境实测仍会触发，但在后台/遮挡时存在风险）。
- 修复：改为 DOM 更新后同步 `getBoundingClientRect()` 立即显示，不再依赖 rAF。

### 顺手加固（提升稳定性）
- 剪贴板快照过严：原逻辑遇到任意 GDI 格式（EMF/图元文件/调色板）且无 DIB 就整体失败 → 从 Word/WPS/Excel 复制过内容后下次划词直接不弹。现改为**跳过 GDI 伪格式、保留文本/HTML/RTF/DIB 等可还原格式**；仅当剪贴板只有 GDI 格式（无法无损快照）时才跳过本次取词，避免清空用户剪贴板。
- 剪贴板变化等待 600ms → 1000ms；模拟 Ctrl+C 前等待 Shift/Alt/Win/Ctrl 松开（避免变成 Ctrl+Shift+C 等）；SendInput 返回值写入日志；双击阈值改用系统 `GetDoubleClickTime()`。
- 新增诊断日志 `%APPDATA%\ClipLens\cliplens.log`（512KB 轮转）：`hook installed / trigger / suppressed-own-rect / capture skip 原因 / capture ok 耗时 / toolbar_show 尺寸位置`。

### 自动化验证（自建 `.tools/cliplens_diag.py`，仅 dev 用）
- 测试方式：debug 版支持 `CLIPLENS_TEST_ACCEPT_INJECTED=1`（仅 `debug_assertions` 编译，release 不含）接受注入鼠标事件；脚本启动 Tk 目标窗口，注入拖拽/双击并在 Windows 层确认工具条窗口真实可见、剪贴板被还原。
- 修复前：0/5 拖拽弹出（全部 `suppressed-own-rect`）；修复后：**9/9 场景弹出**（首拖、死区端点、双击、连续 5 次拖拽、剪贴板含 EMF），延迟 193–286ms，文本剪贴板全部还原，EMF 场景正常弹出且文本恢复。
- 局限：未在 Word/WPS/微信等真实软件里自动验证；仅 GDI-only 剪贴板仍会跳过（可在日志看到 `snapshot failed`）。

### 补充（v0.1.2，2026-12-24 09:12）：点击动作后整个应用假死
- 哥哥实测 v0.1.1：启动后只有第一次划词能弹出工具条，后续全部不弹。日志显示第一次 `toolbar_show` 后，后续 `capture ok`（后端取词成功）却再无 `js: render` / `toolbar_show`；日志里还出现 `run_action start id=...` 但没有对应的 `run_action ok`，并留有停在默认位置、未显示的 AI 窗口 HWND。
- 根因（已复现验证）：`run_action` / `show_toast` 是**同步 Tauri 命令**（在主线程执行）。第一次弹出工具条后，用户点击任意会创建新窗口的动作（复制/字数/快译 → 气泡窗口；翻译/解释/问AI → AI 窗口），`WebviewWindowBuilder::build()` 在等待主线程消息循环时主线程正被同步命令占用 → 死锁。此后主线程不再处理工具栏 WebView 的 IPC/事件，故后续划词全部不弹（后端线程仍正常取词）。v0.1.0/0.1.1 均存在此问题，只是此前从未点过工具条按钮所以未暴露。
- 修复：`run_action`、`show_toast` 改为 `async` 命令（在异步运行时线程执行，窗口创建再派发回主线程）；其余同步命令不创建窗口，保持原样。新增 `run_action start/ok/err`、`ai open_action` 步骤日志及前端 `diag_log`（每次 render / toolbar_show 结果写日志）便于定位。
- 自动化验证（扩展 `.tools/cliplens_diag.py`）：新增「点复制按钮 → 气泡出现 → 再划词」「点问AI按钮 → AI 窗口出现并显示 → 关闭 → 再划词」流程；修复前 `run_action start id=copy` 后卡死、后续不弹；修复后 `run_action ok`、气泡可见、AI 窗口正常显示且关闭后再划词 287/284ms 正常弹出。全套 12 项检查通过。
- 教训：自动化测试不能只模拟划词，还要覆盖工具条按钮点击及其产生的窗口路径。
