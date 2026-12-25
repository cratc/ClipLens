/* ClipLens 本地离线朗读宿主脚本：仅在隐藏的常驻 speech 窗口运行。
 * 不联网、不调 API/模型，直接使用 WebView2 speechSynthesis（底层 Windows SAPI 语音）。 */
(function () {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  let playToken = 0;

  function reportEnd() {
    invoke('speech_state', { speaking: false }).catch(() => {});
  }

  function getVoicesAsync() {
    const once = () => new Promise((resolve) => {
      let vs = [];
      try { vs = window.speechSynthesis.getVoices() || []; } catch (e) {}
      if (vs.length) return resolve(vs);
      let done = false;
      const finish = () => {
        if (done) return;
        done = true;
        try { resolve(window.speechSynthesis.getVoices() || []); } catch (e) { resolve([]); }
      };
      window.speechSynthesis.addEventListener('voiceschanged', finish, { once: true });
      setTimeout(finish, 700);
    });
    return once().then(async (vs) => {
      if (vs && vs.length) return vs;
      await new Promise((r) => setTimeout(r, 500));
      try { return window.speechSynthesis.getVoices() || []; } catch (e) { return []; }
    });
  }

  function normLang(v) {
    return String((v && v.lang) || '').replace('_', '-').toLowerCase();
  }

  function pickVoice(hasZh, voices) {
    if (!voices || !voices.length) return null;
    if (hasZh) {
      const zhCn = voices.filter((v) => normLang(v).startsWith('zh-cn'));
      const huihui = zhCn.find((v) => /huihui/i.test(v.name || ''));
      if (huihui) return huihui;
      if (zhCn.length) return zhCn[0];
      return voices.find((v) => normLang(v).startsWith('zh')) || null;
    }
    const enUs = voices.filter((v) => normLang(v) === 'en-us');
    const zira = enUs.find((v) => /zira/i.test(v.name || ''));
    if (zira) return zira;
    if (enUs.length) return enUs[0];
    return voices.find((v) => normLang(v).startsWith('en')) || null;
  }

  async function playText(rawText) {
    const synth = window.speechSynthesis;
    const text = String(rawText || '').trim();
    // 新朗读前先停掉上一段
    synth.cancel();
    const token = ++playToken;
    if (!text) { reportEnd(); return; }

    const hasZh = /[\u3400-\u4dbf\u4e00-\u9fff]/.test(text);
    const voices = await getVoicesAsync();
    // 给系统语音引擎留出 cancel 释放时间，避免连续切换偶发吞句
    await new Promise((r) => setTimeout(r, 60));
    if (token !== playToken) return;

    const u = new SpeechSynthesisUtterance(text.slice(0, 3000));
    u.rate = 0.95;
    u.lang = hasZh ? 'zh-CN' : 'en-US';
    const v = pickVoice(hasZh, voices);
    if (v) u.voice = v;

    window.__lastUtterance = {
      text: u.text,
      lang: u.lang,
      voiceName: u.voice ? u.voice.name : '',
      voiceLang: u.voice ? u.voice.lang : '',
      rate: u.rate,
      voiceCount: voices ? voices.length : 0,
    };

    let finished = false;
    const done = () => {
      if (finished) return;
      finished = true;
      if (token === playToken) reportEnd();
    };
    u.onend = done;
    u.onerror = done;

    try {
      synth.speak(u);
    } catch (e) {
      reportEnd();
    }
  }

  function stopSpeech() {
    playToken++;
    try { window.speechSynthesis.cancel(); } catch (e) {}
    reportEnd();
  }

  Promise.all([
    listen('speak-start', (e) => { playText(e.payload && e.payload.text); }),
    listen('speak-stop', () => { stopSpeech(); }),
  ]).then(() => invoke('speech_ready'))
    .then((pendingText) => { if (pendingText) playText(pendingText); })
    .catch(() => {});
})();
