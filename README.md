# ClipLens

Windows 全局划词工具条 + AI 助手：在任意软件里选中文字，光标旁弹出工具条，一键复制、翻译、解释、问 AI 或执行自定义命令。

- 技术栈：Tauri 2 + Rust 后端 + 原生 HTML/CSS/JS 前端（WebView2 渲染）
- 数据全部在本机，无账号、无云同步
- 版本：v0.3.0（2026-12-26 离线朗读、临时备忘便签、配置 zip 导出/导入，以及安全加固与 DPAPI 密钥存储）

---

## 一、系统要求

| 项目 | 要求 |
| --- | --- |
| 系统 | Windows 10（1809 及以上）或 Windows 11，64 位 |
| 运行时 | Microsoft Edge WebView2 Runtime（Win11 自带；Win10 一般已装，缺失时从微软官网安装 Evergreen 版） |
| 权限 | 普通用户权限即可安装与使用（NSIS 安装模式为 currentUser） |

---

## 二、安装

**方式 A：安装包（推荐）**
1. 运行 `src-tauri/target/release/bundle/nsis/ClipLens_0.3.0_x64-setup.exe`（仅升级程序文件，不删除 `%APPDATA%\ClipLens` 配置）
2. 免管理员，默认装到 `%LOCALAPPDATA%\ClipLens`，并在开始菜单创建快捷方式（不创建桌面快捷方式，需要的话可自行从开始菜单拖出）
3. 启动后托盘出现图标即表示划词监听已开始

**方式 B：便携版**
- 直接运行 `src-tauri/target/release/cliplens.exe`（或打包产出的 zip 解压后运行），不写系统目录。

卸载：通过「设置 → 应用 → 安装的应用」卸载 ClipLens。配置不会被自动删除，需要彻底清理时手动删除 `%APPDATA%\ClipLens\`。

---

## 三、首次设置（配置 AI）

1. 左键单击托盘图标（或右键 →「设置」）打开设置页。
2. 「AI 服务商」里默认已有一条 **DeepSeek**：
   - 点「编辑」填入你的 API Key（保存后仅存在本机 `config.json`）
   - 模型默认 `deepseek-chat`、`deepseek-reasoner`，可自行增删
3. 保存后立即生效，无需重启。
4. 如果你用的是中转站或其他 OpenAI 兼容接口：新建服务商，填写 Base URL（例如 `https://xxx.com/v1`）、API Key、模型名即可。

> 没有 API Key 也能用内置动作（复制、字数、追加剪贴板、打开链接等），只有「翻译 / 解释 / 问AI」这类 `ai` 动作需要服务商。

---

## 四、使用方式

- **触发**：按住鼠标拖选文字（位移 ≥ 6px）后松开，或双击选中一个词（两次点击间隔 ≤ 450ms、位移 ≤ 8px），工具条会在选区附近弹出，且**不抢焦点、不破坏选区**。
- **关闭**：点击工具条外部 / 鼠标移出超过设定距离（默认 220px）/ 按 Esc。
- **不触发**：黑名单进程内不会弹出（默认含终端、PowerShell、远程桌面、KeePass，防止模拟 Ctrl+C 误中断命令或泄露密码）。
- **不打扰截图软件**：PixPin、Snipaste、ShareX、Greenshot、FastStone、PicPick、Lightshot、Flameshot、Snagit、Windows 截图工具等内置跳过；全屏置顶无边框的截图遮罩窗口（如微信 / QQ / 飞书截图）也会跳过。不做剪贴板快照、不模拟 Ctrl+C，避免和截图软件写剪贴板抢时序导致截图进不了剪贴板。

### 默认动作

| 按钮 | 类型 | 说明 |
| --- | --- | --- |
| 复制 | builtin | 把选中文本写入剪贴板，弹 toast 提示 |
| 翻译 | ai | AI 翻译（中文↔英文），流式输出 |
| 解释 | ai | AI 简要解释选中内容 |
| 问AI | ai | 打开 AI 对话窗，基于选中文本自由追问 |
| 快译 | builtin | 机器翻译：首选百度翻译开放平台，失败可回退免 Key 接口（默认 Google gtx，可替换） |
| 字数 | builtin | 气泡显示中文字数、总字符、英文单词、数字、标点、行数 |
| 追加 | builtin | 把选中文本追加到已有剪贴板内容末尾（换行分隔） |
| 打开链接 | builtin | 选中内容像网址时用默认浏览器打开 |
| 朗读 | builtin | 本地离线朗读（默认关闭，可在设置页启用；按需创建语音宿主，再次点击停止） |
| 备忘 | builtin | 创建置顶临时备忘小便签（默认关闭，可在设置页启用；退出即销毁） |
| Everything | command | 调用 Everything 搜索选中文本；路径按本机安装位置在设置页修改 |

### AI 对话窗口

- 流式输出，思考模型（如 `deepseek-reasoner`）的思考链会折叠展示
- 支持多轮追问、停止生成（保留已生成内容）、切换模型后重新生成、复制结果、窗口置顶
- Markdown 渲染：标题、粗体、行内代码、代码块（带复制按钮）、列表、链接
- 关闭窗口即清理该次会话

### 剪贴板的处理

- 读取选中文本可能临时模拟 `Ctrl+C`；ClipLens 会先对剪贴板做快照（文本、HTML、RTF、DIB 图片等），动作完成或隐藏后**仅在剪贴板里是本次模拟复制出的文本且未被其他程序改动时**还原，不会污染你原本复制的内容。
- 如果 `Ctrl+C` 之后剪贴板里是图片等非文本内容（例如截图软件刚好把截图写进了剪贴板），ClipLens 会保留新内容、**不还原旧快照**；若检测到已有图片格式则同样不覆盖，避免把刚截好的图冲掉。
- GDI 对象格式（EMF/图元文件、纯位图句柄等）无法按字节无损快照，会被跳过；从 Word/WPS 复制的文本（含 EMF 预览图）仍可正常划词，还原后文本/HTML/RTF 保留，仅该 GDI 预览格式不保留。若剪贴板**只有**这类格式（例如只复制了一张老式位图），本次划词会直接跳过以免清空你的剪贴板。

### 扩展系统（v0.2 新增，热加载无需重编客户端）

- **自有格式优先**：扩展 = 一个文件夹（`manifest.json` + 可选外置 `main.js`）或打包的 `.zip`（可直接把后缀改成 `.clipext` 分发）。
- **零常驻引擎内存**：采用 QuickJS（`rquickjs`）按需即用即毁模型——平时 0 个引擎实例、0 个后台脚本、0 个额外 WebView2 沙箱进程；每次点击动作在独立 worker 线程临时创建引擎，执行完立即销毁。源码每次点击从磁盘懒读取，改完 `main.js` 下一次划词点击立即生效。
- **内置扩展迁移**：原硬编码的「AI 写作」分组（润色/纠错/总结/精简/扩写）已迁移为内置扩展 `ai-writing`（位于 `%APPDATA%\ClipLens\extensions\ai-writing\`），提示词与原先完全一致，可在扩展页禁用、编辑或恢复出厂内置扩展；用户主动删除后不会被自动复活。
- **管理入口**：「设置 → 扩展」页支持：
  - 粘贴 `manifest` JSON（可选附 `main.js`）一键安装/热更新（同 `id` 覆盖安装保留用户参数与 `data.json`）；
  - 导入 zip / 文件夹、从 https 直链安装 zip、按来源 URL 一键更新、导出 `.clipext`、启停、参数配置（支持 `secret` 密钥 DPAPI 加密存储）；
  - 内置 4 套可运行模板（文本转换、正则收窄网页搜索、自定义 AI 气泡结果、外置 `main.js` 多函数 Base64）；
  - 「复制《AI 扩展开发规范》给 AI」按钮：复制完整宿主 API 文档与示例，直接发给 AI 即可生成新扩展。
- **动作类型**：`js`（内联 `script` 或外置 `main.js` 中 `register(name, fn)` 入口）、`url`（`{{text}}`/`{{raw}}`/`{{opt:id}}` 模板）、`ai`（复用全局 Key，`window` 流式对话窗或 `bubble` 后台气泡结果）、`builtin`（内置复制/快译等）、`command`（本地命令）。支持 `submenu` 折叠分组、`regex` 捕获组收窄文本、`requirements`（text/url/email/path）、`requiredApps`/`excludedApps`、动作后处理 `after`（`show-result`/`paste-result`/`copy-result`/`preview-result`/`none`）。
- **宿主安全限制**：脚本必须**同步写法**（`cliplens.fetch` / `cliplens.ai.chat` 同步返回，不支持 async/await；内置 UTF-8 安全的 `TextEncoder`/`TextDecoder`/`btoa`/`atob` polyfill）。默认超时 20s（可配 1~120s）、QuickJS 内存上限 32MB（可配 8~128MB）、HTTP 响应 ≤16MB、本地 KV `data.json` ≤256KB。权限开关 `permissions`：`network`（默认开）、`clipboard`（默认开）、`openUrl`（默认开；`openPath` 禁止 UNC 路径、协议 URI 与可执行/脚本后缀）、`shell`（默认关，`type: "command"` 与 JS `run/spawn` 均需显式开启，安装/导入含 shell 能力的扩展需二次确认）。全局 AI Key 只在 Rust 内读取，绝不暴露给扩展脚本。
- **MioClip 兼容说明**：本期不直接跑 MioClip 的 `Config.yaml`；后续如需导入可再做格式转换器（已实测官方 153 个扩展中约 96% 的能力可被上述 API 覆盖）。

---

## 五、配置文件说明

位置：`%APPDATA%\ClipLens\config.json`（可在托盘菜单或设置页「打开配置文件」直达）。

- 修改保存后 **2 秒内热重载**，无需重启；写坏的 JSON 会被拦截并备份为 `config.invalid.json`，设置页顶部出现红色横幅提示，旧配置继续生效。
- 设置页「保存」会以原子写入方式落盘。

### 结构示例

```json
{
  "providers": [
    {
      "id": "deepseek",
      "name": "DeepSeek",
      "baseUrl": "https://api.deepseek.com/v1",
      "apiKey": "sk-...",
      "models": ["deepseek-chat", "deepseek-reasoner"],
      "enabled": true
    }
  ],
  "actions": [
    { "id": "copy", "name": "复制", "icon": "📋", "type": "builtin", "builtin": "copy", "enabled": true },
    {
      "id": "ai-translate", "name": "翻译", "icon": "🌐", "type": "ai",
      "prompt": "你是专业翻译。把下面的文本翻译成中文；如果原文是中文，则翻译成英文。只输出译文，不要解释，保留段落结构。\n\n{{text}}",
      "enabled": true
    },
    {
      "id": "my-cmd", "name": "我的命令", "icon": "🛠", "type": "command",
      "command": "C:\\Windows\\System32\\notepad.exe", "args": ["{{text}}"],
      "enabled": true
    }
  ],
  "settings": {
    "hideDistance": 220,
    "offsetY": 18,
    "blacklist": ["windowsterminal.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "mstsc.exe", "keepass.exe"],
    "autoStart": false,
    "translateApi": "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl=zh-CN&dt=t&q="
  }
}
```

### 动作类型（`type`）

| 类型 | 关键字段 | 说明 |
| --- | --- | --- |
| `builtin` | `builtin` | 内置动作：`copy` / `append-clipboard` / `char-count` / `open-link` / `quick-translate` |
| `ai` | `prompt`（含 `{{text}}`，可为空则直接进入对话） | 打开 AI 窗口，使用选中文本与提示词生成 |
| `command` | `command`、`args` | 启动外部程序，`{{text}}` 占位符在命令与每个参数中都会被替换；失败时弹气泡提示 |
| `url` | `url`（URL 模板，`{{text}}` 代表编码后内容）、`prompt`（可选提示词） | 组装「提示词 + 选中文本」后编码填入模板并用默认浏览器打开。编码后 URL 超过 15000 字符或模板不含 `{{text}}` 时，回退为「复制组装文本到剪贴板 + 打开网页」。预设里的「豆包网页」模板为 `https://www.doubao.com/chat/?cliplens_q={{text}}`，需在浏览器装 Tampermonkey（篡改猴）并导入设置表单里「复制配套油猴脚本」导出的脚本（源码位于 `userscript/cliplens-web-ai.user.js`）：脚本只响应专用参数 `cliplens_q`（可选 `&send=0` 只填不发），读到即清除地址栏参数防刷新重发；秘塔 `https://metaso.cn/?q={{text}}`、纳米 `https://www.n.cn/?q={{text}}`、普通搜索类模板为原生参数无需脚本。 |

> 注意：`command` 会原样替换 `{{text}}`，不转义。参数含空格时每个参数仍是独立 argv 元素；若目标程序通过 shell 解释参数需自行加引号。`{{text}}` 若被拆到多个参数中会分别替换。

### 通用设置

| 字段 | 默认 | 说明 |
| --- | --- | --- |
| `hideDistance` | 220 | 鼠标离工具条多远（px）自动隐藏 |
| `offsetY` | 18 | 工具条相对选区锚点的垂直偏移（px），底部空间不足时自动翻到上方 |
| `blacklist` | 见上 | 进程黑名单，exe 名小写；这些程序里不弹工具条 |
| `autoStart` | false | 开机自启（写 `HKCU\...\Run`） |
| `translateEngine` | `baidu` | 快译引擎：`baidu`（首选）或 `gtx`（免 Key 接口） |
| `baiduAppId` | 空 | 百度翻译开放平台 AppID |
| `baiduSecret` | 空 | 百度翻译开放平台密钥（本机 DPAPI 加密存 `config.json`，兼容手填明文自动加密） |
| `translateFallback` | true | 百度未配置或调用失败时，自动回退到免 Key 接口 |
| `translateApi` | Google gtx | 免 Key 接口前缀（仅引擎选 `gtx` 或回退时使用） |

快译方向由本地按汉字占比判断：汉字占比 ≥ 20% 译成英文，否则译成中文，一次请求完成；按高级版参数执行（QPS 10、上限 6000 字符）：单次最多取前 4000 字符，两次请求间自动间隔约 150ms。若账号仍为免费标准版（QPS 1、上限 1000 字符），建议升级为高级版。

---

## 六、常见问题

**1. 在某个软件里划词不弹工具条？**
- 先确认该程序不在黑名单里；
- 任务管理器、注册表编辑器等**管理员权限窗口**中，普通权限的 ClipLens 无法模拟按键（Windows UIPI 限制），需要**右键以管理员身份运行 ClipLens**；这类高权限窗口建议直接保留在黑名单里。

**2. 终端 / PowerShell 里为什么不会弹？**
- 为避免未选中文字时模拟 Ctrl+C 打断命令，默认把 `windowsterminal.exe`、`cmd.exe`、`powershell.exe`、`pwsh.exe` 列入黑名单。需要在内置终端里使用时，可从设置页黑名单移除对应项（自行承担误中断风险）。

**3. 「快译」点了没结果或提示翻译失败？**
- 快译默认走百度翻译开放平台：到设置 → 常规设置 →「快译」填 AppID 和密钥，点「测试翻译」验证（会提示签名错误、频率受限、额度用完等具体原因）。
- 未填凭据或百度失败且开启了回退时，会使用免 Key 接口（默认 Google gtx，国内直连经常不通）；也可以直接在设置里把引擎切成「免 Key 接口」或改用「翻译 / 解释」等 AI 动作。

**4. 开启开机自启后重启没生效？**
- 自启注册的是**当前运行的 exe 路径**。若你从 `target\debug` 或临时目录运行并开启自启，移动/清理该目录后就会失效。请从安装包安装，或把 exe 放在固定目录后再开启。

**5. 配置文件改坏了怎么办？**
- 旧配置仍在内存中生效，写坏的内容被备份到 `%APPDATA%\ClipLens\config.invalid.json`；把 `config.json` 改回合法 JSON 保存即可自动恢复（2 秒内热重载）。

**6. 选中文字后剪贴板里原来复制的东西会丢吗？**
- 正常不会。ClipLens 先快照再取词，并且只在剪贴板里是本次模拟复制出的文本、且没有被其他程序改动时才还原。若剪贴板已被其他程序换成图片/截图等非文本内容，会保留新内容不还原。

**7. 划词没弹出，怎么排查？**
- 程序会把每次划词的关键步骤写到 `%APPDATA%\ClipLens\cliplens.log`（超过 512KB 自动轮转为 `cliplens.log.1`），例如 `trigger ...`（检测到划词）、`capture skip: ...`（跳过原因：黑名单/截图工具/截图遮罩窗口/剪贴板快照失败/剪贴板被换成非文本内容/剪贴板 1 秒内未变化/修饰键未松开）、`capture ok: N chars`、`toolbar_show: ...`。复现一次后把最后几十行发给开发者即可定位。

### v0.1.2 更新记录（2026-12-24）
- **修复（关键）**：点击工具条上的动作（如「复制」「问AI」等）后应用假死、之后所有划词都不再弹出工具条。原因是 `run_action` / `show_toast` 是同步 Tauri 命令（运行在主线程），其中创建新窗口（气泡/翻译/问AI 窗口）会等待主线程消息循环而主线程正被命令占用，形成死锁；此后所有 WebView 事件（含下一个划词）都无法送达工具栏页面。现改为 `async` 命令（在异步运行时线程执行，窗口创建正常派发回主线程）。
- 另外保留 v0.1.1 的修复：隐藏工具条旧矩形误屏蔽、rAF 隐藏窗口节流、GDI 剪贴板格式导致快照失败等。

### v0.1.1 更新记录（2026-12-24）
- **修复**：工具条/气泡隐藏后其旧矩形仍被当作「自己的区域」，导致紧接着在同一区域附近划词被静默忽略（宽 707 CSS px 的工具条在屏幕上形成很大的隐形屏蔽区）。
- **修复**：隐藏窗口中的尺寸测量不再依赖 `requestAnimationFrame`（隐藏 WebView 会节流/暂停 rAF），改为同步测量后立即显示。
- **增强**：等待剪贴板变化的超时从 600ms 提高到 1000ms；模拟 Ctrl+C 前等待 Shift/Alt/Win/Ctrl 松开；双击间隔改用系统设置（`GetDoubleClickTime`）。
- **增强**：剪贴板快照不再因 EMF/图元文件/调色板等 GDI 格式整体失败（跳过这些格式，保留文本/HTML/图片），并新增 `cliplens.log` 诊断日志。

---

## 七、已知限制

- 管理员权限窗口内无法划词/模拟按键（系统 UIPI 限制，见上）。
- 默认 9 个动作一字排开偏宽，小屏或高缩放下可能需要精简部分动作（设置页可启用/停用）。
- 自有扩展体系已在 v0.2 落地（见「使用方式 → 扩展系统」）；直接兼容 MioClip 的 `Config.yaml` 导入转换器留待后续按需开发。

---

## 八、目录速览

```
ClipLens/
├─ PLAN.md                  进度盘点与分阶段计划（含扩展性路线图）
├─ README.md                本文件
├─ ui/                      前端页面（toolbar / bubble / ai / settings 与 js，含 ext_settings.js）
└─ src-tauri/
   ├─ Cargo.toml
   ├─ tauri.conf.json       打包配置（NSIS currentUser）
   ├─ capabilities/         Tauri 权限
   ├─ icons/                应用图标
   ├─ src/                   main / hook / clipboard / win / actions / ai / config / state / ext / ext_js
   └─ target/release/       构建产物（exe 与 bundle/nsis 安装包）
```

配置目录：`%APPDATA%\ClipLens\`（`config.json`；扩展目录 `extensions\<id>\`、扩展状态与参数 `extension-state.json`、加密密钥 `extensions\local\secrets.json`）。

### v0.3.0 更新记录（2026-12-26）

- **新功能**：
  - **UI Automation（UIA）优先取词 + Ctrl+C 兜底**：优先通过 Windows 原生无障碍接口直接读取选中文本（零剪贴板扰动、不污染 Win+V），不支持 UIA 的软件无缝回退 Ctrl+C；浏览器中自动读取当前页面 URL，扩展支持 `requiredDomains` / `excludedDomains` 按域名显隐与 `input.url` / `input.domain`。
  - **AI 窗口「一键替换原文」**：润色、纠错、翻译完成后可直接点「替换原文」，自动将焦点切回原软件并粘贴替换选中文本。
  - **内置「自然语言生成扩展」与 QuickJS 沙箱试跑日志框**：在「设置 → 扩展管理」输入一句话即可调用全局 AI 生成扩展代码，支持免安装直接沙箱试跑并查看返回值、`console.log` 日志与耗时。
  - 新增离线本地朗读（按需懒加载语音宿主，不常驻额外 WebView2）、临时置顶备忘便签（默认停用按需勾选）、配置与扩展 zip 一键导出/导入（自动剥离密钥，导入前自动备份并即时重载扩展状态）。
- **安全加固**：主配置 API Key 与百度密钥统一改用 Windows DPAPI 加密落盘（兼容手改明文自动迁移）；扩展 `command` / `builtin` / `url` / `ai` / `after` 全链路权限收口，含 shell 能力的扩展安装/导入需二次确认；`openPath` 禁止 UNC 网络路径、协议 URI 与可执行/脚本后缀；Zip 解压增加实际输出字节上限防 Zip 炸弹；开启严格前端 CSP（`script-src 'self'`）；`test_set_selection` 在 release 构建期剔除。
- **稳定性与体验**：修复两处 UTF-8 字节切片潜在 panic；新增单实例互斥锁（兼容重启交接）；支持 Per-Monitor DPI 定位；剪贴板还原附加 Win+V 忽略标记并限制超大剪贴板快照上限；`save_to` 原子写失败回传错误、配置热重载写坏同步落盘 `config.invalid.json`。

### v0.2 更新记录（2026-12-25）
- 新增自有扩展体系（QuickJS 按需即用即毁，零常驻引擎内存、零额外 WebView2 沙箱窗口），支持 JS / URL / AI / 内置 / 命令五种动作、折叠子菜单、参数与 DPAPI 密钥、正则与来源应用显隐、热加载目录监听。
- 新增「设置 → 扩展」管理页：粘贴安装/热更新、zip/文件夹/URL 导入与按来源更新、导出 `.clipext`、4 套一键模板、一键复制《AI 扩展开发规范》给 AI。
- 「AI 写作」迁移为内置扩展 `ai-writing`（提示词不变），工具条支持通用折叠子菜单。

---

## 九、开源协议与致谢

- 本项目采用 **MIT License**（见根目录 `LICENSE`）：可自由使用、修改、分发、闭源及商用，保留版权声明即可。
- 扩展体系的产品机制灵感参考了 MioClip 的扩展中心概念；扩展清单格式（`manifest.json`）、宿主 API（`cliplens.*`）与全部运行时代码均为本项目独立实现，不附属于 MioClip。
- 第三方开源依赖遵循各自原有许可证（主要为 MIT / Apache-2.0，见 `src-tauri/Cargo.lock`）。
