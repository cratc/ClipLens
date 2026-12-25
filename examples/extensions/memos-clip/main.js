// ClipLens 扩展：存到 Memos
// 以后想改排版格式（比如加日期、来源软件名），直接改下面 buildContent 这一处即可，
// 保存后约 2 秒自动热生效，无需重启。

function buildContent(text, options, input) {
  var tag = String(options.tag || '').replace(/#/g, '').replace(/\s+/g, '');
  var head = tag ? '#' + tag + ' ' : '';
  return head + String(text).trim();
}

function readErr(res) {
  var body = res.text();
  var msg = body;
  try {
    var j = JSON.parse(body);
    if (j && (j.message || j.error)) msg = j.message || j.error;
  } catch (e) {}
  if (!msg) msg = '无响应正文';
  return 'HTTP ' + res.status + '：' + String(msg).slice(0, 200);
}

function sendMemo(base, path, token, payload) {
  return cliplens.fetch(base + path, {
    method: 'POST',
    headers: { 'Authorization': 'Bearer ' + token },
    json: payload,
    timeout: 10000
  });
}

register('saveMemo', function (input, options, cliplens) {
  var base = String(options.url || '').trim().replace(/\/+$/, '');
  var token = String(options.token || '').trim();

  if (!base || !/^https?:\/\//i.test(base)) {
    cliplens.showFailure('请先在「设置 → 扩展 → 存到 Memos → 参数设置」填写 Memos 地址（http:// 或 https:// 开头）');
    return null;
  }
  if (!token) {
    cliplens.showFailure('请先填写 Memos Access Token（令牌留空保存=不修改，记得填完点保存）');
    return null;
  }

  var text = String(input.text || '').trim();
  if (!text) {
    cliplens.showFailure('没有可保存的文本');
    return null;
  }

  var payload = {
    content: buildContent(text, options, input),
    visibility: options.visibility || 'PRIVATE'
  };

  // 优先使用新版 Memos v1 API；若站点返回 404/405（老版本 Memos），自动回退旧版 /api/memo。
  var res = sendMemo(base, '/api/v1/memos', token, payload);
  if (res.status === 404 || res.status === 405) {
    res = sendMemo(base, '/api/memo', token, payload);
  }

  if (res.status >= 200 && res.status < 300) {
    cliplens.toast('已存入 Memos ✓');
    return null;
  }

  if (res.status === 401 || res.status === 403) {
    cliplens.showFailure('Memos 鉴权失败，请检查 Token 是否正确：' + readErr(res));
  } else {
    cliplens.showFailure('存入 Memos 失败：' + readErr(res));
  }
  return null;
});
