// SPDX-License-Identifier: MIT
// Start offline without the optional --import-drive shortcut.
const waitingNetwork = testViewport[0] === 500;
const locked = testViewport[0] === 480;
const retry = locked || waitingNetwork;
let recovered = false;
const saved = testViewport[0] !== 760;
const resuming = testViewport[0] === 810;
const indexed = testViewport[0] === 800 || resuming;
let restoring = resuming ? 2 : 0;
const invoked = [];
const original = window.__TAURI_INTERNALS__.invoke;
window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
  const action = args.action;
  invoked.push(action);
  if (action === 'list') {
    expect(!restoring, 'listed before session validation');
    if (saved && !indexed && !recovered) throw Error('missing offline index');
    return { entries: [] };
  }
  if (action === 'retry_restore') {
    recovered = true;
    return {};
  }
  if (action === 'state')
    return {
      ...(await original(cmd, args)),
      demo: false,
      remembered: resuming || retry,
      restoreIssue: recovered || !retry ? null : locked ? 'keyring' : 'network',
      loginNotice: recovered || !retry ? null : locked ? '无法使用系统密钥环' : '等待网络连接',
      retryIn: !recovered && waitingNetwork ? 5 : null,
      restoring: restoring > 0 && restoring-- > 0,
      online: recovered || (resuming && !restoring),
      hasSaved: saved,
      needsConnection: !indexed,
      importDrive: false,
      last: { host: saved ? 'example.invalid' : '', port: 6690, username: saved ? 'example' : '' },
      spaces: saved ? [spaces[0]] : [],
    };
  if (action === 'cancel_login') return {};
  return original(cmd, args);
};
async function verifyStartup() {
  for (let i = 0; i < 80 && !$('.setup-input input') && !$('.shell'); i++) await frame();
  await frame();
  if (retry) {
    expect($('.shell') && !$('.onboarding') && !$('.toast'), 'do not force a password on temporary failure');
    const btn = $('.reconnect button');
    expect(btn && !btn.disabled && !invoked.includes('list'), 'no retry or read before resume');
    if (locked) btn.click();
    else recovered = true;
    for (let i = 0; i < 80 && ($('.reconnect') || !invoked.includes('list')); i++) await frame();
    expect(!$('.reconnect') && !$('.onboarding') && !$('.toast'), 'restore UI did not settle');
    expect(invoked.filter(a => a === 'list').length === 1, 'expected exactly one read after restore');
    expect(invoked.includes('retry_restore') === locked, 'manual retry only');
    document.title = 'OK reconnect ' + (locked ? 'keyring' : 'network');
    return;
  }
  if (resuming) expect(!restoring && invoked.filter(a => a === 'list').length === 1, 'resume should list once');
  if (indexed) {
    expect($('.shell') && !$('.onboarding'), 'a valid empty offline root should stay browsable');
  } else {
    const host = $('.setup-input input');
    expect(host && host.value === (saved ? 'example.invalid' : ''), 'wrong connection page');
    expect(!$('.setup-error') && !$('.toast'), 'unexpected startup error');
    if (saved) {
      $('.setup-out').click();
      await frame();
      expect($('.shell') && !$('.onboarding'), 'cannot dismiss saved connection');
    } else expect(!$('.setup-out'), 'fresh profile should not link to an empty library');
  }
  expect(invoked.every((a) => ['list', 'state', 'cancel_login', 'folder_changes'].includes(a)), 'unexpected IPC ' + invoked);
  document.title = 'OK offline startup ' + (indexed ? 'indexed' : saved ? 'cleared cache' : 'first run');
}
verifyStartup().catch((e) => { document.title = 'ERROR ' + e.message; });
