(function () {
  const { invoke } = window.__TAURI__.core;
  const win = window.__TAURI__.window.getCurrentWindow();

  invoke('memo_take', { label: win.label })
    .then((t) => {
      document.getElementById('text').textContent = t || '';
    })
    .catch(() => {
      document.getElementById('text').textContent = '';
    });

  // 点叉立即关闭销毁（后端不拦截 memo 窗口的 CloseRequested，直接释放 WebView2）
  document.getElementById('close').onclick = (e) => {
    e.preventDefault();
    e.stopPropagation();
    win.close().catch(() => {});
  };
})();
