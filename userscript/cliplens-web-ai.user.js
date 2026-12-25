// ==UserScript==
// @name         ClipLens 网页 AI 一键提问（豆包）
// @namespace    cliplens.local
// @version      1.0.2
// @description  配合 ClipLens「网页链接模板」动作使用：仅在 URL 带 cliplens_q 参数时，把内容填入豆包输入框并按需发送。正常访问豆包不触发。
// @author       ClipLens
// @match        https://www.doubao.com/*
// @grant        none
// @run-at       document-idle
// ==/UserScript==

(function () {
  'use strict';

  const PARAM = 'cliplens_q';
  const SEND_PARAM = 'send';

  function sleep(ms) {
    return new Promise((r) => setTimeout(r, ms));
  }

  function getParams() {
    try {
      return new URLSearchParams(window.location.search);
    } catch (e) {
      return null;
    }
  }

  const params = getParams();
  if (!params || !params.has(PARAM)) return;
  const text = params.get(PARAM) || '';
  if (!text.trim()) return;
  const autoSend = params.get(SEND_PARAM) !== '0';

  // 若不在 /chat 页面（如落在首页 /），带参数跳到新对话页，确保是新对话。
  if (!/^\/chat(\/|$)/.test(window.location.pathname)) {
    const u = new URL(window.location.href);
    u.pathname = '/chat/';
    window.location.replace(u.toString());
    return;
  }

  // 立刻把专用参数从地址栏抹掉，避免刷新页面重复发送。
  try {
    const u = new URL(window.location.href);
    u.searchParams.delete(PARAM);
    u.searchParams.delete(SEND_PARAM);
    window.history.replaceState(window.history.state, '', u.pathname + u.search + u.hash);
  } catch (e) {}

  function visible(el, minW = 8) {
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    return r.width >= minW && r.height >= 8;
  }

  const EDITOR_SELECTORS = [
    '[data-testid="chat_input_input"] [contenteditable="true"]',
    '[data-testid="chat_input_input"][contenteditable="true"]',
    '[data-testid="chat_input"] [contenteditable="true"]',
    'div.tiptap.ProseMirror[contenteditable="true"]',
    '.ProseMirror[contenteditable="true"]',
    '[contenteditable="true"]',
    'textarea',
  ];

  function findEditor() {
    for (const sel of EDITOR_SELECTORS) {
      const list = document.querySelectorAll(sel);
      for (const el of list) {
        if (visible(el, 20) && !el.disabled && el.readOnly !== true) return el;
      }
    }
    return null;
  }

  const SEND_SELECTORS = [
    'button[aria-label="发送"]',
    '#flow-end-msg-send',
    'button[data-testid="chat_input_send_button"]',
    '[data-testid="chat_input"] button[data-testid*="send"]',
  ];

  function findSendButton() {
    for (const sel of SEND_SELECTORS) {
      const list = document.querySelectorAll(sel);
      for (const b of list) {
        const label = b.getAttribute('aria-label') || '';
        if (label.includes('语音') || label.includes('停止')) continue;
        if (!visible(b)) continue;
        if (b.disabled || b.getAttribute('aria-disabled') === 'true') continue;
        return b;
      }
    }
    return null;
  }

  function currentText(ed) {
    if (!ed) return '';
    if (typeof ed.value === 'string') return ed.value;
    return ed.innerText || ed.textContent || '';
  }

  function probeOf(s) {
    return s.replace(/\s+/g, '').slice(0, 10);
  }

  function hasText(content, probe) {
    return content.replace(/\s+/g, '').includes(probe);
  }

  function fillOnce(ed, content) {
    ed.focus();
    if (typeof ed.value === 'string') {
      // 原生 input/textarea：用原型 setter 触发 React 受控更新。
      try {
        const proto = Object.getPrototypeOf(ed);
        const desc = Object.getOwnPropertyDescriptor(proto, 'value');
        if (desc && desc.set) desc.set.call(ed, content);
        else ed.value = content;
      } catch (e) {
        ed.value = content;
      }
      ed.dispatchEvent(new Event('input', { bubbles: true }));
      ed.dispatchEvent(new Event('change', { bubbles: true }));
      return;
    }
    // contenteditable（TipTap / ProseMirror）：先清空原内容再 insertText，能进入编辑器状态。
    try {
      const range = document.createRange();
      range.selectNodeContents(ed);
      const sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(range);
      document.execCommand('delete', false);
      document.execCommand('insertText', false, content);
    } catch (e) {}
    if (!hasText(currentText(ed), probeOf(content))) {
      try {
        ed.textContent = content;
        ed.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: content }));
      } catch (e) {}
    }
  }

  function pressEnter(ed) {
    const opts = { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true, view: window };
    ed.dispatchEvent(new KeyboardEvent('keydown', opts));
    ed.dispatchEvent(new KeyboardEvent('keyup', opts));
  }

  function copyFallback(content) {
    try {
      const ta = document.createElement('textarea');
      ta.value = content;
      ta.style.position = 'fixed';
      ta.style.left = '-9999px';
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      ta.remove();
      return true;
    } catch (e) {
      return false;
    }
  }

  function showNotice(msg, duration = 12000) {
    let box = document.getElementById('cliplens-userscript-notice');
    if (!box) {
      box = document.createElement('div');
      box.id = 'cliplens-userscript-notice';
      box.style.cssText =
        'position:fixed;top:16px;left:50%;transform:translateX(-50%);z-index:2147483647;' +
        'background:#1f2430;color:#fff;padding:10px 16px;border-radius:10px;font-size:13px;' +
        'box-shadow:0 6px 24px rgba(0,0,0,.25);max-width:80vw;line-height:1.5;';
      document.body.appendChild(box);
    }
    box.textContent = msg;
    clearTimeout(box.__timer);
    box.__timer = setTimeout(() => {
      if (box && box.isConnected) box.remove();
    }, duration);
  }

  // 反复确认文字在「当前活着的输入框」里稳定存在（抗页面加载完成后重建/清空输入框）。
  async function fillStable() {
    const probe = probeOf(text);
    // 第一轮先等输入框出来（最多 40 秒）。
    let ed = null;
    for (let i = 0; i < 100; i++) {
      ed = findEditor();
      if (ed) break;
      await sleep(400);
    }
    if (!ed) return null;

    // 再多给页面一点初始化时间，期间持续确保文字填在里面。
    for (let round = 0; round < 8; round++) {
      const cur = findEditor();
      if (cur && hasText(currentText(cur), probe)) {
        // 再观察 900ms，确认没有被框架清掉；若被清掉下一轮重新填。
        await sleep(900);
        const after = findEditor();
        if (after && hasText(currentText(after), probe)) {
          return after;
        }
      }
      const target = findEditor();
      if (target) fillOnce(target, text);
      await sleep(600);
    }
    const fin = findEditor();
    return fin && hasText(currentText(fin), probe) ? fin : null;
  }

  async function triggerSend(ed) {
    // 输入内容后发送按钮才渲染，最多等 4 秒。
    for (let i = 0; i < 16; i++) {
      const btn = findSendButton();
      if (btn) {
        btn.click();
        return true;
      }
      await sleep(250);
    }
    pressEnter(ed);
    return true;
  }

  function isSent(ed, pathBefore) {
    // 输入框被替换/销毁，或已跳转到具体会话页，或输入框文字已清空，视为已发出。
    if (ed && !ed.isConnected) return true;
    if (window.location.pathname !== pathBefore && /^\/chat\/.+/.test(window.location.pathname)) return true;
    const cur = findEditor() || ed;
    return !probeOf(text) || !hasText(currentText(cur), probeOf(text));
  }

  async function main() {
    showNotice('ClipLens：脚本已启动，正在填入豆包…', 5000);

    // 若落在已有对话（/chat/xxxx）里，点「新对话」开新会话。
    if (/^\/chat\/.+/.test(window.location.pathname)) {
      const newChatBtn = document.querySelector('[data-testid="create_conversation_button"]');
      if (newChatBtn) newChatBtn.click();
    }

    const ed = await fillStable();
    if (!ed) {
      copyFallback(text);
      showNotice('ClipLens：填入未成功或被页面清空，内容已复制到剪贴板，请手动 Ctrl+V。');
      return;
    }

    if (!autoSend) {
      showNotice('ClipLens：已填入输入框（按设定不自动发送），请确认后手动发送。', 4000);
      return;
    }

    showNotice('ClipLens：已填入，正在发送…', 4000);
    const pathBefore = window.location.pathname;
    await triggerSend(ed);

    // 最多等 6 秒确认发送结果；没发出去再补一次点击/回车。
    for (let i = 0; i < 6; i++) {
      await sleep(1000);
      if (isSent(ed, pathBefore)) {
        showNotice('ClipLens：已发送 ✓', 2500);
        return;
      }
    }
    const btn = findSendButton();
    if (btn) btn.click();
    else {
      const cur = findEditor();
      if (cur) pressEnter(cur);
    }
    await sleep(2000);
    if (isSent(ed, pathBefore)) {
      showNotice('ClipLens：已发送 ✓', 2500);
    } else {
      showNotice('ClipLens：文字已填入输入框，但未能自动发出，请手动点击发送或按回车。');
    }
  }

  main().catch((err) => {
    console.warn('[ClipLens] userscript error', err);
    showNotice('ClipLens 脚本执行异常：' + String(err && err.message ? err.message : err));
  });
})();
