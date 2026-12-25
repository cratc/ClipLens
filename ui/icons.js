/* ClipLens 内置单色图标集（线性风格，24x24，currentColor 描边）。
 * 配置中图标以 "svg:<name>" 存储；不是该格式的值（如旧配置里的 emoji）按原文本渲染。 */
(function () {
  const ICONS = {
    copy: ['复制', '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/>'],
    clipboard: ['剪贴板', '<path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/><rect x="8" y="2" width="8" height="4" rx="1"/>'],
    translate: ['翻译', '<path d="M3 5h8M7 3v2M4.2 5c.5 3 2.1 5.6 4.8 7.2"/><path d="M10.5 5c-.6 2.6-2.4 5-5.1 6.7"/><path d="M12.5 20l3.8-9 3.8 9M13.8 17h5"/>'],
    globe: ['地球', '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a13.5 13.5 0 0 1 0 18a13.5 13.5 0 0 1 0-18z"/>'],
    sparkles: ['魔法 / AI', '<path d="M11 3l1.7 4.3L17 9l-4.3 1.7L11 15l-1.7-4.3L5 9l4.3-1.7z"/><path d="M18.5 14l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z"/>'],
    lightbulb: ['灯泡', '<path d="M9 18h6M10 22h4"/><path d="M12 2a7 7 0 0 0-4 12.7c.6.5 1 1.2 1 2V17h6v-.3c0-.8.4-1.5 1-2A7 7 0 0 0 12 2z"/>'],
    message: ['对话', '<path d="M21 11.5a8.4 8.4 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.4 8.4 0 0 1-3.8-.9L3 21l1.9-5.7a8.4 8.4 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.4 8.4 0 0 1 3.8-.9h.5a8.5 8.5 0 0 1 8 8z"/>'],
    zap: ['闪电', '<path d="M13 2L4 14h7l-1 8 9-12h-7z"/>'],
    hash: ['井号 / 字数', '<path d="M4 9h16M4 15h16M10 3L8 21M16 3l-2 18"/>'],
    link: ['链接', '<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>'],
    paperclip: ['回形针 / 追加', '<path d="M21.4 11l-9.2 9.2a6 6 0 0 1-8.5-8.5l9.2-9.2a4 4 0 0 1 5.7 5.7l-9.2 9.2a2 2 0 0 1-2.8-2.8l8.5-8.5"/>'],
    search: ['搜索', '<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>'],
    scissors: ['剪刀', '<circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M20 4L8.1 15.9M14.5 14.5L20 20M8.1 8.1L12 12"/>'],
    file: ['文档', '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6M16 13H8M16 17H8"/>'],
    edit: ['编辑 / 润色', '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>'],
    trash: ['删除', '<path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>'],
    star: ['星标', '<path d="M12 2l3.1 6.3 6.9 1-5 4.9 1.2 6.8L12 17.8 5.8 21 7 14.2 2 9.3l6.9-1z"/>'],
    heart: ['喜欢', '<path d="M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.7l-1-1.1a5.5 5.5 0 0 0-7.8 7.8l1 1L12 21.2l7.8-7.8 1-1a5.5 5.5 0 0 0 0-7.8z"/>'],
    bookmark: ['收藏', '<path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/>'],
    send: ['发送', '<path d="M22 2L11 13"/><path d="M22 2l-7 20-4-9-9-4z"/>'],
    download: ['下载', '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3"/>'],
    upload: ['上传', '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M17 8l-5-5-5 5M12 3v12"/>'],
    image: ['图片', '<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="M21 15l-5-5L5 21"/>'],
    calendar: ['日历', '<rect x="3" y="4" width="18" height="18" rx="2"/><path d="M16 2v4M8 2v4M3 10h18"/>'],
    clock: ['时钟', '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>'],
    check: ['对勾 / 纠错', '<path d="M20 6L9 17l-5-5"/>'],
    close: ['关闭 / 清除', '<path d="M18 6L6 18M6 6l12 12"/>'],
    info: ['信息', '<circle cx="12" cy="12" r="9"/><path d="M12 16v-4M12 8h.01"/>'],
    help: ['帮助', '<circle cx="12" cy="12" r="9"/><path d="M9.1 9a3 3 0 0 1 5.8 1c0 2-3 3-3 3M12 17h.01"/>'],
    sliders: ['调节', '<path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6"/>'],
    terminal: ['终端', '<path d="M4 17l6-6-6-6M12 19h8"/>'],
    code: ['代码', '<path d="M16 18l6-6-6-6M8 6l-6 6 6 6"/>'],
    mail: ['邮件', '<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M22 6l-10 7L2 6"/>'],
    bell: ['通知', '<path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9M13.7 21a2 2 0 0 1-3.4 0"/>'],
    user: ['用户', '<path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>'],
    folder: ['文件夹', '<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/>'],
    maximize: ['展开 / 扩写', '<path d="M8 3H5a2 2 0 0 0-2 2v3M21 8V5a2 2 0 0 0-2-2h-3M16 21h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"/>'],
    list: ['列表', '<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>'],
    book: ['书籍', '<path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z"/><path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z"/>'],
    mic: ['麦克风', '<rect x="9" y="2" width="6" height="12" rx="3"/><path d="M19 10v2a7 7 0 0 1-14 0v-2M12 19v3M8 22h8"/>'],
    play: ['播放', '<path d="M5 3l14 9-14 9z"/>'],
    volume: ['朗读', '<path d="M11 5L6 9H2v6h4l5 4V5z"/><path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/>'],
    'volume-stop': ['停止朗读', '<path d="M11 5L6 9H2v6h4l5 4V5z"/><path d="M22 9l-6 6M16 9l6 6"/>'],
    note: ['备忘便签', '<path d="M15.5 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V8.5z"/><path d="M15 3v6h6M8 13h8M8 17h5"/>'],
    refresh: ['刷新 / 重试', '<path d="M23 4v6h-6M1 20v-6h6"/><path d="M3.5 9a9 9 0 0 1 14.9-3.4L23 10M1 14l4.6 4.4A9 9 0 0 0 20.5 15"/>'],
    external: ['外部打开', '<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6M15 3h6v6M10 14L21 3"/>'],
    filter: ['筛选 / 精简', '<path d="M22 3H2l8 9.5V19l4 2v-8.5z"/>'],
    tag: ['标签', '<path d="M20.6 13.4l-7.2 7.2a2 2 0 0 1-2.8 0L2 12V2h10l8.6 8.6a2 2 0 0 1 0 2.8z"/><path d="M7 7h.01"/>'],
    share: ['分享', '<circle cx="18" cy="5" r="3"/><circle cx="6" cy="12" r="3"/><circle cx="18" cy="19" r="3"/><path d="M8.6 13.5l6.8 4M15.4 6.5l-6.8 4"/>'],
    layers: ['图层', '<path d="M12 2L2 7l10 5 10-5zM2 17l10 5 10-5M2 12l10 5 10-5"/>'],
    lock: ['锁', '<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>'],
    sun: ['亮色', '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/>'],
    moon: ['暗色', '<path d="M21 12.8A9 9 0 1 1 11.2 3 7 7 0 0 0 21 12.8z"/>'],
    eye: ['查看', '<path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/>'],
    align: ['段落 / 总结', '<path d="M17 10H3M21 6H3M21 14H3M17 18H3"/>'],
    repeat: ['替换', '<path d="M17 1l4 4-4 4"/><path d="M3 11V9a4 4 0 0 1 4-4h14"/><path d="M7 23l-4-4 4-4"/><path d="M21 13v2a4 4 0 0 1-4 4H3"/>'],
    cloud: ['云端', '<path d="M18 10h-1.3A8 8 0 1 0 9 20h9a5 5 0 0 0 0-10z"/>'],
    database: ['数据库', '<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M21 12c0 1.7-4 3-9 3s-9-1.3-9-3"/><path d="M3 5v14c0 1.7 4 3 9 3s9-1.3 9-3V5"/>'],
  };

  const NAMES = Object.keys(ICONS);

  function esc(s) {
    return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }

  function nameOf(value) {
    if (typeof value !== 'string') return null;
    const v = value.trim();
    if (!v.startsWith('svg:')) return null;
    const name = v.slice(4);
    return Object.prototype.hasOwnProperty.call(ICONS, name) ? name : null;
  }

  function svg(name, cls) {
    const body = ICONS[name] ? ICONS[name][1] : ICONS.copy[1];
    return '<svg class="ic' + (cls ? ' ' + cls : '') + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + body + '</svg>';
  }

  /** 渲染图标到容器：内置图标走 SVG；data:image/... 内嵌位图/矢量走 <img>（如网站 favicon）；其余按纯文本显示。 */
  function render(el, value, cls) {
    const raw = typeof value === 'string' ? value.trim() : '';
    const isImg = raw.startsWith('data:image/');
    const name = isImg ? null : nameOf(value);
    if (isImg) {
      el.innerHTML = '';
      const im = document.createElement('img');
      im.src = raw;
      im.alt = '';
      im.className = ('ic-img' + (cls ? ' ' + cls : ''));
      im.style.width = '16px';
      im.style.height = '16px';
      im.style.objectFit = 'contain';
      im.style.display = 'block';
      im.style.borderRadius = '2px';
      el.appendChild(im);
    } else if (name) {
      el.innerHTML = svg(name, cls);
    } else {
      el.textContent = raw || '•';
    }
    el.classList.toggle('is-svg', !!name);
    el.classList.toggle('is-img', isImg);
    el.classList.toggle('is-text', !name && !isImg);
  }

  window.CLICONS = { names: NAMES, label: (n) => (ICONS[n] ? ICONS[n][0] : n), svg, render, nameOf, esc };
})();
