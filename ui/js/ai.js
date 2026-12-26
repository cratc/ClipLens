const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const win = window.__TAURI__.window.getCurrentWindow();
const label = win.label;
const msgs = document.getElementById('msgs');
const input = document.getElementById('input');
const sendBtn = document.getElementById('sendBtn');
const modelSelect = document.getElementById('modelSelect');
const pinBtn = document.getElementById('pinBtn');

let turns = [];
let useSystem = false;
let context = '';
let streaming = false;
let pinned = true;
let raf = 0;

function scrollBottom(force) {
  const near = msgs.scrollHeight - msgs.scrollTop - msgs.clientHeight < 80;
  if (force || near) msgs.scrollTop = msgs.scrollHeight;
}

function reasonEl(text, open) {
  const det = document.createElement('details');
  det.className = 'reasoning';
  if (open) det.open = true;
  const s = document.createElement('summary');
  s.textContent = '思考过程';
  const b = document.createElement('div');
  b.className = 'reasoning-body';
  b.textContent = text;
  det.append(s, b);
  return det;
}

function userEl(t, i) {
  const d = document.createElement('div');
  d.className = 'msg-user';
  if (i === 0 && !useSystem) {
    const lb = document.createElement('span');
    lb.className = 'u-label';
    lb.textContent = '划词原文';
    d.appendChild(lb);
  }
  d.appendChild(document.createTextNode(t.display));
  return d;
}

function aiEl(t) {
  const wrap = document.createElement('div');
  wrap.className = 'msg-ai';
  if (t.reasoning) wrap.appendChild(reasonEl(t.reasoning, false));
  const body = document.createElement('div');
  body.className = 'ai-body';
  body.innerHTML = window.md(t.answer) || '<span class="muted">…</span>';
  wrap.appendChild(body);
  const tools = document.createElement('div');
  tools.className = 'ai-tools';
  const copy = document.createElement('button');
  copy.className = 'btn btn-sm';
  copy.textContent = '复制';
  copy.onclick = () => {
    invoke('copy_text', { text: t.answer || '' });
    copy.textContent = '已复制 ✓';
    setTimeout(() => (copy.textContent = '复制'), 1500);
  };
  const replaceBtn = document.createElement('button');
  replaceBtn.className = 'btn btn-sm';
  replaceBtn.textContent = '替换原文';
  replaceBtn.title = '将本条回答直接粘贴替换回原软件中的选中文本';
  replaceBtn.onclick = () => {
    const content = (t.answer || '').trim();
    if (!content) return;
    replaceBtn.disabled = true;
    invoke('ai_replace_selection', { sessionId: label, text: content })
      .then(() => {
        replaceBtn.textContent = '已替换 ✓';
        setTimeout(() => {
          replaceBtn.textContent = '替换原文';
          replaceBtn.disabled = false;
        }, 1500);
      })
      .catch((err) => {
        replaceBtn.disabled = false;
        showError(String(err));
      });
  };
  tools.append(copy, replaceBtn);
  wrap.appendChild(tools);
  return wrap;
}

function renderAll() {
  msgs.innerHTML = '';
  if (useSystem) {
    const d = document.createElement('details');
    d.className = 'msg-context';
    const s = document.createElement('summary');
    s.textContent = '划词上下文（' + context.length + ' 字符）';
    const b = document.createElement('div');
    b.className = 'ctx-body';
    b.textContent = context;
    d.append(s, b);
    msgs.appendChild(d);
    if (!turns.length) {
      const h = document.createElement('div');
      h.className = 'hint';
      h.textContent = '在下方输入问题，开始对话';
      msgs.appendChild(h);
    }
  }
  turns.forEach((t, i) => {
    msgs.appendChild(userEl(t, i));
    msgs.appendChild(aiEl(t));
  });
  scrollBottom(true);
}

function curParts() {
  const all = msgs.querySelectorAll('.msg-ai');
  const wrap = all[all.length - 1];
  if (!wrap) return null;
  return { wrap, body: wrap.querySelector('.ai-body') };
}

function scheduleRender(final) {
  if (raf && !final) return;
  raf = requestAnimationFrame(() => {
    raf = 0;
    const c = curParts();
    if (c && turns.length) {
      c.body.innerHTML = window.md(turns[turns.length - 1].answer) || '<span class="muted">…</span>';
    }
    scrollBottom(false);
  });
}

function updateSendBtn() {
  sendBtn.textContent = streaming ? '停止' : '发送';
  modelSelect.disabled = streaming;
}

function showError(msg) {
  const c = curParts();
  if (!c) return;
  const box = document.createElement('div');
  box.className = 'error-box';
  const span = document.createElement('span');
  span.style.flex = '1';
  span.textContent = msg;
  const retry = document.createElement('button');
  retry.className = 'btn btn-sm';
  retry.textContent = '重试';
  retry.onclick = () => {
    box.remove();
    doRegenerate('', '');
  };
  box.append(span, retry);
  c.wrap.appendChild(box);
  scrollBottom(true);
}

function onEvent(e) {
  const p = e.payload;
  const last = turns[turns.length - 1];
  if (p.t === 'start') {
    streaming = true;
    updateSendBtn();
    const c = curParts();
    if (c) c.wrap.classList.add('streaming');
  } else if (p.t === 'delta') {
    if (last) last.answer += p.d;
    scheduleRender(false);
  } else if (p.t === 'reasoning') {
    if (last) last.reasoning += p.d;
    const c = curParts();
    if (c) {
      let det = c.wrap.querySelector('details.reasoning');
      if (!det) {
        det = reasonEl('', true);
        c.wrap.insertBefore(det, c.body);
      }
      det.open = true;
      det.querySelector('.reasoning-body').textContent = last ? last.reasoning : '';
    }
  } else if (p.t === 'done' || p.t === 'stopped') {
    streaming = false;
    updateSendBtn();
    const c = curParts();
    if (c) {
      c.wrap.classList.remove('streaming');
      if (p.t === 'stopped') {
        const n = document.createElement('div');
        n.className = 'stopped-note';
        n.textContent = '已停止，内容已保留';
        c.wrap.appendChild(n);
      }
    }
    scheduleRender(true);
  } else if (p.t === 'error') {
    streaming = false;
    updateSendBtn();
    const c = curParts();
    if (c) c.wrap.classList.remove('streaming');
    scheduleRender(true);
    showError(p.msg);
  }
  scrollBottom(false);
}

function doSend() {
  if (streaming) {
    invoke('ai_stop', { sessionId: label }).catch(() => {});
    return;
  }
  const text = input.value.trim();
  if (!text) return;
  input.value = '';
  input.style.height = 'auto';
  const t = { display: text, api: text, answer: '', reasoning: '' };
  turns.push(t);
  const hint = msgs.querySelector('.hint');
  if (hint) hint.remove();
  msgs.appendChild(userEl(t, turns.length - 1));
  msgs.appendChild(aiEl(t));
  scrollBottom(true);
  invoke('ai_send', { sessionId: label, text }).catch((err) => showError(String(err)));
}

function doRegenerate(provider, model) {
  if (streaming) return;
  const last = turns[turns.length - 1];
  if (last) {
    last.answer = '';
    last.reasoning = '';
    const all = msgs.querySelectorAll('.msg-ai');
    const wrap = all[all.length - 1];
    if (wrap) wrap.replaceWith(aiEl(last));
  }
  invoke('ai_regenerate', { sessionId: label, provider: provider || '', model: model || '' })
    .catch((err) => showError(String(err)));
}

sendBtn.onclick = doSend;
input.addEventListener('keydown', (e) => {
  if (e.key === 'Enter' && !e.shiftKey) {
    e.preventDefault();
    doSend();
  }
});
input.addEventListener('input', () => {
  input.style.height = 'auto';
  input.style.height = Math.min(input.scrollHeight, 120) + 'px';
});
modelSelect.onchange = () => {
  const [pid, model] = modelSelect.value.split('|');
  doRegenerate(pid, model);
};
pinBtn.onclick = () => {
  pinned = !pinned;
  win.setAlwaysOnTop(pinned);
  pinBtn.classList.toggle('on', pinned);
  pinBtn.textContent = pinned ? '📌 置顶' : '置顶关';
};

listen('ai-event', onEvent)
  .then(() => invoke('ai_get_session', { sessionId: label }))
  .then((s) => {
    document.getElementById('actionName').textContent = s.actionName;
    turns = s.turns;
    useSystem = s.useContextSystem;
    context = s.context;
    streaming = s.streaming;
    modelSelect.innerHTML = '';
    s.providers.forEach((p) => {
      const g = document.createElement('optgroup');
      g.label = p.name;
      p.models.forEach((m) => {
        const o = document.createElement('option');
        o.value = p.id + '|' + m;
        o.textContent = m;
        g.appendChild(o);
      });
      modelSelect.appendChild(g);
    });
    modelSelect.value = s.provider + '|' + s.model;
    renderAll();
    updateSendBtn();
    if (streaming) {
      const c = curParts();
      if (c) c.wrap.classList.add('streaming');
    }
    invoke('ai_ready', { sessionId: label }).catch(() => {});
  })
  .catch((e) => {
    msgs.replaceChildren();
    const h = document.createElement('div');
    h.className = 'hint';
    h.textContent = '会话加载失败：' + String(e);
    msgs.appendChild(h);
  });
