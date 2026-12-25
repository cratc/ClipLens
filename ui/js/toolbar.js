const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const wrap = document.getElementById('wrap');
const bar = document.getElementById('bar');
const actions = document.getElementById('actions');
const writing = document.getElementById('writing');
let revision = 0;
let running = false;

function dlog(m) {
  invoke('diag_log', { text: String(m) }).catch(() => {});
}

function button(name, icon) {
  const b = document.createElement('button');
  b.type = 'button';
  b.className = 'tb-btn';
  b.title = name;
  const i = document.createElement('span');
  i.className = 'tb-icon';
  if (icon) window.CLICONS.render(i, icon);
  else i.textContent = '•';
  b.appendChild(i);
  const l = document.createElement('span');
  l.className = 'tb-label';
  l.textContent = name;
  b.appendChild(l);
  return b;
}

function applyLook(payload) {
  const mode = payload.mode === 'compact' ? 'compact' : 'wide';
  const size = ['s', 'm', 'l'].includes(payload.iconSize) ? payload.iconSize : 'm';
  const op = Math.min(100, Math.max(40, Number(payload.opacity) || 96));
  bar.classList.toggle('compact', mode === 'compact');
  bar.classList.remove('sz-s', 'sz-m', 'sz-l');
  if (mode === 'compact') bar.classList.add('sz-' + size);
  bar.style.background = 'rgba(24, 26, 32, ' + (op / 100).toFixed(2) + ')';
}

function runAction(id, isWriting, extId) {
  if (running) return;
  running = true;
  const p = extId
    ? invoke('run_extension_action', { extId, actionId: id })
    : invoke('run_action', { id, writing: isWriting });
  p.catch((err) => {
    running = false;
    invoke('show_toast', { text: String(err) }).catch(() => {});
  });
}

function show(baseHeight) {
  // Measure synchronously: animation frames may not run in a hidden WebView.
  const r = wrap.getBoundingClientRect();
  const seq = ++revision;
  const args = { width: Math.ceil(r.width), height: Math.ceil(r.height) };
  if (baseHeight !== undefined) args.baseHeight = baseHeight;
  return invoke('toolbar_show', args).then((above) => {
    if (seq === revision) bar.classList.toggle('above', !!above);
    dlog('toolbar_show ok');
  }).catch((e) => dlog('toolbar_show err ' + e));
}

function render(payload) {
  if (!payload || !Array.isArray(payload.actions)) return;
  running = false;
  actions.replaceChildren();
  writing.replaceChildren();
  writing.hidden = true;
  bar.classList.remove('above');
  applyLook(payload);
  wrap.style.width = '';
  wrap.style.maxWidth = payload.maxWidth > 0 ? payload.maxWidth + 'px' : '';

  const limit = Number(payload.maxActions) > 0 ? Math.floor(Number(payload.maxActions)) : 0;
  // maxActions 只限制内置/普通动作，不挤掉扩展按钮（与原 AI 写作行为一致）。
  let builtinCount = 0;
  const visible = [];
  for (const a of payload.actions) {
    if (!a.extId) {
      if (limit > 0 && builtinCount >= limit) continue;
      builtinCount++;
    }
    visible.push(a);
  }
  const compact = payload.mode === 'compact';
  const groups = [];
  let openGroup = null;

  for (const a of visible) {
    const subs = Array.isArray(a.submenu) ? a.submenu : [];
    if (subs.length) {
      const label = a.name + (compact ? '' : ' ▾');
      const toggle = button(compact ? a.name : label, a.icon || 'svg:sparkles');
      toggle.setAttribute('aria-expanded', 'false');
      actions.appendChild(toggle);
      groups.push({ a, toggle, subs });
    } else {
      const b = button(a.name, a.icon || '•');
      b.onclick = () => runAction(a.id, false, a.extId);
      actions.appendChild(b);
    }
  }

  if (groups.length) {
    const collapsed = wrap.getBoundingClientRect();
    wrap.style.width = Math.ceil(collapsed.width) + 'px';
    const closeAll = () => {
      openGroup = null;
      writing.hidden = true;
      writing.replaceChildren();
      for (const g of groups) {
        g.toggle.setAttribute('aria-expanded', 'false');
        g.toggle.lastChild.textContent = g.a.name + (compact ? '' : ' ▾');
        g.toggle.title = g.a.name;
      }
    };
    for (const g of groups) {
      g.toggle.onclick = () => {
        if (running) return;
        if (openGroup === g.a.extId + ':' + g.a.id) {
          closeAll();
          show(Math.ceil(collapsed.height));
          return;
        }
        closeAll();
        openGroup = g.a.extId + ':' + g.a.id;
        g.toggle.setAttribute('aria-expanded', 'true');
        g.toggle.lastChild.textContent = g.a.name + (compact ? '' : ' ▴');
        g.toggle.title = '收起 ' + g.a.name;
        for (const s of g.subs) {
          const b = button(s.name, s.icon || '');
          b.onclick = () => runAction(s.id, false, s.extId || g.a.extId);
          writing.appendChild(b);
        }
        writing.hidden = false;
        show(Math.ceil(collapsed.height));
      };
    }
  }
  show();
}

let receivedSelection = false;
listen('selection', (e) => {
  receivedSelection = true;
  render(e.payload);
}).then(() => invoke('toolbar_take')).then((payload) => {
  if (!receivedSelection) render(payload);
}).catch((e) => dlog('toolbar init err ' + e));
