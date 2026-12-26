const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const ICONS = window.CLICONS;

let cfg = null;
let formOpen = false;
let lastSavedAt = 0;
let dragIdx = null;

const DEFAULTS = {
  hideDistance: 220,
  offsetY: 18,
  blacklist: ['windowsterminal.exe', 'cmd.exe', 'powershell.exe', 'pwsh.exe', 'mstsc.exe', 'keepass.exe'],
  autoStart: false,
  translateApi: 'https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl=zh-CN&dt=t&q=',
  toolbarMode: 'wide',
  toolbarIconSize: 'm',
  toolbarOpacity: 96,
  bubbleOpacity: 97,
  position: 'auto',
  maxActions: 0,
  translateEngine: 'baidu',
  baiduAppId: '',
  baiduSecret: '',
  translateFallback: true,
};

function clamp(v, lo, hi) {
  v = Number(v);
  if (!isFinite(v)) return lo;
  return Math.min(hi, Math.max(lo, v));
}

/* ---------- 页面切换 ---------- */
const PAGES = ['ai', 'toolbar', 'ext', 'general'];
function switchPage(page, scrollToTop = true) {
  if (!PAGES.includes(page)) page = 'ai';
  document.querySelectorAll('.nav-item').forEach((b) => b.classList.toggle('active', b.dataset.page === page));
  document.querySelectorAll('.page').forEach((p) => p.classList.toggle('active', p.id === 'page-' + page));
  if (scrollToTop) $('content').scrollTop = 0;
  try { localStorage.setItem('cliplens.settings.page', page); } catch (e) {}
}

/* ---------- 加载 / 保存 ---------- */
async function load() {
  cfg = await invoke('get_config');
  cfg.settings = Object.assign({}, DEFAULTS, cfg.settings || {});
  renderProviders();
  renderActions();
  renderToolbar();
  renderGeneral();
  if (window.ExtPage) {
    window.ExtPage.refresh(true).then(() => renderPreview());
  }
}

function saved() {
  lastSavedAt = Date.now();
  return invoke('save_config', { config: cfg })
    .then(() => {
      $('saveStatus').textContent = '已保存 ✓';
      setTimeout(() => {
        if ($('saveStatus').textContent === '已保存 ✓') $('saveStatus').textContent = '';
      }, 1800);
    })
    .catch((e) => ($('saveStatus').textContent = '保存失败: ' + e));
}

function el(tag, cls, text) {
  const d = document.createElement(tag);
  if (cls) d.className = cls;
  if (text !== undefined) d.textContent = text;
  return d;
}

let openFormKey = null;

function closeForm() {
  $('providerForm').innerHTML = '';
  $('actionForm').innerHTML = '';
  document.querySelectorAll('.inline-edit-form').forEach((n) => n.remove());
  document.querySelectorAll('.card[data-restore-drag="1"]').forEach((c) => {
    c.draggable = true;
    delete c.dataset.restoreDrag;
  });
  openFormKey = null;
  formOpen = false;
}

/* ---------- providers ---------- */
function renderProviders() {
  const box = $('providers');
  box.innerHTML = '';
  if (!cfg.providers.length) {
    box.appendChild(el('div', 'muted', '还没有服务商，点击“添加服务商”。'));
  }
  cfg.providers.forEach((p) => {
    const card = el('div', 'card');
    const row = el('div', 'row');
    row.appendChild(el('b', '', p.name));
    row.appendChild(el('span', 'muted', p.apiKey ? 'Key 已配置' : 'Key 未配置'));
    row.appendChild(el('span', 'grow'));
    const en = document.createElement('input');
    en.type = 'checkbox';
    en.checked = p.enabled;
    en.title = '启用';
    en.onchange = () => { p.enabled = en.checked; saved(); };
    row.appendChild(en);
    const edit = el('button', 'btn btn-sm', '编辑');
    edit.onclick = () => providerForm(p, card);
    const del = el('button', 'btn btn-sm btn-danger', '删除');
    del.onclick = () => {
      cfg.providers = cfg.providers.filter((x) => x.id !== p.id);
      renderProviders();
      saved();
    };
    row.append(edit, del);
    card.appendChild(row);
    card.appendChild(el('div', 'info', p.baseUrl));
    const chips = el('div', '');
    p.models.forEach((m) => chips.appendChild(el('span', 'chip', m)));
    card.appendChild(chips);
    box.appendChild(card);
  });
}

function providerForm(p, hostCard) {
  const key = p ? 'p:' + p.id : 'p:new';
  if (openFormKey === key) { closeForm(); return; }
  closeForm();
  openFormKey = key;
  formOpen = true;
  const f = el('div', 'form' + (hostCard ? ' inline-edit-form' : ''));
  f.innerHTML =
    '<b>' + (p ? '编辑服务商' : '添加服务商') + '</b>' +
    '<label>名称</label><input type="text" id="pfName">' +
    '<label>Base URL（含版本前缀，如 https://api.deepseek.com/v1，不要带 /chat/completions）</label><input type="text" id="pfUrl">' +
    '<label>API Key</label><div class="row"><input type="password" id="pfKey" style="flex:1"><button class="btn btn-sm" id="pfShow" type="button">显示</button></div>' +
    '<label>模型（逗号分隔，可多个）</label><input type="text" id="pfModels" placeholder="deepseek-chat, deepseek-reasoner">' +
    '<label class="check" style="margin-top:10px"><input type="checkbox" id="pfEnabled"> 启用</label>' +
    '<div class="form-actions"><button class="btn btn-primary" id="pfSave">保存</button><button class="btn" id="pfCancel">取消</button></div>';
  (hostCard || $('providerForm')).appendChild(f);
  f.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  $('pfName').value = p ? p.name : '';
  $('pfUrl').value = p ? p.baseUrl : '';
  $('pfKey').value = p ? p.apiKey : '';
  $('pfModels').value = p ? p.models.join(', ') : '';
  $('pfEnabled').checked = p ? p.enabled : true;
  $('pfShow').onclick = () => {
    const k = $('pfKey');
    k.type = k.type === 'password' ? 'text' : 'password';
    $('pfShow').textContent = k.type === 'password' ? '显示' : '隐藏';
  };
  $('pfCancel').onclick = closeForm;
  $('pfSave').onclick = () => {
    const np = {
      id: p ? p.id : 'p' + Date.now(),
      name: $('pfName').value.trim() || '未命名',
      baseUrl: $('pfUrl').value.trim().replace(/\/+$/, ''),
      apiKey: $('pfKey').value.trim(),
      models: $('pfModels').value.split(/[,，\s]+/).filter(Boolean),
      enabled: $('pfEnabled').checked,
    };
    if (!np.baseUrl) { alert('请填写 Base URL'); return; }
    if (p) Object.assign(p, np);
    else cfg.providers.push(np);
    closeForm();
    renderProviders();
    saved();
  };
}

/* ---------- 工具条：显示模式与预览 ---------- */
function renderToolbar() {
  const s = cfg.settings;
  const mode = s.toolbarMode === 'compact' ? 'compact' : 'wide';
  const size = ['s', 'm', 'l'].includes(s.toolbarIconSize) ? s.toolbarIconSize : 'm';
  document.querySelectorAll('#modeSeg button').forEach((b) => b.classList.toggle('on', b.dataset.mode === mode));
  document.querySelectorAll('#sizeSeg button').forEach((b) => b.classList.toggle('on', b.dataset.size === size));
  $('sizeRow').hidden = mode !== 'compact';
  renderPreview();
}

function pvButton(name, icon) {
  const b = el('span', 'tb-btn');
  const i = el('span', 'tb-icon');
  ICONS.render(i, icon || '•');
  b.append(i, el('span', 'tb-label', name));
  return b;
}

function renderPreview() {
  if (!cfg) return;
  const s = cfg.settings;
  const bar = $('previewBar');
  bar.replaceChildren();
  bar.className = 'pv-bar';
  if (s.toolbarMode === 'compact') {
    bar.classList.add('compact', 'sz-' + (['s', 'm', 'l'].includes(s.toolbarIconSize) ? s.toolbarIconSize : 'm'));
  }
  const op = clamp(s.toolbarOpacity, 40, 100);
  bar.style.background = 'rgba(24, 26, 32, ' + (op / 100).toFixed(2) + ')';

  const enabled = (cfg.actions || []).filter((a) => a.enabled);
  const limit = Math.floor(Number(s.maxActions) || 0);
  const shown = limit > 0 ? enabled.slice(0, limit) : enabled;
  shown.forEach((a) => bar.appendChild(pvButton(a.name, a.icon)));
  const extItems = window.ExtPage ? window.ExtPage.previewItems() : [];
  if (shown.length && extItems.length) bar.appendChild(el('span', 'sep'));
  extItems.forEach((t) => {
    const label = t.hasSubmenu ? (s.toolbarMode === 'compact' ? t.title : t.title + ' ▾') : t.title;
    bar.appendChild(pvButton(label, t.icon));
  });

  let note = s.toolbarMode === 'compact' ? '紧凑模式：仅显示图标，鼠标悬停显示名称。' : '宽松模式：图标与文字并排显示。';
  if (!enabled.length && !extItems.length) note += ' 暂未启用任何动作。';
  else if (limit > 0 && enabled.length > limit) note += ' 已启用 ' + enabled.length + ' 个动作，按上限仅显示前 ' + limit + ' 个。';
  $('previewNote').textContent = note;
}

/* ---------- 工具条动作 ---------- */
const BUILTINS = [
  ['copy', '复制'],
  ['char-count', '字数统计'],
  ['append-clipboard', '追加剪贴板'],
  ['open-link', '打开链接'],
  ['quick-translate', '快速翻译（免Key）'],
  ['speak', '朗读（本地离线语音）'],
  ['memo', '临时备忘（置顶小窗）'],
];

function renderActions() {
  const box = $('actions');
  box.innerHTML = '';
  if (!cfg.actions.length) {
    box.appendChild(el('div', 'muted', '还没有动作，点击“添加动作”。'));
  }
  cfg.actions.forEach((a, idx) => {
    const card = el('div', 'card');
    card.draggable = true;
    const row = el('div', 'row');
    const grip = el('span', 'grip', '⋮⋮');
    grip.title = '按住拖动排序';
    row.appendChild(grip);
    const ic = el('span', 'act-ic');
    ICONS.render(ic, a.icon || '•');
    row.appendChild(ic);
    row.appendChild(el('b', '', a.name));
    const typeLabel = a.type === 'ai' ? 'AI' : a.type === 'command' ? '命令' : a.type === 'url' ? '网页' : '内置';
    row.appendChild(el('span', 'badge', typeLabel));
    if (a.type === 'ai' && a.model) row.appendChild(el('span', 'chip', a.model));
    row.appendChild(el('span', 'grow'));
    const en = document.createElement('input');
    en.type = 'checkbox';
    en.checked = a.enabled;
    en.title = '在工具条显示';
    en.onchange = () => { a.enabled = en.checked; renderPreview(); saved(); };
    row.appendChild(en);
    const up = el('button', 'btn btn-sm', '↑');
    up.type = 'button';
    up.disabled = idx === 0;
    up.onclick = () => {
      [cfg.actions[idx - 1], cfg.actions[idx]] = [cfg.actions[idx], cfg.actions[idx - 1]];
      renderActions();
      renderPreview();
      saved();
    };
    const down = el('button', 'btn btn-sm', '↓');
    down.type = 'button';
    down.disabled = idx === cfg.actions.length - 1;
    down.onclick = () => {
      [cfg.actions[idx + 1], cfg.actions[idx]] = [cfg.actions[idx], cfg.actions[idx + 1]];
      renderActions();
      renderPreview();
      saved();
    };
    const edit = el('button', 'btn btn-sm', '编辑');
    edit.type = 'button';
    edit.onclick = () => actionForm(a, card);
    const del = el('button', 'btn btn-sm btn-danger', '删除');
    del.type = 'button';
    del.onclick = () => {
      cfg.actions = cfg.actions.filter((x) => x.id !== a.id);
      renderActions();
      renderPreview();
      saved();
    };
    row.append(up, down, edit, del);
    card.appendChild(row);
    if (a.type === 'url' && a.url) card.appendChild(el('div', 'info', a.url));

    card.addEventListener('dragstart', (e) => {
      dragIdx = idx;
      card.classList.add('dragging');
      try {
        e.dataTransfer.effectAllowed = 'move';
        e.dataTransfer.setData('text/plain', String(idx));
      } catch (err) {}
    });
    card.addEventListener('dragend', () => {
      dragIdx = null;
      card.classList.remove('dragging');
      box.querySelectorAll('.drag-over').forEach((c) => c.classList.remove('drag-over'));
    });
    card.addEventListener('dragover', (e) => {
      if (dragIdx === null || dragIdx === idx) return;
      e.preventDefault();
      card.classList.add('drag-over');
    });
    card.addEventListener('dragleave', () => card.classList.remove('drag-over'));
    card.addEventListener('drop', (e) => {
      e.preventDefault();
      if (dragIdx === null || dragIdx === idx) return;
      const moved = cfg.actions.splice(dragIdx, 1)[0];
      cfg.actions.splice(idx, 0, moved);
      dragIdx = null;
      renderActions();
      renderPreview();
      saved();
    });

    box.appendChild(card);
  });
}

function actionForm(a, hostCard) {
  const key = a ? 'a:' + a.id : 'a:new';
  if (openFormKey === key) { closeForm(); return; }
  closeForm();
  openFormKey = key;
  formOpen = true;
  if (hostCard && hostCard.draggable) {
    hostCard.draggable = false;
    hostCard.dataset.restoreDrag = '1';
  }
  const f = el('div', 'form' + (hostCard ? ' inline-edit-form' : ''));
  f.innerHTML =
    '<b>' + (a ? '编辑动作' : '添加动作') + '</b>' +
    '<div class="grid2">' +
    '<div><label>名称</label><input type="text" id="afName"></div>' +
    '<div><label>自定义图标（可选，emoji 或单字）</label><input type="text" id="afIcon" placeholder="也可从下方图标库点选"></div>' +
    '</div>' +
    '<label>内置图标（单色，点击选用）</label>' +
    '<input type="search" id="afIconSearch" class="icon-search" placeholder="搜索内置图标（共 ' + ICONS.names.length + ' 个，支持中英文关键词）">' +
    '<div class="icon-picker">' +
    '<div class="icon-preview"><span id="afIconPrev"></span></div>' +
    '<div class="icon-grid" id="afIconGrid"></div>' +
    '</div>' +
    '<label>类型</label><select id="afType"><option value="ai">AI 动作</option><option value="command">外部命令</option><option value="builtin">内置动作</option><option value="url">网页链接模板（发送到网页 AI）</option></select>' +
    '<div id="afBuiltinBox"><label>内置功能</label><select id="afBuiltin"></select></div>' +
    '<div id="afUrlBox">' +
    '<label>常用模板快速填入</label><select id="afUrlPreset">' +
    '<option value="">选择后自动填入下方模板…</option>' +
    '<option value="doubao">豆包网页（自动发送，需配套油猴脚本）</option>' +
    '<option value="doubao-manual">豆包网页（只填入不发送，需配套油猴脚本）</option>' +
    '<option value="metaso">秘塔 AI 搜索（原生直达，无需脚本）</option>' +
    '<option value="nano">纳米 AI 搜索（原生直达，无需脚本）</option>' +
    '<option value="chatgpt">ChatGPT 网页（只填入输入框，需能访问）</option>' +
    '<option value="baidu">百度搜索</option>' +
    '<option value="google">Google 搜索</option>' +
    '</select>' +
    '<label>URL 模板（{{text}} 替换为编码后的内容）</label><input type="text" id="afUrl" placeholder="https://www.doubao.com/chat/?cliplens_q={{text}}">' +
    '<div class="row" style="margin-top:8px;align-items:flex-start">' +
    '<button class="btn btn-sm" id="copyUserscript" type="button" style="flex:none">复制配套油猴脚本</button>' +
    '<span class="muted" style="font-size:12px;line-height:1.5">仅「豆包」模板需脚本：浏览器装「篡改猴 Tampermonkey」扩展后，点「添加新脚本」把脚本粘贴保存一次即可。秘塔/搜索类模板不需要脚本。</span>' +
    '</div>' +
    '</div>' +
    '<div id="afAiBox">' +
    '<div class="grid2">' +
    '<div><label>服务商</label><select id="afProvider"></select></div>' +
    '<div><label>模型</label><select id="afModel"></select></div>' +
    '</div>' +
    '</div>' +
    '<div id="afPromptBox">' +
    '<label id="afPromptLabel">提示词（{{text}} 代表选中文本；内置「问AI」留空使用默认提示词，其他动作留空则手动提问）</label><textarea id="afPrompt"></textarea>' +
    '</div>' +
    '<div id="afCmdBox">' +
    '<label>程序路径或命令</label><input type="text" id="afCommand" placeholder="例如 es.exe 或完整路径">' +
    '<label>参数（每行一个，{{text}} 代表选中文本）</label><textarea id="afArgs"></textarea>' +
    '</div>' +
    '<div class="form-actions"><button class="btn btn-primary" id="afSave" type="button">保存</button><button class="btn" id="afCancel" type="button">取消</button></div>';
  (hostCard || $('actionForm')).appendChild(f);
  f.scrollIntoView({ behavior: 'smooth', block: 'nearest' });

  const grid = $('afIconGrid');
  ICONS.names.forEach((name) => {
    const label = ICONS.label(name);
    const b = document.createElement('button');
    b.type = 'button';
    b.title = label + ' (' + name + ')';
    b.dataset.icon = name;
    b.dataset.kw = (name + ' ' + label).toLowerCase();
    b.innerHTML = ICONS.svg(name);
    b.onclick = () => {
      $('afIcon').value = 'svg:' + name;
      syncIcon();
    };
    grid.appendChild(b);
  });
  $('afIconSearch').oninput = () => {
    const q = $('afIconSearch').value.trim().toLowerCase();
    grid.querySelectorAll('button').forEach((b) => { b.hidden = !!(q && !b.dataset.kw.includes(q)); });
  };
  const syncIcon = () => {
    const raw = $('afIcon').value.trim();
    ICONS.render($('afIconPrev'), raw);
    const cur = ICONS.nameOf(raw);
    grid.querySelectorAll('button').forEach((x) => x.classList.toggle('on', x.dataset.icon === cur));
    if (cur) {
      const on = grid.querySelector('button.on');
      if (on) on.scrollIntoView({ block: 'nearest' });
    }
  };
  $('afIcon').oninput = syncIcon;
  $('afIcon').value = a ? (a.icon || '') : '';
  syncIcon();

  BUILTINS.forEach(([v, n]) => {
    const o = document.createElement('option');
    o.value = v;
    o.textContent = n;
    $('afBuiltin').appendChild(o);
  });
  const defOpt = document.createElement('option');
  defOpt.value = '';
  defOpt.textContent = '默认（第一个启用的服务商）';
  $('afProvider').appendChild(defOpt);
  cfg.providers.forEach((p) => {
    const o = document.createElement('option');
    o.value = p.id;
    o.textContent = p.name + (p.enabled ? '' : '（已禁用）');
    $('afProvider').appendChild(o);
  });
  const fillModels = () => {
    const pid = $('afProvider').value;
    const p = cfg.providers.find((x) => x.id === pid) || cfg.providers.find((x) => x.enabled) || cfg.providers[0];
    $('afModel').innerHTML = '';
    const d = document.createElement('option');
    d.value = '';
    d.textContent = '默认（第一个模型）';
    $('afModel').appendChild(d);
    (p ? p.models : []).forEach((m) => {
      const o = document.createElement('option');
      o.value = m;
      o.textContent = m;
      $('afModel').appendChild(o);
    });
  };
  $('afProvider').onchange = fillModels;
  fillModels();
  $('afName').value = a ? a.name : '';
  $('afType').value = a ? a.type : 'ai';
  $('afBuiltin').value = a && a.builtin ? a.builtin : 'copy';
  $('afProvider').value = a ? a.provider : '';
  fillModels();
  $('afModel').value = a ? a.model : '';
  $('afPrompt').value = a ? a.prompt : '';
  $('afCommand').value = a ? a.command : '';
  $('afArgs').value = a ? a.args.join('\n') : '';
  $('afUrl').value = a && a.url ? a.url : '';

  const URL_PRESETS = {
    doubao: { name: '豆包', icon: 'svg:sparkles', url: 'https://www.doubao.com/chat/?cliplens_q={{text}}' },
    'doubao-manual': { name: '豆包（手动发）', icon: 'svg:message', url: 'https://www.doubao.com/chat/?cliplens_q={{text}}&send=0' },
    metaso: { name: '秘塔搜索', icon: 'svg:search', url: 'https://metaso.cn/?q={{text}}' },
    nano: { name: '纳米AI', icon: 'svg:search', url: 'https://www.n.cn/?q={{text}}' },
    chatgpt: { name: 'ChatGPT', icon: 'svg:send', url: 'https://chatgpt.com/?q={{text}}' },
    baidu: { name: '百度搜索', icon: 'svg:search', url: 'https://www.baidu.com/s?wd={{text}}' },
    google: { name: 'Google', icon: 'svg:search', url: 'https://www.google.com/search?q={{text}}' },
  };
  const applyPreset = (key) => {
    const p = URL_PRESETS[key];
    if (!p) return;
    $('afUrl').value = p.url;
    const curName = $('afName').value.trim();
    if (!curName || curName === '未命名' || Object.values(URL_PRESETS).some((x) => x.name === curName)) {
      $('afName').value = p.name;
    }
    if (!$('afIcon').value.trim() || $('afIcon').value.trim() === '•') {
      $('afIcon').value = p.icon;
      syncIcon();
    }
  };
  $('afUrlPreset').onchange = () => applyPreset($('afUrlPreset').value);
  $('copyUserscript').onclick = async () => {
    try {
      const code = await invoke('get_userscript');
      await invoke('copy_text', { text: code });
      $('copyUserscript').textContent = '已复制脚本 ✓';
      setTimeout(() => {
        const b = $('copyUserscript');
        if (b) b.textContent = '复制配套油猴脚本';
      }, 2500);
    } catch (e) {
      alert('复制脚本失败：' + e);
    }
  };

  const syncType = () => {
    const t = $('afType').value;
    if (t === 'url' && !$('afUrl').value.trim()) applyPreset('doubao');
    $('afBuiltinBox').style.display = t === 'builtin' ? '' : 'none';
    $('afAiBox').style.display = t === 'ai' ? '' : 'none';
    $('afCmdBox').style.display = t === 'command' ? '' : 'none';
    $('afUrlBox').style.display = t === 'url' ? '' : 'none';
    $('afPromptBox').style.display = t === 'ai' || t === 'url' ? '' : 'none';
    $('afPromptLabel').textContent = t === 'url'
      ? '提示词（可选，{{text}} 代表选中文本；留空则只发送选中文本；写「请翻译：{{text}}」会先加提示词）'
      : '提示词（{{text}} 代表选中文本；内置「问AI」留空使用默认提示词，其他动作留空则手动提问）';
  };
  $('afType').onchange = syncType;
  syncType();
  $('afCancel').onclick = closeForm;
  $('afSave').onclick = () => {
    const t = $('afType').value;
    const na = {
      id: a ? a.id : 'a' + Date.now(),
      name: $('afName').value.trim() || '未命名',
      icon: $('afIcon').value.trim() || '•',
      type: t,
      builtin: t === 'builtin' ? $('afBuiltin').value : '',
      command: t === 'command' ? $('afCommand').value.trim() : '',
      url: t === 'url' ? $('afUrl').value.trim() : (a && a.url ? a.url : ''),
      args: t === 'command' ? $('afArgs').value.split('\n').map((s) => s.trim()).filter(Boolean) : [],
      provider: t === 'ai' ? $('afProvider').value : '',
      model: t === 'ai' ? $('afModel').value : '',
      prompt: t === 'ai' || t === 'url' ? $('afPrompt').value : '',
      display: 'window',
      enabled: a ? a.enabled : true,
    };
    if (t === 'command' && !na.command) { alert('请填写程序路径或命令'); return; }
    if (t === 'url') {
      if (!/^https?:\/\//i.test(na.url)) { alert('请填写以 http:// 或 https:// 开头的 URL 模板'); return; }
      if (!na.url.includes('{{text}}') && !confirm('URL 模板里没有 {{text}}，点击按钮只会打开该网址并把组装文本复制到剪贴板。确定保存吗？')) return;
    }
    if (a) Object.assign(a, na);
    else cfg.actions.push(na);
    closeForm();
    renderActions();
    renderPreview();
    saved();
  };
}

/* ---------- 常规设置 ---------- */
function renderGeneral() {
  const s = cfg.settings;

  const to = $('toolbarOpacity');
  to.value = clamp(s.toolbarOpacity, 40, 100);
  $('toolbarOpacityVal').textContent = to.value + '%';
  to.oninput = () => {
    s.toolbarOpacity = clamp(to.value, 40, 100);
    $('toolbarOpacityVal').textContent = s.toolbarOpacity + '%';
    renderPreview();
  };
  to.onchange = () => { s.toolbarOpacity = clamp(to.value, 40, 100); saved(); };

  const bo = $('bubbleOpacity');
  bo.value = clamp(s.bubbleOpacity, 40, 100);
  $('bubbleOpacityVal').textContent = bo.value + '%';
  bo.oninput = () => {
    s.bubbleOpacity = clamp(bo.value, 40, 100);
    $('bubbleOpacityVal').textContent = s.bubbleOpacity + '%';
  };
  bo.onchange = () => { s.bubbleOpacity = clamp(bo.value, 40, 100); saved(); };

  $('position').value = ['auto', 'below', 'above'].includes(s.position) ? s.position : 'auto';
  $('position').onchange = () => { s.position = $('position').value; saved(); };

  $('maxActions').value = Math.max(0, Math.floor(Number(s.maxActions) || 0));
  $('maxActions').onchange = () => {
    const v = clamp($('maxActions').value, 0, 20);
    s.maxActions = Math.floor(v);
    $('maxActions').value = s.maxActions;
    renderPreview();
    saved();
  };

  $('hideDistance').value = s.hideDistance;
  $('offsetY').value = s.offsetY;
  $('blacklist').value = (s.blacklist || []).join('\n');
  $('translateApi').value = s.translateApi || '';
  $('autoStart').checked = !!s.autoStart;

  /* ---- 快译 ---- */
  $('translateEngine').value = s.translateEngine === 'gtx' ? 'gtx' : 'baidu';
  $('baiduAppId').value = s.baiduAppId || '';
  $('baiduSecret').value = s.baiduSecret || '';
  $('baiduSecret').type = 'password';
  $('baiduSecretShow').textContent = '显示';
  $('translateFallback').checked = s.translateFallback !== false;
  $('testTranslateResult').textContent = '';
  const syncTranslate = () => {
    const gtxOnly = $('translateEngine').value === 'gtx';
    $('baiduBox').style.display = gtxOnly ? 'none' : '';
  };
  syncTranslate();
  $('translateEngine').onchange = () => {
    s.translateEngine = $('translateEngine').value === 'gtx' ? 'gtx' : 'baidu';
    syncTranslate();
    $('testTranslateResult').textContent = '';
    saved();
  };
  $('baiduAppId').onchange = () => { s.baiduAppId = $('baiduAppId').value.trim(); $('baiduAppId').value = s.baiduAppId; saved(); };
  $('baiduSecret').onchange = () => { s.baiduSecret = $('baiduSecret').value.trim(); $('baiduSecret').value = s.baiduSecret; saved(); };
  $('baiduSecretShow').onclick = () => {
    const k = $('baiduSecret');
    k.type = k.type === 'password' ? 'text' : 'password';
    $('baiduSecretShow').textContent = k.type === 'password' ? '显示' : '隐藏';
  };
  $('translateFallback').onchange = () => { s.translateFallback = $('translateFallback').checked; saved(); };
  $('translateApi').onchange = () => { s.translateApi = $('translateApi').value.trim(); saved(); };

  $('hideDistance').onchange = () => { s.hideDistance = parseInt($('hideDistance').value, 10) || DEFAULTS.hideDistance; $('hideDistance').value = s.hideDistance; saved(); };
  $('offsetY').onchange = () => { s.offsetY = parseInt($('offsetY').value, 10) || DEFAULTS.offsetY; $('offsetY').value = s.offsetY; saved(); };
  $('blacklist').onchange = () => { s.blacklist = $('blacklist').value.split('\n').map((x) => x.trim()).filter(Boolean); saved(); };
  $('autoStart').onchange = () => { s.autoStart = $('autoStart').checked; saved(); };
}

function resetDefaults() {
  if (!confirm('确定将工具条外观与常规参数恢复为默认值吗？\nAI 服务商、动作列表、开机自启和快译凭据不会受影响。')) return;
  const keepAutoStart = !!cfg.settings.autoStart;
  const appId = cfg.settings.baiduAppId;
  const secret = cfg.settings.baiduSecret;
  cfg.settings = Object.assign({}, DEFAULTS, {
    blacklist: DEFAULTS.blacklist.slice(),
    autoStart: keepAutoStart,
    baiduAppId: appId,
    baiduSecret: secret,
  });
  renderToolbar();
  renderGeneral();
  saved();
}

/* ---------- 设置项搜索 ---------- */
const SEARCH = [
  { page: 'ai', sel: '#providers', label: 'AI 服务商（接口 / API Key / 模型）', where: 'AI 设置', keys: 'ai 服务商 provider 模型 model api key baseurl 接口' },
  { page: 'toolbar', sel: '#modeSeg', label: '工具条显示模式（宽松 / 紧凑）', where: '工具条设置', keys: '工具条 模式 紧凑 宽松 显示 图标 文字 悬停' },
  { page: 'toolbar', sel: '#sizeRow', label: '紧凑模式图标尺寸', where: '工具条设置', keys: '图标 尺寸 大小 紧凑' },
  { page: 'toolbar', sel: '#previewBar', label: '工具条实时预览', where: '工具条设置', keys: '预览 实时 preview' },
  { page: 'toolbar', sel: '#actions', label: '工具条动作（添加 / 删除 / 排序 / 图标）', where: '工具条设置', keys: '动作 按钮 排序 拖拽 添加 删除 图标' },
  { page: 'toolbar', sel: '#addAction', label: '发送到网页 AI（豆包油猴脚本 / 秘塔 / 链接模板）', where: '工具条设置', keys: '豆包 网页 链接 模板 油猴 篡改猴 chatgpt 秘塔 url 脚本' },
  { page: 'ext', sel: '#extCopyGuide', label: 'AI 写扩展规范（复制给 AI）', where: '扩展管理', keys: '扩展 插件 ai 开发 规范 代码 热更新 不写死' },
  { page: 'ext', sel: '#extManifestText', label: '粘贴代码安装 / 热更新扩展', where: '扩展管理', keys: '安装 扩展 插件 粘贴 json main.js 热更新' },
  { page: 'ext', sel: '#extList', label: '已安装扩展列表（启停 / 参数 / 编辑清单 / 删除）', where: '扩展管理', keys: '扩展 插件 参数 密钥 secret 启停 卸载 导入' },
  { page: 'general', sel: '[data-key="toolbarOpacity"]', label: '工具条透明度', where: '常规设置', keys: '透明度 悬浮窗 工具条 透明' },
  { page: 'general', sel: '[data-key="bubbleOpacity"]', label: '结果窗口透明度', where: '常规设置', keys: '透明度 悬浮窗 气泡 翻译 窗口 透明 结果' },
  { page: 'general', sel: '[data-key="position"]', label: '触发显示位置', where: '常规设置', keys: '触发 位置 上方 下方 弹出 显示位置' },
  { page: 'general', sel: '[data-key="maxActions"]', label: '最大显示数量', where: '常规设置', keys: '最大 数量 显示 动作 限制 最多' },
  { page: 'general', sel: '[data-key="hideDistance"]', label: '工具条自动隐藏距离', where: '常规设置', keys: '隐藏 距离 自动' },
  { page: 'general', sel: '[data-key="offsetY"]', label: '工具条垂直偏移', where: '常规设置', keys: '偏移 距离 位置 垂直' },
  { page: 'general', sel: '[data-key="blacklist"]', label: '进程黑名单', where: '常规设置', keys: '黑名单 进程 排除 程序' },
  { page: 'general', sel: '[data-key="translateEngine"]', label: '快译翻译引擎', where: '常规设置', keys: '快译 翻译 引擎 百度 gtx 免key 备用' },
  { page: 'general', sel: '[data-key="baiduAppId"]', label: '百度翻译 AppID', where: '常规设置', keys: '百度 翻译 快译 appid 应用' },
  { page: 'general', sel: '[data-key="baiduSecret"]', label: '百度翻译密钥', where: '常规设置', keys: '百度 翻译 快译 密钥 secret 密码 key' },
  { page: 'general', sel: '[data-key="translateApi"]', label: '免 Key 接口地址', where: '常规设置', keys: '翻译 接口 快译 api 免key gtx 回退' },
  { page: 'general', sel: '#testTranslate', label: '测试翻译', where: '常规设置', keys: '测试 翻译 快译 验证' },
  { page: 'general', sel: '#autoStart', label: '开机自启', where: '常规设置', keys: '开机 自启 启动 自启动' },
];

function gotoSetting(item) {
  switchPage(item.page, false);
  let target = null;
  try { target = document.querySelector(item.sel); } catch (e) {}
  const focus = target ? (target.closest('.field') || target.closest('.card') || target.closest('section') || target) : null;
  if (!focus) return;
  requestAnimationFrame(() => {
    focus.scrollIntoView({ block: 'center', behavior: 'smooth' });
    focus.classList.remove('flash');
    void focus.offsetWidth;
    focus.classList.add('flash');
    setTimeout(() => focus.classList.remove('flash'), 1700);
  });
}

function runSearch(q) {
  const box = $('searchResults');
  const kw = q.trim().toLowerCase();
  if (!kw) {
    box.hidden = true;
    box.innerHTML = '';
    return;
  }
  const terms = kw.split(/\s+/);
  const hits = SEARCH.filter((it) => {
    const hay = (it.label + ' ' + it.keys + ' ' + it.where).toLowerCase();
    return terms.every((t) => hay.includes(t));
  });
  box.innerHTML = '';
  if (!hits.length) {
    box.appendChild(el('div', 'sr-empty', '没有匹配的设置项'));
    box.hidden = false;
    return;
  }
  hits.forEach((it) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'sr-item';
    b.appendChild(el('span', '', it.label));
    b.appendChild(el('span', 'where', it.where));
    b.onclick = () => {
      box.hidden = true;
      $('search').value = '';
      gotoSetting(it);
    };
    box.appendChild(b);
  });
  box.hidden = false;
}

/* ---------- 初始化 ---------- */
document.querySelectorAll('[data-ic]').forEach((n) => ICONS.render(n, 'svg:' + n.dataset.ic));
document.querySelectorAll('.nav-item').forEach((b) => {
  b.onclick = () => switchPage(b.dataset.page);
});
document.querySelectorAll('#modeSeg button').forEach((b) => {
  b.onclick = () => {
    cfg.settings.toolbarMode = b.dataset.mode === 'compact' ? 'compact' : 'wide';
    renderToolbar();
    saved();
  };
});
document.querySelectorAll('#sizeSeg button').forEach((b) => {
  b.onclick = () => {
    cfg.settings.toolbarIconSize = b.dataset.size;
    renderToolbar();
    saved();
  };
});

$('search').addEventListener('input', () => runSearch($('search').value));
$('search').addEventListener('focus', () => { if ($('search').value.trim()) runSearch($('search').value); });
$('search').addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    $('search').value = '';
    $('searchResults').hidden = true;
    $('search').blur();
  } else if (e.key === 'Enter') {
    const first = $('searchResults').querySelector('.sr-item');
    if (first) first.click();
  }
});
document.addEventListener('mousedown', (e) => {
  if (!e.target.closest('.search-wrap')) $('searchResults').hidden = true;
});

$('addProvider').onclick = () => providerForm(null);
$('addAction').onclick = () => actionForm(null);
$('testTranslate').onclick = async () => {
  const s = cfg.settings;
  s.translateEngine = $('translateEngine').value === 'gtx' ? 'gtx' : 'baidu';
  s.baiduAppId = $('baiduAppId').value.trim();
  s.baiduSecret = $('baiduSecret').value.trim();
  s.translateFallback = $('translateFallback').checked;
  s.translateApi = $('translateApi').value.trim();
  const out = $('testTranslateResult');
  out.style.color = '';
  out.textContent = '测试中…';
  await saved();
  try {
    const text = await invoke('test_translate', {});
    out.textContent = '成功：Hello, world! → ' + text;
  } catch (e) {
    out.style.color = 'var(--danger)';
    out.textContent = '失败：' + String(e);
  }
};
$('openConfig').onclick = () => invoke('open_config_file');
$('reload').onclick = load;
$('resetDefaults').onclick = resetDefaults;

$('exportConfigBtn').onclick = async () => {
  const btn = $('exportConfigBtn');
  const out = $('backupResult');
  btn.disabled = true;
  $('restartRow').style.display = 'none';
  out.style.display = 'block';
  out.style.color = '';
  out.textContent = '正在等待选择保存位置…';
  try {
    const p = await invoke('export_config_zip');
    if (p) {
      out.textContent = '导出成功：' + p + '（已剔除全部 API Key 与 Token，换机导入后按需补填密钥即可）';
    } else {
      out.textContent = '已取消导出。';
    }
  } catch (e) {
    out.style.color = 'var(--danger)';
    out.textContent = '导出失败：' + String(e);
  } finally {
    btn.disabled = false;
  }
};

$('importConfigBtn').onclick = async () => {
  if (!confirm('确定导入配置包吗？\n\n导入前会自动备份当前配置与扩展；本机已填写的 API Key / 密钥会保留。导入完成后重启 ClipLens 生效。')) return;
  const btn = $('importConfigBtn');
  const out = $('backupResult');
  btn.disabled = true;
  out.style.display = 'block';
  out.style.color = '';
  out.textContent = '请在弹出的窗口中选择要导入的 .zip 配置包…';
  try {
    const res = await invoke('import_config_zip');
    if (res) {
      out.textContent = '已恢复 ' + res.fileCount + ' 个文件。导入前的配置已备份到：' + res.backupDir + '\n请点击下方按钮重启后使用（重启后请确认 API Key / 扩展 Token 已就绪）。';
      $('restartRow').style.display = 'block';
      await load();
    } else {
      out.textContent = '已取消导入。';
    }
  } catch (e) {
    out.style.color = 'var(--danger)';
    out.textContent = '导入失败（未改动当前配置）：' + String(e);
  } finally {
    btn.disabled = false;
  }
};

$('restartNowBtn').onclick = () => {
  invoke('restart_cliplens').catch((e) => alert('重启失败：' + e));
};

listen('config-updated', () => {
  const b = $('banner');
  if (b) { b.hidden = true; b.textContent = ''; }
  if (formOpen) return;
  if (Date.now() - lastSavedAt < 1500) return;
  load();
});
listen('config-error', (e) => {
  const b = $('banner');
  b.hidden = false;
  b.textContent = '配置文件有错误，已沿用上一份配置：' + e.payload.msg;
});
listen('extensions-changed', () => {
  if (window.ExtPage) {
    window.ExtPage.refresh(false).then(() => { if (cfg) renderPreview(); });
  }
});
listen('settings-open', () => { if (!formOpen) load(); else if (cfg) { /* 保持未保存的表单 */ } });

let initialPage = 'ai';
try { initialPage = localStorage.getItem('cliplens.settings.page') || 'ai'; } catch (e) {}
switchPage(initialPage, false);
load();
