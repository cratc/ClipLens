(function () {
  const esc = (s) => String(s)
    .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;').replace(/'/g, '&#39;');

  function inline(s) {
    s = s.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g,
      '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>');
    s = s.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
    s = s.replace(/~~([^~]+)~~/g, '<del>$1</del>');
    s = s.replace(/(^|[^*])\*([^*\n]+)\*(?!\*)/g, '$1<em>$2</em>');
    return s;
  }

  window.md = function (src) {
    if (!src) return '';
    const codeBlocks = [];
    let text = String(src).replace(/\r\n?/g, '\n').replace(
      /```([\w+#.-]*)\n?([\s\S]*?)(?:\n```|$)/g,
      (_, lang, code) => {
        const i = codeBlocks.length;
        codeBlocks.push(
          '<div class="code-block"><div class="code-head"><span>' +
          esc(lang || 'code') +
          '</span><button type="button" class="code-copy-btn">复制</button></div><pre><code>' +
          esc(code.replace(/\n$/, '')) + '</code></pre></div>'
        );
        return '\n\u0000CB' + i + '\u0000\n';
      }
    );
    text = esc(text);

    const inlineCodes = [];
    text = text.replace(/`([^`\n]+)`/g, (_, c) => {
      const i = inlineCodes.length;
      inlineCodes.push('<code class="inline-code">' + c + '</code>');
      return '\u0000IC' + i + '\u0000';
    });

    const lines = text.split('\n');
    const out = [];
    let para = [], list = null, quote = [];

    const flushPara = () => {
      if (para.length) {
        out.push('<p>' + para.map(inline).join('<br>') + '</p>');
        para = [];
      }
    };
    const closeList = () => {
      if (list) { out.push('</' + list + '>'); list = null; }
    };
    const flushQuote = () => {
      if (quote.length) {
        out.push('<blockquote>' + quote.map(inline).join('<br>') + '</blockquote>');
        quote = [];
      }
    };
    const flushAll = () => { flushPara(); closeList(); flushQuote(); };

    for (const raw of lines) {
      const line = raw;
      const trimmed = line.trim();
      const cbOnly = trimmed.match(/^\u0000CB(\d+)\u0000$/);
      if (!trimmed) { flushAll(); continue; }
      if (cbOnly) { flushAll(); out.push('\u0000CB' + cbOnly[1] + '\u0000'); continue; }

      const h = line.match(/^(#{1,4})\s+(.*)$/);
      if (h) { flushAll(); const lv = Math.min(4, h[1].length + 1); out.push('<h' + lv + '>' + inline(h[2]) + '</h' + lv + '>'); continue; }

      if (/^\s*(-{3,}|\*{3,})\s*$/.test(line)) { flushAll(); out.push('<hr>'); continue; }

      const ul = line.match(/^\s*[-*]\s+(.*)$/);
      if (ul) {
        flushPara(); flushQuote();
        if (list && list !== 'ul') closeList();
        if (!list) { list = 'ul'; out.push('<ul>'); }
        out.push('<li>' + inline(ul[1]) + '</li>');
        continue;
      }
      const ol = line.match(/^\s*\d+[.)]\s+(.*)$/);
      if (ol) {
        flushPara(); flushQuote();
        if (list && list !== 'ol') closeList();
        if (!list) { list = 'ol'; out.push('<ol>'); }
        out.push('<li>' + inline(ol[1]) + '</li>');
        continue;
      }
      closeList();
      const q = line.match(/^&gt;\s?(.*)$/);
      if (q) { flushPara(); quote.push(q[1]); continue; }

      flushQuote();
      para.push(line);
    }
    flushAll();

    let html = out.join('');
    html = html.replace(/\u0000IC(\d+)\u0000/g, (_, i) => inlineCodes[+i] || '');
    html = html.replace(/\u0000CB(\d+)\u0000/g, (_, i) => codeBlocks[+i] || '');
    return html;
  };

  document.getElementById('msgs').addEventListener('click', (e) => {
    const btn = e.target.closest('.code-copy-btn');
    if (!btn) return;
    const block = btn.closest('.code-block');
    const code = block ? block.querySelector('code') : null;
    if (!code) return;
    window.__TAURI__.core.invoke('copy_text', { text: code.textContent }).then(() => {
      btn.textContent = '已复制 ✓';
      setTimeout(() => (btn.textContent = '复制'), 1500);
    });
  });
})();
