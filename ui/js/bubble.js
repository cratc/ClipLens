const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const bubble = document.getElementById('bubble');
const head = document.getElementById('head');
const titleEl = document.getElementById('title');
const textEl = document.getElementById('text');
const pinBtn = document.getElementById('pin');
const closeBtn = document.getElementById('close');
const copyBtn = document.getElementById('copy');

let hideTimer = 0;
let pinned = false;
let curText = '';

function hide() {
  if (hideTimer) {
    clearTimeout(hideTimer);
    hideTimer = 0;
  }
  invoke('bubble_hide').catch(() => {});
}

function applyPin(state) {
  pinned = state;
  pinBtn.classList.toggle('on', pinned);
  pinBtn.textContent = pinned ? '📌 已钉住' : '📌 钉住';
  invoke('bubble_pin', { pinned }).catch(() => {});
}

function render(p) {
  if (!p || typeof p.text !== 'string') return;
  if (hideTimer) {
    clearTimeout(hideTimer);
    hideTimer = 0;
  }
  applyPin(false);

  curText = p.text;
  titleEl.textContent = p.title || '';
  textEl.textContent = p.text;
  const op = Math.min(100, Math.max(40, Number(p.opacity) || 97));
  bubble.style.background = 'rgba(24, 26, 32, ' + (op / 100).toFixed(2) + ')';

  const isToast = !!p.toast;
  // Compact toast: hide header when there is no title and nothing to pin.
  head.style.display = !p.title && !p.pinnable && isToast ? 'none' : 'flex';
  pinBtn.style.display = p.pinnable === false ? 'none' : '';
  copyBtn.style.display = isToast || !p.text.trim() ? 'none' : '';

  // Reset scroll to top for new content, then measure natural size synchronously
  // (requestAnimationFrame may be throttled while the bubble WebView is hidden).
  // Temporarily give body the max width so shrink-to-fit is not trapped by the previous window size.
  textEl.scrollTop = 0;
  document.body.style.width = '408px';
  const r = bubble.getBoundingClientRect();
  const w = Math.max(120, Math.ceil(r.width) + 12);
  const h = Math.max(36, Math.ceil(r.height) + 12);
  invoke('bubble_show', { width: w, height: h })
    .then(() => {
      document.body.style.width = w + 'px';
    })
    .catch(() => {
      document.body.style.width = '';
    });

  if (isToast) {
    hideTimer = setTimeout(() => {
      hideTimer = 0;
      hide();
    }, 2600);
  }
}

pinBtn.onclick = () => applyPin(!pinned);
closeBtn.onclick = hide;
copyBtn.onclick = () => {
  invoke('copy_text', { text: curText })
    .then(() => {
      copyBtn.textContent = '已复制 ✓';
      setTimeout(() => (copyBtn.textContent = '复制'), 1200);
    })
    .catch(() => {});
};

listen('bubble-data', (e) => render(e.payload));

// Pull any payload pushed before this page finished loading.
invoke('bubble_ready')
  .then((p) => {
    if (p) render(p);
  })
  .catch(() => {});
