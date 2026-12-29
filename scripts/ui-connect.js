// SPDX-License-Identifier: MIT
// Exercise the shipped sign-in view with synthetic IPC. No real profiles accessed.
const $ = (selector) => document.querySelector(selector);
// Off-screen GTK views may stop receiving frame callbacks under a virtual
// compositor. Still wait for Vue and check actual DOM geometry on every step.
const frame = () => new Promise((done) => {
  const fallback = setTimeout(done, 120);
  requestAnimationFrame(() => requestAnimationFrame(() => {
    clearTimeout(fallback);
    done();
  }));
});
function expect(value, label) {
  if (!value) throw Error(label);
}
const record = {
  host: '192-168-3-42.studio.direct.quickconnect.test',
  username: 'example',
  port: 6690,
  reference: 'local',
};
const spaces = [
  { id: '1', name: 'Home', personal: true, selected: true, writable: true },
  { id: '2', name: 'Shared studio and production documents', writable: true },
  { id: '3', name: 'Archive', writable: false },
];
let mounted = false,
  plans = 0,
  writes = 0,
  opened = [],
  folderCalls = [];
let scanner, cancelledScans=0;
let chosen,
  checks = 0,
  auths = 0,
  language = 'zh-CN';
window.__TAURI_INTERNALS__ = {
  async invoke(_cmd, { action, kw }) {
    if (action === 'folder_changes') return { space: '1', revision: 0, watching: false };
    if (action === 'list')
      return {
        entries: ['Design archive', 'A long project name that needs truncation.pdf', 'image.png'].map(
          (name, i) => ({
            name,
            path: '/' + name,
            id: String(i),
            dir: i === 0,
            rev: 'v' + i,
            size: 100,
            mtime: 1780000000,
          }),
        ),
      };
    if (action === 'state')
      return {
        language,
        canImport: true,
        canRemember: true,
        importDrive: true,
        hasSaved: !!chosen,
        online: !!chosen,
        channels: 5,
        channelPolicy: { min: 3, max: 16, default: 5, reserved: 2 },
        last: { port: 6690 },
        update: { current: '1.2.3' },
        spaces: chosen ? spaces : [],
        mounted,
        perFolder: !!chosen?.folders,
        locations: (chosen?.folders || []).map((row, index) => ({
          index,
          mounted: mounted && (row.mode === 'mount' || row.mode === 'lazy'),
          local: row.local || '/home/example/PineDock/' + row.name,
        })),
        links: chosen?.folders || [
          { name: 'Personal', path: '/', space: '1' },
          { name: 'Design', path: '/', space: '2' },
        ],
        mountpoint: '/home/example/PineDock',
        readOnly: true,
        writable: false,
        space: '1',
        tasks: [],
        stats: { used: 0, pinned: 0, limit: 1 << 30 },
        activity: [],
        notifications: {},
        profile: record.host,
      };
    if (action === 'language') {
      language = kw.language;
      return {};
    }
    if (action === 'update_status') return { current: '1.2.3', checking: false };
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
      if (innerWidth === 501) {
        if (auths === 1) {
          expect(!('otp' in kw), 'unexpected OTP field');
          throw new Error('Sign-in rejected (Drive 0x1002)');
        }
        expect(kw.password === 'fixture' && kw.otp === '123452', 'explicit code login');
        return { spaces };
      }
      if (innerWidth === 828 && auths > 1) {
        expect(Object.keys(kw).join(',') === 'otp', 'only submit OTP during challenge');
        if (kw.otp === '101010') return {otpRequired:true,invalidOtp:true};
        expect(kw.otp === '123452', 'unexpected OTP');
        return {spaces};
      }
      expect(!('otp' in kw), 'code sent before server requested it');
      expect(kw.username === record.username && kw.password === 'fixture', 'unexpected sign-in input');
      if (innerWidth === 828) return {otpRequired:true,invalidOtp:false};
      return { spaces };
    }
    if (action === 'setup_folders') {
      folderCalls.push(kw);
      return {
        entries: kw.path === '/' ? [{ name: 'Reports', path: '/Reports', rev: '1', dir: true }] : [],
      };
    }
    if (action === 'choose_folder') return { local: '/home/example/Projects with spaces/资料' };
    if (action === 'mount') {
      mounted = true;
      return {};
    }
    if (action === 'unmount') {
      expect(kw.folder === 0, 'unmounted wrong folder');
      mounted = false;
      return {};
    }
    if (action === 'open_location') {
      opened.push(kw);
      return {};
    }
    if (action === 'sync_prepare') {
      scanner=kw.folder;
      expect(chosen.folders[scanner].mode === 'sync', 'prepared a lazy folder');
      expect(Object.keys(kw).join(',') === 'folder', 'unexpected local source');
      return {scan:'ticket'};
    }
    if (action === 'sync_cancel') {
      expect(kw.scan === 'ticket', 'wrong scan id');
      cancelledScans++;
      return {cancelled:true};
    }
    if (action === 'sync_progress') {
      expect(kw.scan==='ticket','wrong scan');
      const progress = {scan:'ticket',localCount:1,remoteCount:2785,compared:0};
      if(innerWidth===840 && !cancelledScans) return progress;
      plans++;
      const row=chosen.folders[scanner];
      return {...progress,plan:{
        id: 'test',
        space: row.space,
        spaceName: 'Studio',
        local: row.local || '/home/example/PineDock/' + row.name,
        path: row.path,
        upload: 1,
        download: 0,
        unchanged: 0,
        conflicts: 0,
        items: [{ action: 'upload', path: 'Draft', reason: '' }],
      }};
    }
    if (action === 'sync_apply') {
      writes++;
      throw Error('unapproved write');
    }
    if (action === 'links_save') {
      chosen.folders = kw.links;
      return {};
    }
    if (action === 'choose_spaces') {
      expect(kw.remember === (innerWidth === 828), 'session preference across OTP');
      chosen = kw;
      return {};
    }
    throw Error('Unexpected command ' + action);
  },
};
function fits(selector) {
  const node = $(selector);
  expect(node && node.clientWidth > 0, selector + ' missing');
  expect(
    node.scrollWidth <= node.clientWidth + 1,
    selector + ' width ' + node.scrollWidth + ' > ' + node.clientWidth,
  );
}
function visibleAction() {
  if (innerWidth < 600 || innerHeight < 478) return;
  const action = $('.setup-actions .primary');
  const rect = action.getBoundingClientRect();
  expect(rect.top >= 0 && rect.bottom <= innerHeight, 'primary action below window');
  expect(
    action.contains(document.elementFromPoint(rect.left + rect.width / 2, rect.bottom - 4)),
    'primary action clipped or covered',
  );
}
function testRememberChoice() {
  const label = $('.session-choice');
  const input = label.querySelector('input');
  const control = input.getBoundingClientRect();
  const password = $('input[autocomplete=current-password]').closest('.setup-input').getBoundingClientRect();
  const text = document.createRange();
  text.selectNodeContents(label.lastChild);
  const rect = text.getBoundingClientRect();
  expect(Math.abs(control.left - password.left) <= 1, 'misaligned remember option');
  expect(control.width === 16 && control.height === 16, 'stretched checkbox');
  expect(rect.left - control.right >= 6 && rect.left - control.right <= 10, 'detached checkbox text');
  expect(Math.abs(rect.top + rect.height / 2 - control.top - control.height / 2) < 2, 'checkbox baseline');
  expect(label.clientHeight >= 28 && label.control === input, 'small or disconnected target');
  if (rect.top > 0 && rect.bottom < innerHeight) {
    const target = document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2);
    expect(target === label, 'remember text not clickable');
    const before = input.checked;
    target.click();
    expect(input.checked !== before, 'remember toggle');
    input.click();
    expect(input.checked === before, 'remember reset');
  }
}

function testGeometry() {
  const box = $('.onboarding');
  const form = $('.onboarding-content').getBoundingClientRect();
  const scene = $('.scene').getBoundingClientRect();
  expect(innerWidth === testViewport[0] && innerHeight === testViewport[1], 'wrong viewport');
  for (const selector of [
    '.onboarding',
    '.onboarding-bar',
    '.setup-card',
    '.onboarding-content',
    'form',
    '.setup-actions',
  ])
    fits(selector);
  if (innerHeight >= 560 && innerWidth >= 600)
    expect(box.scrollHeight <= innerHeight + 1, 'unexpected overflow');
  expect(form.width >= Math.min(innerWidth - 46, 400), 'form squeezed');
  const step = $('li i').getBoundingClientRect();
  expect(step.width === 24 && step.height === step.width, 'step circle distorted');
  expect(
    innerWidth <= 920 ? form.top >= scene.bottom - 1 : form.left >= scene.right - 1,
    'wrong layout',
  );
  expect(getComputedStyle($('.onboarding-content h2')).fontSize === '22px', 'title scaled');
  expect($('.setup-actions .primary').getBoundingClientRect().height >= 42, 'action scaled');
  visibleAction();
}
async function run() {
  for (let i = 0; i < 80 && !$('.setup-ok'); i++) await frame();
  expect(checks === 1 && $('input[autocomplete=username]')?.readOnly, 'import not verified');
  testGeometry();
  testRememberChoice();
  const sel = $('.language select'),
    b = sel.getBoundingClientRect();
  for (const x of [b.left + 17, b.left + b.width / 2, b.right - 16])
    expect(document.elementFromPoint(x, b.top + b.height / 2) === sel, 'language hit area');
  $('.about summary').click();
  expect($('.about').open && $('.about-panel').innerText.includes('1.2.3'), 'about');
  $('.theme-toggle').click();
  await frame();
  expect(
    $('.onboarding.night') && $('.theme-toggle').getAttribute('aria-pressed') === 'true',
    'dark theme',
  );
  $('.theme-toggle').click();
  sel.value = 'en';
  sel.dispatchEvent(new Event('change'));
  await frame();
  expect(!$('.onboarding.night') && document.documentElement.lang === 'en', 'appearance');
  testRememberChoice();
  const field = $('input[autocomplete=current-password]');
  expect(!document.querySelector('input[autocomplete=one-time-code]'), 'premature OTP');
  const remember = $('.session-choice input');
  expect(remember && !remember.checked, 'unrequested session storage');
  if (innerWidth === 828) remember.click();
  field.value = 'fixture';
  field.dispatchEvent(new Event('input'));
  $('.setup-actions .primary').click();
  await frame();
  if (innerWidth === 501) {
    expect(!field.value && $('.manual-code') && !document.querySelector('input[autocomplete=one-time-code]'), 'refusal without retry');
    expect(document.body.innerText.includes('0x1002'), 'missing numeric reply');
    $('.manual-code').click();
    await frame();
    field.value = 'fixture';
    field.dispatchEvent(new Event('input'));
    const code = $('input[autocomplete=one-time-code]');
    code.value = '123452';
    code.dispatchEvent(new Event('input'));
    $('.setup-actions .primary').click();
    await frame();
  }
  if (innerWidth === 828) {
    for (const code of ['101010','123452']) {
      visibleAction();
      const otp = $('input[autocomplete=one-time-code]');
      expect(otp && !document.querySelector('input[autocomplete=current-password]'), 'separate OTP');
      expect(document.activeElement === otp && !otp.value, 'code should be blank and focused');
      if (code==='123452') expect(document.body.innerText.includes('Incorrect verification code'),'invalid OTP');
      otp.value = code;
      otp.dispatchEvent(new Event('input'));
      $('.setup-actions .primary').click();
      await frame();
    }
  }
  expect(auths === (innerWidth===828 ? 3 : innerWidth === 501 ? 2 : 1) && checks === 1 && $('.space-list'), 'one sign in');
  testGeometry();
  const [home, studio, archive] = document.querySelectorAll('.space-option input');
  expect(home.checked && !studio.checked, 'initial personal space');
  studio.click();
  await frame();
  archive.click();
  await frame();
  expect($('.browse-first') && !$('.browse-first').disabled, 'browse first unavailable');
  if (innerWidth === 840) {
    $('.browse-first').click();
    for (let i = 0; i < 40 && !$('.entry'); i++) await frame();
    expect(chosen.readOnly && chosen.folders.every(l => l.mode === 'browse'), 'skip configured local folders');
    expect(!mounted && !plans && !writes, 'early mount or sync');
    $('.headline .btn').click();
    await frame();
    $('.mapping .actions button').click();
    await frame();
    const fields = document.querySelectorAll('.folder-mode');
    expect(fields.length === 3, 'missing folder editor');
    fields[1].value = 'sync';
    fields[1].dispatchEvent(new Event('change'));
    await frame();
    expect($('.choose-local bdi').innerText.endsWith('/' + spaces[1].name), 'wrong default path');
    $('.mapping .actions .primary').click();
    await frame();
    expect(chosen.folders[1].mode === 'sync' && !writes && !plans && !mounted, 'save started sync');
    $('.start-folder').click();
    for (let i=0;i<30 && !$('.folder-scan')?.innerText.includes('2785');i++) await frame();
    expect($('.folder-scan')?.innerText.includes('2785') && !$('.shell').inert,'scan blocked browsing');
    $('.folder-scan button').click();
    await frame();
    expect(cancelledScans === 1 && !$('.folder-scan') && !plans && !writes, 'cancel failed');
    $('.headline .btn').click();
    await frame();
    $('.start-folder').click();
    for (let i=0;i<40 && !$('.transfer');i++) await frame();
    expect(plans === 1 && !writes && $('.transfer') && auths === 1, 'late review');
    document.title = 'OK browse first, configure later, review in same session';
    return;
  }
  $('.setup-actions .primary').click();
  await frame();
  expect(!chosen && !plans && !writes, 'chose before configuring folders');
  visibleAction();
  expect($('.choose-local bdi').innerText === '/home/example/PineDock/Personal', 'full default local path');
  expect($('.folder-path.remote .side').innerText === 'NAS' && $('.choose-local .side').innerText === 'Local', 'path labels');
  const modes = () => Array.from(document.querySelectorAll('.folder-mode'));
  expect(
    modes().length === 3 && modes().every((m) => m.value === 'mount'),
    'on-demand default ' +
      modes()
        .map((m) => m.value)
        .join(','),
  );
  expect(modes()[2].querySelector('[value=lazy]').disabled, 'lazy writes exposed for read-only space');
  expect(modes()[2].querySelector('[value=sync]').disabled, 'write option exposed for read-only space');
  for (const selector of [
    '.setup-card',
    '.onboarding-content',
    '.folder-editor',
    '.folder-config',
    '.folder-line',
    '.setup-actions',
  ])
    fits(selector);
  const full = innerWidth === 1220;
  const mixed = innerWidth === 750 || full;
  if (mixed) {
    $('.add-folder').click();
    await frame();
    expect(modes().length === 4, 'added picker missing');
    $('.picker-actions button').click();
    await frame();
    expect(modes().length === 3 && !$('.folder-picker'), 'cancel left a duplicate entry');
    folderCalls = [];
    const mode = modes()[1];
    mode.value = full ? 'sync' : 'lazy';
    mode.dispatchEvent(new Event('change'));
    await frame();
    const selected = document.querySelectorAll('.folder-config')[1];
    selected.querySelector('.remote').click();
    await frame();
    expect(folderCalls.length === 1 && folderCalls[0].space === '2', 'wrong picker scope');
    selected.querySelectorAll('.pick-name')[1].click();
    await frame();
    selected.querySelector('.picker-actions .primary').click();
    await frame();
    selected.querySelector('.choose-local').click();
    await frame();
    expect(modes()[0].value === 'mount' && modes()[2].value === 'mount', 'mode leaked to sibling');
    expect(!chosen && !plans && !writes, 'starting a sync while choosing a path');
  }
  $('.setup-actions .primary').click();
  await frame();
  expect(chosen?.readOnly === !mixed && chosen?.ids.join(',') === '1,2,3', 'explicit folder settings');
  if (mixed) {
    expect(chosen.folders[1].mode === (full ? 'sync' : 'lazy'), 'wrong work mode');
    expect(
      chosen.folders[1].path === '/Reports' && chosen.folders[1].local.endsWith('/资料'),
      'wrong folder',
    );
  }
  expect(!plans && !writes && mounted && !$('.transfer'), 'setup must not run a full scan or write');
  for (let i = 0; i < 40 && !$('.entry'); i++) await frame();
  for (const selector of ['.shell', '.desk', 'header', 'main', '.entry', '.toolbar', '.headline'])
    fits(selector);
  expect($('.entry .dots').getBoundingClientRect().right <= innerWidth, 'file menu off screen');
  $('.entry .dots').click();
  await frame();
  fits('.popup');
  expect($('.popup').getBoundingClientRect().right <= innerWidth, 'menu off screen');
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
  await frame();
  $('.headline .btn').click();
  await frame();
  for (const selector of ['.mapping-dialog', '.mounted-folders', '.mapping .actions']) fits(selector);
  const openButtons = document.querySelectorAll('.local-folder .icon');
  expect(openButtons.length >= 4, 'missing system launchers');
  openButtons[0].click();
  openButtons[1].click();
  await frame();
  expect(
    opened.map((x) => x.app).join(',') === 'files,terminal' && opened.every((x) => !x.path),
    'open by id only',
  );
  expect(
    opened.every((x) => x.folder === 0),
    'wrong system location',
  );
  $('.toggle-folder').click();
  await frame();
  expect(!mounted, 'independent unmount');
  $('.toggle-folder').click();
  await frame();
  expect(mounted, 'independent remount');
  if (mixed && !full) expect(!$('.start-folder'), 'lazy folder offered a full scan');
  if (full) {
    $('.start-folder').click();
    for (let i=0;i<40 && !$('.transfer');i++) await frame();
    expect(plans === 1 && !writes && $('.transfer'), 'review configured folder without another picker');
  }
  $('.dialog .close').click();
  await frame();
  // Wider fallback glyphs must not push the close or theme buttons out of the sidebar.
  const sidebar = $('aside');
  async function checkSidebar() {
    for (const font of ['', '"DejaVu Sans", sans-serif']) {
      sidebar.style.fontFamily = font;
      await frame();
      for (const selector of ['aside', '.brand', '.foot']) fits(selector);
    }
    sidebar.style.fontFamily = '';
  }
  if (innerWidth <= 760) {
    const toggle = $('.toggle');
    expect(!$('aside').clientWidth, 'sidebar took up space');
    toggle.click();
    await frame();
    await checkSidebar();
    expect($('.desk').inert && document.activeElement === $('.profile'), 'drawer focus');
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await frame();
    expect(
      !$('aside').clientWidth && !$('.desk').inert && document.activeElement === toggle,
      'drawer close',
    );
    toggle.click();
    await frame();
    $('.foot button').click();
    await frame();
    expect(!$('aside').clientWidth, 'drawer still open');
    fits('.preferences-dialog');
    $('.setting-tabs button:last-child').click();
    await frame();
    fits('.preferences-dialog');
  } else await checkSidebar();
  document.title = 'OK onboarding and library ' + innerWidth + ' × ' + innerHeight;
}
run().catch((e) => {
  document.title = 'ERROR ' + e.message;
});
