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

function runAction(id, isWriting) {
  if (running) return;
  running = true;
  invoke('run_action', { id, writing: isWriting }).catch((err) => {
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
  const visible = limit > 0 ? payload.actions.slice(0, limit) : payload.actions;
  for (const a of visible) {
    const b = button(a.name, a.icon || '•');
    b.onclick = () => runAction(a.id, false);
    actions.appendChild(b);
  }

  if (payload.writingActions && payload.writingActions.length) {
    const compact = payload.mode === 'compact';
    const toggle = button(compact ? 'AI 写作' : 'AI 写作 ▾', 'svg:sparkles');
    toggle.setAttribute('aria-controls', 'writing');
    toggle.setAttribute('aria-expanded', 'false');
    actions.appendChild(toggle);
    for (const a of payload.writingActions) {
      const b = button(a.name, a.icon || '');
      b.onclick = () => runAction(a.id, true);
      writing.appendChild(b);
    }
    const collapsed = wrap.getBoundingClientRect();
    wrap.style.width = Math.ceil(collapsed.width) + 'px';
    toggle.onclick = () => {
      if (running) return;
      writing.hidden = !writing.hidden;
      const label = toggle.lastChild;
      label.textContent = compact ? 'AI 写作' : (writing.hidden ? 'AI 写作 ▾' : 'AI 写作 ▴');
      toggle.title = writing.hidden ? 'AI 写作' : '收起 AI 写作';
      toggle.setAttribute('aria-expanded', String(!writing.hidden));
      show(Math.ceil(collapsed.height));
    };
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
