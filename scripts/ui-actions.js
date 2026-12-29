// SPDX-License-Identifier: MIT
// This fixture uses only synthetic rows. No permission to write the system clipboard.
const invokeBase = window.__TAURI_INTERNALS__.invoke;
const readOnly = testViewport[0] === 1220;
const local = '/home/example/PineDock/Personal';
const row = (path, dir = false) => ({
  name: path.split('/').pop(),
  path,
  dir,
  rev: 'v1-' + path,
  size: 16,
  mtime: 1790000000,
});
let items = [
  row('/Projects', true),
  row('/notes.pdf'),
  row('/Projects/child.txt'),
  row('/Projects/Archive', true),
];
const changes = [],
  launches = [],
  copies = [],
  transfers = [];
let conflict = false;
window.__TAURI_INTERNALS__.invoke = async (cmd, { action, kw }) => {
  if (action === 'state')
    return {
      ...(await invokeBase(cmd, { action, kw })),
      online: true,
      hasSaved: true,
      mounted: true,
      writable: !readOnly,
      perFolder: true,
      spaces,
      links: [{ name: 'Personal', mode: readOnly ? 'mount' : 'lazy', path: '/', space: '1' }],
      locations: [{ index: 0, local, mounted: true }],
    };
  if (action === 'list')
    return {
      entries: items.filter((x) => (x.path.slice(0, x.path.lastIndexOf('/')) || '/') === kw.path),
      directoryRev: 'v1-' + kw.path,
    };
  if (action === 'open_location') {
    launches.push(kw);
    return {};
  }
  if (action === 'copy_text') {
    copies.push(kw.text);
    return {};
  }
  if (action === 'item_change') {
    expect(!readOnly && kw.space === '1' && kw.folder === 0, 'scope or access');
    changes.push(kw);
    if (conflict) throw Error('collision');
    if (kw.op === 'mkdir') {
      items.push(row(kw.path.replace(/\/$/, '') + '/' + kw.name, true));
      return {};
    }
    const item = items.find((f) => f.path === kw.path);
    expect(item && item.rev === kw.rev, 'wrong revision');
    items = items.filter((f) => f !== item);
    const name =
      kw.op === 'recycle' ? '.pinedock-recycle-20260102-104015-abcd1234abcd-' + item.name : kw.name;
    items.push(row(kw.path.slice(0, kw.path.lastIndexOf('/') + 1) + name, item.dir));
    return {};
  }
  if (action === 'upload_plan') {
    transfers.push([action, kw.path]);
    return { cancelled: true };
  }
  if (['preview', 'pin', 'save', 'sync_plan', 'sync_prepare', 'upload_apply'].includes(action))
    transfers.push([action, kw.path]);
  return invokeBase(cmd, { action, kw });
};
const opt = (s) =>
  [...document.querySelectorAll('.popup button')].find((b) => b.textContent.trim() === s);
const itemByName = (s) =>
  [...document.querySelectorAll('.files .row')].find(
    (el) => el.querySelector('.cut')?.textContent.trim() === s,
  );
async function context(label) {
  const el = itemByName(label);
  expect(el, 'missing ' + label);
  const event = new MouseEvent('contextmenu', {
    bubbles: true,
    button: 2,
    clientX: innerWidth - 1,
    clientY: innerHeight - 1,
    cancelable: true,
  });
  el.dispatchEvent(event);
  await frame();
  const box = $('.popup')?.getBoundingClientRect();
  expect(
    event.defaultPrevented &&
      box &&
      box.x >= 1 &&
      box.y >= 1 &&
      box.right <= innerWidth &&
      box.bottom <= innerHeight,
    'unreachable menu ' + label,
  );
  expect(!$('.popup').textContent.includes('undefined'), 'broken label');
}
async function pick(label) {
  const option = opt(label);
  expect(option, 'missing action ' + label);
  option.click();
  await frame();
}
async function confirm(name) {
  const input = $('.item-dialog input');
  if (name !== undefined) {
    expect(input, 'no form input');
    input.value = name;
    input.dispatchEvent(new Event('input'));
    await frame();
  }
  $('.item-dialog .primary').click();
  await frame();
}
async function exerciseMenus() {
  for (let i = 0; i < 100 && !$('.folder-row'); i++) await frame();
  expect(!$('.categories, [data-filter], .toolbar h2'), 'statistics visible');
  expect($('main').scrollWidth <= $('main').clientWidth + 1, 'overflow');
  await context('Projects');
  expect(!$('.entry.targeted') && opt('进入文件夹') && !opt('预览'), 'wrong folder menu');
  expect(!changes.length && !transfers.length, 'right click started work');
  if (readOnly) {
    expect(
      !opt('重命名') && !opt('移入回收区') && !opt('新建文件夹') && !opt('上传文件'),
      'read-only folder actions',
    );
    await context('notes.pdf');
    expect(
      !opt('重命名') && !opt('移入回收区') && opt('预览') && opt('另存副本'),
      'read-only file actions',
    );
    document.title = 'OK read-only menus';
    return;
  }
  await pick('展开');
  await context('child.txt');
  await pick('复制本地路径');
  expect(copies[0] === local + '/Projects/child.txt', 'local path');
  await context('child.txt');
  await pick('打开所在文件夹');
  await context('Archive');
  await pick('在终端中打开');
  expect(
    launches[0]?.app === 'files' &&
      launches[0].remote === '/Projects' &&
      launches[1]?.app === 'terminal' &&
      launches[1].remote === '/Projects/Archive' &&
      launches.every((v) => v.space === '1' && v.folder === 0 && !v.path),
    'wrong native launcher path',
  );
  await context('Projects');
  await pick('上传文件');
  expect(transfers.length === 1 && transfers.pop().join() === 'upload_plan,/Projects', 'upload target');
  const keyElement = itemByName('child.txt').querySelector('.filename');
  keyElement.focus();
  keyElement.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'F10', shiftKey: true }));
  await frame();
  expect(document.activeElement === opt('预览'), 'keyboard focus');
  document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }));
  expect(document.activeElement === opt('移入回收区'), 'menu navigation');
  document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
  await frame();
  expect(!$('.popup') && document.activeElement === keyElement, 'keyboard return');
  keyElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'F2', bubbles: true }));
  await frame();
  expect($('.item-dialog input')?.value === 'child.txt', 'F2 selection');
  await confirm('hello.txt');
  expect(
    changes.length === 1 && changes[0].path === '/Projects/child.txt' && itemByName('hello.txt'),
    'nested rename',
  );
  await context('Projects');
  await pick('新建文件夹');
  await confirm('2026');
  expect(changes.length === 2 && itemByName('2026'), 'create in selected folder');
  itemByName('notes.pdf')
    .querySelector('.filename')
    .dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }));
  await frame();
  expect(document.activeElement === $('.item-dialog .actions .btn'), 'focus must start on cancel');
  expect(
    changes.length === 2 && $('.item-dialog .item-path').innerText === '我的文件/notes.pdf',
    'missing confirmation',
  );
  $('.item-dialog .actions .btn').click();
  await frame();
  expect(changes.length === 2 && itemByName('notes.pdf'), 'cancel must do nothing');
  await context('notes.pdf');
  await pick('移入回收区');
  await confirm();
  expect(
    !itemByName('notes.pdf') && !$('.files').textContent.includes('.pinedock-') && $('.recycle-view'),
    'trash visible in normal view',
  );
  $('.recycle-view').click();
  await frame();
  await context('notes.pdf');
  expect(opt('还原') && !opt('移入回收区'), 'wrong restore menu');
  await pick('还原');
  expect($('.item-dialog input').value === 'notes.pdf', 'restore name');
  conflict = true;
  await confirm();
  expect($('.item-dialog') && $('.toast.warn'), 'collision swallowed');
  conflict = false;
  await confirm('restored.pdf');
  await frame();
  for (let i = 0; i < 25 && $('.item-dialog'); i++) await frame();
  expect(
    !$('.item-dialog, .recycle-view') && itemByName('restored.pdf') && changes.length === 5,
    'restore failed ' +
      JSON.stringify([
        !!$('.item-dialog'),
        !!$('.recycle-view'),
        changes.length,
        $('.toast')?.textContent,
        $('main').innerText.slice(0, 160),
      ]),
  );
  $('.layouts button:last-child').click();
  await frame();
  await context('Projects');
  expect(opt('新建文件夹') && !opt('展开'), 'grid folder');
  await context('restored.pdf');
  expect(opt('预览') && opt('重命名'), 'grid file');
  expect(!transfers.length, 'implicit content transfer');
  document.title = 'OK item actions, keyboard and restore ' + innerWidth;
}
exerciseMenus().catch((e) => {
  document.title = 'ERROR ' + e.message;
});
