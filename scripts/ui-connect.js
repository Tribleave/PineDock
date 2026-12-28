// SPDX-License-Identifier: MIT
// Exercise the shipped sign-in view with synthetic IPC. No real profiles accessed.
const $ = (selector) => document.querySelector(selector);
const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
function expect(value, label) {
  if (!value) throw Error(label);
}
const record = { host: 'studio.example.org', username: 'example', port: 6690, reference: 'local' };
const spaces = [
  { id: '1', name: 'Home', personal: true, selected: true, writable: true },
  { id: '2', name: 'Studio', writable: true },
  { id: '3', name: 'Archive', writable: false },
];
let chosen,
  checks = 0,
  auths = 0,
  language = 'zh-CN';
window.__TAURI_INTERNALS__ = {
  async invoke(_cmd, { action, kw }) {
    if (action === 'list') return { entries: [] };
    if (action === 'state')
      return {
        language,
        canImport: true,
        importDrive: true,
        hasSaved: !!chosen,
        online: !!chosen,
        channels: 5,
        channelPolicy: { min: 3, max: 16, default: 5, reserved: 2 },
        last: { port: 6690 },
        update: { current: '1.2.3' },
        spaces: chosen ? spaces : [],
        space: '1',
        tasks: [],
        stats: { used: 0, limit: 1 << 30 },
        activity: [],
        notifications: {},
        profile: record.host,
      };
    if (action === 'language') {
      language = kw.language;
      return {};
    }
    if (action === 'drive_profiles') return { profiles: [record] };
    if (action === 'connection_check') {
      expect(
        kw.reference === record.reference && Object.keys(kw).length === 1,
        'unexpected verification fields',
      );
      ++checks;
      return { ...record, build: 16111 };
    }
    if (action === 'authorize') {
      ++auths;
      expect(kw.username === record.username && kw.password === 'fixture', 'unexpected sign-in input');
      return { spaces };
    }
    if (action === 'choose_spaces') {
      chosen = kw;
      return {};
    }
    throw Error('Unexpected command ' + action);
  },
};
function testGeometry() {
  const box = $('.onboarding');
  const form = $('.onboarding-content').getBoundingClientRect();
  const scene = $('.scene').getBoundingClientRect();
  expect(box.scrollWidth <= innerWidth && box.scrollHeight <= innerHeight + 1, 'unexpected overflow');
  expect(form.width >= 400, 'form squeezed');
  expect(innerWidth <= 920 ? form.top >= scene.bottom - 1 : form.left >= scene.right - 1, 'wrong layout');
  expect(getComputedStyle($('.onboarding-content h2')).fontSize === '22px', 'title scaled');
  expect($('.setup-actions .primary').getBoundingClientRect().height >= 42, 'action scaled');
}
async function run() {
  for (let i = 0; i < 80 && !$('.setup-ok'); i++) await frame();
  expect(checks === 1 && $('input[autocomplete=username]')?.readOnly, 'import not verified');
  testGeometry();
  const sel = $('.language select'),
    b = sel.getBoundingClientRect();
  for (const x of [b.left + 17, b.left + b.width / 2, b.right - 16])
    expect(document.elementFromPoint(x, b.top + b.height / 2) === sel, 'language hit area');
  $('.about summary').click();
  expect($('.about').open && $('.about-panel').innerText.includes('1.2.3'), 'about');
  $('.theme-toggle').click();
  await frame();
  expect($('.onboarding.night') && $('.theme-toggle').getAttribute('aria-pressed') === 'true', 'dark theme');
  $('.theme-toggle').click();
  sel.value = 'en';
  sel.dispatchEvent(new Event('change'));
  await frame();
  expect(!$('.onboarding.night') && document.documentElement.lang === 'en', 'appearance');
  const field = $('input[autocomplete=current-password]');
  field.value = 'fixture';
  field.dispatchEvent(new Event('input'));
  $('.setup-actions .primary').click();
  await frame();
  expect(auths === 1 && checks === 1 && $('.mode-row'), 'one sign in');
  testGeometry();
  const [read, write] = document.querySelectorAll('.modes input');
  const [home, studio, archive] = document.querySelectorAll('.space-option input');
  expect(read.checked && !write.checked && !write.disabled && !studio.checked, 'initial read-only');
  write.click();
  await frame();
  expect(write.checked, 'writable selection');
  archive.click();
  await frame();
  home.click();
  await frame();
  expect(
    archive.checked && !home.checked && read.checked && write.disabled,
    'read-only space did not reset mode',
  );
  home.click();
  await frame();
  studio.click();
  await frame();
  archive.click();
  await frame();
  expect(read.checked && !write.checked && !write.disabled, 'write access re-enabled itself');
  $('.setup-actions .primary').click();
  await frame();
  expect(chosen?.readOnly === true && chosen?.ids.join(',') === '1,2', 'explicit read-only request');
  document.title = 'OK onboarding ' + innerWidth + ' × ' + innerHeight;
}
run().catch((e) => {
  document.title = 'ERROR ' + e.message;
});
