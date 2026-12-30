// SPDX-License-Identifier: MIT
// Run in the isolated WebKitGTK harness. No session files are touched.
const originalStartupInvoke = window.__TAURI_INTERNALS__.invoke;
language = testViewport[0] < 500 ? 'en' : 'zh-CN';
const english = language === 'en';
chosen = { folders: [] };
let startup = { backend: 'systemd', enabled: true };
let writesAtLogin = 0;
let rejectNext = false;
let rejectQuery = false;
let releaseChange;
window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
  if (args.action === 'state')
    return {
      ...(await originalStartupInvoke(cmd, args)),
      online: true, background: true, importDrive: false, remembered: true,
    };
  if (args.action === 'autostart') {
    if (!Object.keys(args.kw).length) {
      if (rejectQuery) throw Error('settings unreadable');
      return { ...startup };
    }
    expect(Object.keys(args.kw).length === 1 && typeof args.kw.enabled === 'boolean', 'startup arguments');
    ++writesAtLogin;
    if (rejectNext) throw Error('simulated read-only config');
    if (writesAtLogin === 1) await new Promise(resolve => { releaseChange = resolve; });
    startup = { backend: args.kw.enabled ? 'xdg' : 'off', enabled: args.kw.enabled };
    return { ...startup };
  }
  if (['remember_session','general_settings','unmount','quit_background'].includes(args.action))
    throw Error('unrelated action ' + args.action);
  return originalStartupInvoke(cmd, args);
};
async function testStartupSwitch() {
  const toggle = () => $('.startup-option');
  const checked = () => toggle().getAttribute('aria-checked') === 'true';
  const open = async () => {
    $(english ? 'button[title="Preferences"]' : 'button[title="偏好设置"]').click();
    for (let n = 0; n < 30 && (!toggle() || toggle().disabled); n++) await frame();
    expect(toggle() && !toggle().disabled, 'startup control not ready');
  };
  for (let n = 0; n < 80 && !$('.shell'); n++) await frame();
  await open();
  expect(checked() && !writesAtLogin, 'preference must reflect existing registration');
  expect(toggle().getAttribute('aria-label') === (english ? 'Start at login' : '开机自启动'), 'startup label');
  const dialog = $('.preferences-dialog');
  expect(dialog.scrollWidth <= dialog.clientWidth + 1, 'dialog overflow');
  if (testViewport[1] === 720)
    expect(dialog.scrollHeight <= dialog.clientHeight + 1, 'settings should fit a 720px desktop');
  expect(toggle().querySelector('i').offsetWidth === 35, 'compressed switch');
  toggle().click();
  await frame();
  expect(toggle().disabled && checked(), 'pending changes must not publish optimistic state');
  toggle().click();
  releaseChange();
  await frame();
  expect(writesAtLogin === 1 && !checked(), 'duplicate or stale update');
  $('.dialog .close').click();
  for (let n = 0; n < 30 && $('.dialog'); ++n) await frame();
  expect(!$('.dialog'), 'settings dialog did not close');
  await open();
  await frame();
  expect(!checked(), 'closing without saving lost a successful change');
  rejectNext = true;
  toggle().click();
  await frame();
  expect(!checked() && !toggle().disabled && $('#startup-detail.warn'), 'failed change must re-read the registration and allow retry');
  rejectNext = false;
  toggle().click();
  await frame();
  expect(checked() && !$('#startup-detail.warn') && writesAtLogin === 3, 'retry failed');
  expect($('.startup-option + .notice-option').getAttribute('aria-checked') === 'true', 'changed saved login');
  rejectQuery = true;
  window.dispatchEvent(new Event('focus'));
  await frame();
  expect($('#startup-detail.warn') && !toggle().querySelector('i'), 'unreadable setting showed a stale value');
  rejectQuery = false;
  toggle().click();
  await frame();
  expect(checked() && !$('#startup-detail.warn') && writesAtLogin === 3, 'retrying a read caused a write');
  startup = { backend: 'external' };
  window.dispatchEvent(new Event('focus'));
  await frame();
  expect(toggle().disabled && !toggle().querySelector('i'), 'external override was editable');
  startup = { backend: 'off', enabled: false };
  window.dispatchEvent(new Event('focus'));
  await frame();
  expect(!checked() && !toggle().disabled && writesAtLogin === 3, 'external change missed');
  document.title = 'OK login startup, independent of mounts and sign-in ' + language;
}
testStartupSwitch().catch(e => { document.title = 'ERROR ' + e.message; });
