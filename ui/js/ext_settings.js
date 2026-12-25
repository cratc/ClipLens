/* ClipLens 扩展管理页逻辑（独立于 settings.js，通过 window.ExtPage 接口协作） */
(function () {
  const invoke = window.__TAURI__.core.invoke;
  const { listen } = window.__TAURI__.event;
  const ICONS = window.CLICONS;
  let items = [];
  let openForms = new Set();
  let deleteArmed = {};

  const $e = (id) => document.getElementById(id);
  const el = (tag, cls, text) => {
    const d = document.createElement(tag);
    if (cls) d.className = cls;
    if (text !== undefined) d.textContent = text;
    return d;
  };

  const EXT_DEV_GUIDE = [
    '你是 ClipLens 扩展开发助手。请按以下规范帮我写 ClipLens 扩展，直接输出可粘贴安装的 manifest JSON（若需要 main.js 外置脚本请单独给出完整代码块）。',
    '',
    '## 1. 安装方式',
    '在 ClipLens「设置 → 扩展管理」粘贴 manifest JSON 点安装即可，立即生效、无需重启客户端。同一 id 再次安装即热更新，用户参数与扩展本地存储自动保留。',
    '',
    '## 2. manifest.json 顶层字段',
    '- id: 必填，扩展唯一 id，字母数字开头，只含字母/数字/.-_，≤64字符（如 "my.tool"）。',
    '- name: 必填，显示名；version: 如 "1.0.0"；icon: 图标（内置图标如 "svg:sparkles"/"svg:copy"/"svg:search"/"svg:edit"/"svg:zap"，或 emoji 如 "🔍"）；description: 一句话说明。',
    '- timeoutMs: 可选，脚本超时毫秒数（默认20000，范围1000~120000）。memoryMb: 可选，脚本内存上限MB（默认32，范围8~128）。',
    '- permissions: 可选权限对象：{"network": true, "clipboard": true, "openUrl": true, "shell": false}。注意：JS 调 cliplens.run/spawn 必须显式设 shell:true；type:"command" 动作本身代表本地命令执行。安装第三方扩展时提醒用户权限风险。',
    '- options: 可选参数定义数组，让用户在设置页免改代码调参数：',
    '  {"id":"mode","label":"模式","type":"select","options":["a","b"],"valueLabels":["甲","乙"],"default":"a"}（type 支持 boolean / select / string / secret / number；secret 用 DPAPI 加密存本机，用户在 options.字段id 中读到字符串值）。',
    '- actions: 必填，工具条动作数组。单个动作也可以是分组（含非空 submenu 数组时显示为折叠菜单，子项放 submenu）。',
    '',
    '## 3. 动作类型（type 可省略，按字段自动推断）',
    '- 内联 JS（type:"js"，script 为函数体，作用域内已有 input、options、cliplens 三个变量，直接 return 结果）：',
    '  {"id":"upper","title":"转大写","icon":"svg:edit","type":"js","script":"return input.text.toUpperCase();","after":"show-result","requirements":["text"]}',
    '- 外部脚本入口：动作不写 script，写 "entry":"myFunc"（默认入口名为动作 id 或 run），扩展目录放 main.js：main.js 里调用 register("myFunc", function(input, options, cliplens){ return ...; })。若只注册了一个函数，入口名找不到时会自动用它。',
    '- URL 模板（type:"url"）："url": "https://www.baidu.com/s?wd={{text}}"。占位符：{{text}}=URL编码后的选中文本，{{raw}}=原文，{{opt:选项id}}=URL编码后的选项值。模板必须含 {{text}} 或 {{raw}}。注意若目标是豆包自动发送，使用 https://www.doubao.com/chat/?cliplens_q={{text}}（需用户已安装配套油猴脚本）。',
    '- AI 预设（type:"ai"）："prompt":"提示词 {{text}}"，可选 provider/model，"display":"window"（默认，打开可继续追问的流式 AI 对话窗口）或 "bubble"（后台调用全局模型，结果直接弹气泡）。复用设置页全局服务商，无需在扩展里配 Key。',
    '- 内置动作（type:"builtin"）："builtin": "copy" | "append-clipboard" | "char-count" | "open-link" | "quick-translate"。',
    '- 命令动作（type:"command"）："command":"C:\\\\...\\\\app.exe", "args":["-search","{{text}}"]，{{text}} 会替换为原文。',
    '',
    '## 4. 显隐条件与结果后处理（重要）',
    '- requirements 数组（满足才显示）："text"(非空)、"url"(网址)、"email"、"path"(存在的本地路径)。',
    '- regex: 正则字符串。选中内容必须匹配才显示该按钮；若匹配且脚本/url/ai 用原文，脚本里的 input.text 会自动收窄为第 1 个捕获组（无捕获组则第 0 个整体匹配），input.fullText 是完整原文。',
    '- requiredApps / excludedApps: 进程名数组（如 ["notepad.exe"] 或 ["msedge.exe"]），限定或排除某些软件里显示。',
    '- after（JS 返回值的后处理）：',
    '  "show-result"（默认：返回非空字符串时自动弹结果气泡展示，最省心）',
    '  "paste-result"（把返回字符串模拟 Ctrl+V 粘贴替换回原输入框，适合改写/翻译/转换文本）',
    '  "copy-result"（复制返回值到剪贴板并提示已复制）',
    '  "preview-result"（可固定结果气泡）',
    '  "none"（不自动处理，由脚本内部用 cliplens.copy / cliplens.showText 自行处理）',
    '  注意：脚本 return null 或 undefined 时 after 不执行；调用了 cliplens.showFailure("原因") 会报错并以 toast 提示用户。',
    '',
    '## 5. 脚本规则与 cliplens API（同步写法！不要写 async/await 或 Promise）',
    '- cliplens.fetch / cliplens.ai.chat 是同步返回的，直接拿结果，例如 const r = cliplens.fetch(url); const data = r.json();',
    '- input: { text: 收窄后的文本, fullText: 完整原文, app: 来源程序exe名 }',
    '- options: 用户配置的参数对象（按 options 里声明的类型给值，boolean 是布尔值）。',
    '- 网络：cliplens.fetch(url, { method:"POST", headers:{...}, body:"字符串", json:{...自动转JSON字符串}, timeout:15000毫秒, onChunk:function(chunk){...} })',
    '  返回 { ok, status, headers, text() 函数, json() 函数 }。传了 onChunk 函数则自动按流式分块回调（UTF-8 安全），全部收完后返回完整文本供 .text()/.json() 读取。',
    '- AI：cliplens.ai.chat({ prompt:"含 {{text}} 的提示词", system:"可选系统提示", text:"可选自定义文本，默认 input.text", model:"可选模型名", provider:"可选服务商id", timeoutMs:60000 }) → 直接返回字符串答案（复用全局 Key，非流式，适合 after 处理结果）。',
    '  cliplens.ai.open({ prompt, title, model?, provider? }) → 打开流式 AI 对话窗口（复用全局配置）。',
    '- 剪贴板与输入：cliplens.copy(t) / copyText(t)、cliplens.readClipboard()、cliplens.paste(t) / pasteText(t)（写入剪贴板并模拟 Ctrl+V 到原应用）。',
    '- 界面与跳转：cliplens.toast(msg)、cliplens.showSuccess(msg)、cliplens.showFailure(msg)、cliplens.showText(text, {title}) 或 cliplens.bubble(title, text)、cliplens.openUrl(http/https链接)、cliplens.openPath(本地路径)、cliplens.sleep(ms)。',
    '- 本地 KV 缓存：cliplens.storage.get(key) / set(key, value)（value 可存 JSON 对象/数组/字符串/数字，自动持久化到本扩展 data.json，上限 256KB）。',
    '- 本地进程（需 permissions.shell=true）：cliplens.run("程序路径", ["参数1"], {timeoutMs:10000}) → {code, stdout, stderr, timedOut}（数组传参，不是拼接字符串命令行）；cliplens.spawn("程序路径", ["参数"]) 后台拉起不等待 → {ok, pid}。',
    '- 沙箱已内置 TextEncoder / TextDecoder / btoa / atob（基于 UTF-8），可直接使用。没有 DOM、window、fetch 原生函数、localStorage（请用 cliplens.fetch 和 cliplens.storage）。',
    '',
    '## 6. 完整示例（自定义 AI 提示词 + 选项 + 结果弹气泡）',
    JSON.stringify({
      id: 'ai-email-polish', name: '商务润色', version: '1.0.0', icon: 'svg:edit',
      options: [{ id: 'tone', label: '语气', type: 'select', options: ['polite', 'brief'], valueLabels: ['礼貌正式', '简洁直接'], default: 'polite' }],
      actions: [{
        id: 'go', title: '商务润色', type: 'js', after: 'paste-result', requirements: ['text'],
        script: 'const tone = options.tone === "brief" ? "简洁直接" : "礼貌正式";\nreturn cliplens.ai.chat({ prompt: "请把下面文字改写得更" + tone + "，用于商务沟通，只输出改写后的正文：\\n\\n{{text}}" });'
      }]
    }, null, 2)
  ].join('\n');

  const TEMPLATES = [
    {
      name: '1. 纯文本转换（内联 JS + 选项 + 自动粘贴替换原文）',
      mainJs: '',
      manifest: {
        id: 'text-transform', name: '文本转换', version: '1.0.0', icon: 'svg:edit',
        description: '把选中文本转大写/小写/去空格并直接替换原文，可在参数里改默认方式。',
        options: [{ id: 'mode', label: '转换方式', type: 'select', options: ['upper', 'lower', 'trim'], valueLabels: ['转大写', '转小写', '去首尾空格'], default: 'upper' }],
        actions: [{ id: 'run', title: '转换文本', icon: 'svg:edit', type: 'js', after: 'paste-result', requirements: ['text'],
          script: 'if (options.mode === "lower") return input.text.toLowerCase();\nif (options.mode === "trim") return input.text.trim();\nreturn input.text.toUpperCase();' }]
      }
    },
    {
      name: '2. 网页搜索 / 自定义网站模板（URL 动作，含正则匹配示例）',
      mainJs: '',
      manifest: {
        id: 'web-tools', name: '网页快搜', version: '1.0.0', icon: 'svg:globe',
        description: '子菜单收纳多个网站搜索，也可以按正则识别特定格式。',
        actions: [
          { id: 'search-menu', title: '网页搜索', icon: 'svg:globe', submenu: [
            { id: 'baidu', title: '百度搜索', icon: 'svg:search', type: 'url', url: 'https://www.baidu.com/s?wd={{text}}', requirements: ['text'] },
            { id: 'github', title: 'GitHub 搜索', icon: 'svg:search', type: 'url', url: 'https://github.com/search?q={{text}}', requirements: ['text'] }
          ] },
          { id: 'ip-lookup', title: '查这个 IP', icon: 'svg:zap', type: 'url', url: 'https://ipinfo.io/{{text}}', regex: '\\b(\\d{1,3}(?:\\.\\d{1,3}){3})\\b' }
        ]
      }
    },
    {
      name: '3. 自定义 AI 工具（复用全局服务商 Key + 气泡结果，无需重编客户端）',
      mainJs: '',
      manifest: {
        id: 'ai-custom-preset', name: 'AI 自定义', version: '1.0.0', icon: 'svg:sparkles',
        description: '后台调用设置页的全局 AI 模型，把结果弹成气泡；想改提示词直接在「编辑清单」里改。',
        actions: [{ id: 'gen', title: 'AI 起标题', icon: 'svg:sparkles', type: 'js', after: 'show-result', requirements: ['text'],
          script: 'const ans = cliplens.ai.chat({ prompt: "请根据下面内容起 5 个吸引人的中文标题，每行一个，不要编号：\\n\\n{{text}}" });\nreturn ans;' }]
      }
    },
    {
      name: '4. 外置 main.js 多函数包（entry 入口 + 内联示例对比）',
      mainJs: 'register("b64Encode", function(input) {\n  const bytes = new TextEncoder().encode(input.text);\n  let bin = "";\n  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);\n  return btoa(bin);\n});\n\nregister("reverseText", function(input) {\n  return Array.from(input.text).reverse().join("");\n});\n',
      manifest: {
        id: 'js-multi-demo', name: '编码小工具', version: '1.0.0', icon: 'svg:hash',
        description: '演示 main.js 注册多个函数（TextEncoder/btoa 在 QuickJS 中用纯 JS 实现更稳，见本例可改文本）。',
        actions: [
          { id: 'rev', title: '文字倒序', icon: 'svg:hash', type: 'js', entry: 'reverseText', after: 'copy-result', requirements: ['text'] }
        ]
      }
    }
  ];
  // Replace template 4 with pure JS Base64 without relying on TextEncoder in QuickJS.
  TEMPLATES[3] = {
    name: '4. 外置 main.js 多函数包（Base64 编解码 / 纯 JS 可运行）',
    mainJs: [
      'const __b64chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";',
      'function __utf8Bytes(str) {',
      '  const out = [];',
      '  for (let i = 0; i < str.length; i++) {',
      '    let code = str.charCodeAt(i);',
      '    if (code >= 0xD800 && code <= 0xDBFF && i + 1 < str.length) { code = 0x10000 + ((code - 0xD800) << 10) + (str.charCodeAt(++i) - 0xDC00); }',
      '    if (code < 0x80) out.push(code);',
      '    else if (code < 0x800) out.push(0xC0 | (code >> 6), 0x80 | (code & 63));',
      '    else if (code < 0x10000) out.push(0xE0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));',
      '    else out.push(0xF0 | (code >> 18), 0x80 | ((code >> 12) & 63), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));',
      '  }',
      '  return out;',
      '}',
      'register("b64Encode", function(input) {',
      '  const bytes = __utf8Bytes(input.text);',
      '  let out = "";',
      '  for (let i = 0; i < bytes.length; i += 3) {',
      '    const b0 = bytes[i], b1 = i + 1 < bytes.length ? bytes[i + 1] : null, b2 = i + 2 < bytes.length ? bytes[i + 2] : null;',
      '    const tri = (b0 << 16) | ((b1 || 0) << 8) | (b2 || 0);',
      '    out += __b64chars[(tri >> 18) & 63] + __b64chars[(tri >> 12) & 63] + (b1 === null ? "=" : __b64chars[(tri >> 6) & 63]) + (b2 === null ? "=" : __b64chars[tri & 63]);',
      '  }',
      '  return out;',
      '});',
      'register("upperText", function(input) { return input.text.toUpperCase(); });'
    ].join('\n'),
    manifest: {
      id: 'b64-tools', name: '编码转换', version: '1.0.0', icon: 'svg:hash',
      description: '演示 main.js 外置脚本注册多个函数。Base64 编码可在「参数」或「编辑清单」里改提示，或直接复制。',
      actions: [
        { id: 'enc', title: 'Base64', icon: 'svg:hash', type: 'js', entry: 'b64Encode', after: 'copy-result', requirements: ['text'] },
        { id: 'up', title: '大写(main.js)', icon: 'svg:edit', type: 'js', entry: 'upperText', after: 'show-result', requirements: ['text'] }
      ]
    }
  };

  function iconBadge(container, icon) {
    const s = el('span', 'act-ic');
    ICONS.render(s, icon || '•');
    container.appendChild(s);
  }

  async function refresh(forceRender) {
    try {
      items = (await invoke('list_extensions')) || [];
    } catch (e) {
      items = [];
    }
    if (forceRender || openForms.size === 0) renderList();
  }

  function previewItems() {
    const out = [];
    for (const it of items) {
      if (!it.enabled || it.invalid) continue;
      for (const t of it.topActions || []) {
        out.push({ title: t.title, icon: t.icon, hasSubmenu: t.hasSubmenu });
      }
    }
    return out;
  }

  function setStatus(text, isErr) {
    const s = $e('extInstallStatus');
    if (!s) return;
    s.textContent = text || '';
    s.style.color = isErr ? 'var(--danger)' : '';
  }

  function renderList() {
    const box = $e('extList');
    if (!box) return;
    box.innerHTML = '';
    const enabledCount = items.filter((i) => !i.invalid && i.enabled).length;
    $e('extSummary').textContent = '共 ' + items.length + ' 个扩展，启用 ' + enabledCount + ' 个（禁用后工具条立即不再显示其按钮）';
    if (!items.length) {
      box.appendChild(el('div', 'muted', '暂无扩展。可在上方「填入示例」一键安装一个试试。'));
      return;
    }

    for (const it of items) {
      const card = el('div', 'card');
      const row = (() => {
        const r = el('div', 'row');
        iconBadge(r, it.icon);
        r.appendChild(el('b', '', it.name));
        if (it.version) r.appendChild(el('span', 'muted', 'v' + it.version));
        if (it.builtin) r.appendChild(el('span', 'badge', '内置扩展'));
        if (it.invalid) r.appendChild(el('span', 'badge', '加载失败'));
        r.appendChild(el('span', 'grow'));

        if (!it.invalid) {
          const label = el('label', 'check', '');
          const cb = document.createElement('input');
          cb.type = 'checkbox';
          cb.checked = !!it.enabled;
          cb.title = '启用 / 停用（即时生效）';
          cb.onchange = async () => {
            try { await invoke('set_extension_enabled', { extId: it.id, enabled: cb.checked }); await refresh(true); }
            catch (e) { cb.checked = !cb.checked; alert(String(e)); }
          };
          label.appendChild(cb);
          label.appendChild(document.createTextNode('启用'));
          r.appendChild(label);
        }
        return r;
      })();
      card.appendChild(row);
      card.appendChild(el('div', 'info', it.id + ' · ' + (it.topActions ? it.topActions.length + ' 个顶层动作' : '') + (it.description ? ' · ' + it.description : '')));

      if (!it.invalid && it.permissions) {
        const perms = [];
        if (it.permissions.network) perms.push('联网');
        if (it.permissions.clipboard) perms.push('剪贴板');
        if (it.permissions.openUrl) perms.push('打开链接/路径');
        if (it.permissions.shell) perms.push('本地命令(shell)');
        if (perms.length) card.appendChild(el('div', 'info', '权限：' + perms.join(' / ')));
      }

      if (it.invalid) {
        card.appendChild(el('div', 'hint', it.error || '清单解析失败'));
      }

      const ops = el('div', 'row');
      ops.style.marginTop = '10px';
      ops.style.flexWrap = 'wrap';

      if (!it.invalid && (it.options || []).length) {
        const b = el('button', 'btn btn-sm', '参数设置 (' + it.options.length + ')');
        b.onclick = () => toggleForm('opt:' + it.id, it, 'opt');
        ops.appendChild(b);
      }
      if (!it.invalid) {
        const edit = el('button', 'btn btn-sm', '编辑清单');
        edit.title = '直接改提示词 / script / 图标等，保存后热生效';
        edit.onclick = () => toggleForm('mf:' + it.id, it, 'mf');
        ops.appendChild(edit);
      }
      if (!it.invalid && it.sourceUrl) {
        const up = el('button', 'btn btn-sm', '按来源更新');
        up.onclick = async () => {
          try { const r = await invoke('update_extension_source', { extId: it.id }); alert('已更新到 v' + r.version); await refresh(true); }
          catch (e) { alert('更新失败：' + e); }
        };
        ops.appendChild(up);
      }
      const openD = el('button', 'btn btn-sm', '打开目录');
      openD.onclick = () => invoke(it.invalid ? 'open_extensions_folder' : 'open_extension_folder', { extId: it.id }).catch((e) => alert(String(e)));
      ops.appendChild(openD);

      if (!it.invalid) {
        const exp = el('button', 'btn btn-sm', '导出');
        exp.title = '导出为 .clipext 压缩包（默认存到系统下载目录，不含密钥与本地数据）';
        exp.onclick = async () => {
          try { const p = await invoke('export_extension', { extId: it.id, destDir: '' }); alert('已导出到：\n' + p); }
          catch (e) { alert('导出失败：' + e); }
        };
        ops.appendChild(exp);
      }

      const del = el('button', 'btn btn-sm btn-danger', it.invalid ? '清理残留' : '删除');
      const dkey = it.id;
      del.onclick = async () => {
        if (!deleteArmed[dkey]) {
          deleteArmed[dkey] = true;
          del.textContent = '确认删除？';
          setTimeout(() => { deleteArmed[dkey] = false; try { del.textContent = it.invalid ? '清理残留' : '删除'; } catch (e) {} }, 3500);
          return;
        }
        deleteArmed[dkey] = false;
        try { await invoke('delete_extension', { extId: it.id }); openForms.clear(); await refresh(true); }
        catch (e) { alert('删除失败：' + e); }
      };
      ops.appendChild(del);
      card.appendChild(ops);

      if (openForms.has('opt:' + it.id)) card.appendChild(buildOptForm(it));
      if (openForms.has('mf:' + it.id)) card.appendChild(buildManifestForm(it));

      box.appendChild(card);
    }
  }

  function toggleForm(key, it, kind) {
    openForms.clear();
    openForms.add(key);
    renderList();
  }

  function buildOptForm(it) {
    const f = el('div', 'form');
    f.appendChild(el('b', '', '参数设置 · ' + it.name));
    const inputs = {};
    for (const spec of it.options) {
      const wrap = el('div', 'field');
      const lbl = el('label', '', spec.label || spec.id);
      wrap.appendChild(lbl);
      if (spec.type === 'boolean') {
        const cb = document.createElement('input');
        cb.type = 'checkbox';
        cb.checked = it.values[spec.id] === true || it.values[spec.id] === 'true' || it.values[spec.id] === '1';
        const row = el('label', 'check');
        row.appendChild(cb);
        row.appendChild(document.createTextNode('开启'));
        wrap.appendChild(row);
        inputs[spec.id] = () => cb.checked;
      } else if (spec.type === 'select') {
        const sel = document.createElement('select');
        (spec.options || []).forEach((v, i) => {
          const o = document.createElement('option');
          o.value = v;
          o.textContent = (spec.valueLabels && spec.valueLabels[i]) || v;
          sel.appendChild(o);
        });
        sel.value = String(it.values[spec.id] !== undefined ? it.values[spec.id] : (spec.default || ''));
        wrap.appendChild(sel);
        inputs[spec.id] = () => sel.value;
      } else if (spec.type === 'secret') {
        const row = el('div', 'row');
        const inp = document.createElement('input');
        inp.type = 'password';
        inp.style.flex = '1';
        inp.autocomplete = 'new-password';
        const has = it.secretSet && it.secretSet[spec.id];
        inp.placeholder = has ? '已设置（留空保持原密钥不变）' : '未设置，请输入密钥';
        row.appendChild(inp);
        if (has) {
          const clr = el('button', 'btn btn-sm', '清除');
          clr.onclick = () => { inp.value = '__CLEAR__'; inputs[spec.id] = () => '__CLEAR__'; clr.textContent = '待保存'; };
          row.appendChild(clr);
        }
        wrap.appendChild(row);
        inputs[spec.id] = () => inp.value === '__CLEAR__' ? '__CLEAR__' : inp.value;
      } else if (spec.type === 'number') {
        const inp = document.createElement('input');
        inp.type = 'number';
        inp.value = Number(it.values[spec.id] || 0);
        wrap.appendChild(inp);
        inputs[spec.id] = () => Number(inp.value || 0);
      } else {
        const inp = spec.multiline ? document.createElement('textarea') : document.createElement('input');
        if (!spec.multiline) inp.type = 'text';
        inp.value = it.values[spec.id] !== undefined ? String(it.values[spec.id]) : '';
        wrap.appendChild(inp);
        inputs[spec.id] = () => inp.value;
      }
      if (spec.description) wrap.appendChild(el('div', 'hint', spec.description));
      f.appendChild(wrap);
    }
    const save = el('button', 'btn btn-sm btn-primary', '保存参数');
    save.onclick = async () => {
      const vals = {};
      for (const k of Object.keys(inputs)) vals[k] = inputs[k]();
      try { await invoke('save_extension_options', { extId: it.id, values: vals }); openForms.clear(); await refresh(true); }
      catch (e) { alert('保存失败：' + e); }
    };
    const cancel = el('button', 'btn btn-sm', '取消');
    cancel.style.marginLeft = '8px';
    cancel.onclick = () => { openForms.clear(); renderList(); };
    const actions = el('div', 'form-actions');
    actions.append(save, cancel);
    f.appendChild(actions);
    return f;
  }

  function buildManifestForm(it) {
    const f = el('div', 'form');
    f.appendChild(el('b', '', '编辑清单（即时热生效） · ' + it.id));
    f.appendChild(el('div', 'hint', 'id 不可改；可直接改 script、prompt、options、submenu 或 after（如把 show-result 改成 paste-result）。保存后下一次划词即用新代码。'));
    const ta = document.createElement('textarea');
    ta.value = it.manifestJson;
    ta.style.minHeight = '240px';
    ta.style.fontFamily = 'Consolas, monospace';
    ta.style.fontSize = '12px';
    f.appendChild(ta);
    const save = el('button', 'btn btn-sm btn-primary', '保存并热生效');
    save.onclick = async () => {
      try {
        JSON.parse(ta.value);
      } catch (e) { alert('JSON 格式有误：' + e.message); return; }
      try {
        await invoke('save_extension_manifest', { extId: it.id, manifestText: ta.value });
        openForms.clear();
        await refresh(true);
      } catch (e) { alert('保存失败：' + e); }
    };
    const cancel = el('button', 'btn btn-sm', '取消');
    cancel.style.marginLeft = '8px';
    cancel.onclick = () => { openForms.clear(); renderList(); };
    const actions = el('div', 'form-actions');
    actions.append(save, cancel);
    f.appendChild(actions);
    return f;
  }

  function init() {
    const sel = $e('extTpl');
    if (!sel) return;
    TEMPLATES.forEach((t, i) => {
      const o = document.createElement('option');
      o.value = String(i);
      o.textContent = t.name;
      sel.appendChild(o);
    });
    $e('extLoadTpl').onclick = () => {
      const t = TEMPLATES[Number(sel.value) || 0];
      $e('extManifestText').value = JSON.stringify(t.manifest, null, 2);
      $e('extMainJsText').value = t.mainJs || '';
      setStatus('已填入模板，可直接点「安装 / 热更新」，或先改名字/id/script。');
    };
    $e('extInstallInline').onclick = async () => {
      let m;
      try { m = JSON.parse($e('extManifestText').value); }
      catch (e) { setStatus('manifest JSON 格式错误：' + e.message, true); return; }
      setStatus('正在安装…');
      try {
        const r = await invoke('install_inline_extension', { manifest: m, mainJs: $e('extMainJsText').value || null });
        openForms.clear();
        await refresh(true);
        setStatus('已安装并即时生效：' + r.name + '（v' + r.version + '）。划词选中文字即可看到新按钮！');
      } catch (e) {
        setStatus('安装失败：' + e, true);
      }
    };
    $e('extReload').onclick = async () => {
      openForms.clear();
      try { await invoke('reload_extensions'); await refresh(true); setStatus('已重新扫描扩展目录。'); }
      catch (e) { setStatus(String(e), true); }
    };
    $e('extOpenDir').onclick = () => invoke('open_extensions_folder').catch((e) => alert(String(e)));
    $e('extRestoreBuiltin').onclick = async () => {
      try { await invoke('restore_builtin_extensions'); openForms.clear(); await refresh(true); setStatus('已恢复内置「AI 写作」扩展。'); }
      catch (e) { setStatus(String(e), true); }
    };
    $e('extImportZipBtn').onclick = async () => {
      const p = $e('extZipPath').value.trim();
      if (!p) { setStatus('请粘贴 .zip 或 .clipext 文件的完整路径', true); return; }
      try { const r = await invoke('import_extension_zip', { path: p }); openForms.clear(); await refresh(true); setStatus('已导入扩展：' + r.name + '（v' + r.version + '）'); }
      catch (e) { setStatus('导入失败：' + e, true); }
    };
    $e('extImportFolderBtn').onclick = async () => {
      const p = $e('extFolderPath').value.trim();
      if (!p) { setStatus('请粘贴扩展文件夹路径（内含 manifest.json）', true); return; }
      try { const r = await invoke('import_extension_folder', { path: p }); openForms.clear(); await refresh(true); setStatus('已导入扩展：' + r.name + '（v' + r.version + '）'); }
      catch (e) { setStatus('导入失败：' + e, true); }
    };
    $e('extInstallUrlBtn').onclick = async () => {
      const u = $e('extUrlInput').value.trim();
      if (!u) { setStatus('请输入扩展包 https:// 直链', true); return; }
      setStatus('正在下载安装…');
      try { const r = await invoke('install_extension_url', { url: u }); openForms.clear(); await refresh(true); setStatus('已从链接安装：' + r.name + '（以后可点「按来源更新」升级）'); }
      catch (e) { setStatus('下载安装失败：' + e, true); }
    };
    $e('extCopyGuide').onclick = async () => {
      try { await invoke('copy_text', { text: EXT_DEV_GUIDE }); setStatus('已复制《AI 扩展开发规范》到剪贴板，直接粘给 AI 让它帮你写工具即可。'); }
      catch (e) { setStatus('复制失败：' + e, true); }
    };

    listen('extensions-changed', () => { refresh(false).then(() => {}); });
    // Seed the JSON box with template 1 immediately for convenience.
    $e('extLoadTpl').click();
    setStatus('');
  }

  window.ExtPage = { init, refresh, previewItems };
  init();
})();
