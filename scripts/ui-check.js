// SPDX-License-Identifier: MIT
// Synthetic transport only. Exercise the same Vue bundle shipped with Tauri.
const ops = [];
const data = Array.from({ length: 2785 }, (_, i) => ({
  name: 'item_' + i + '.cpp',
  path: '/item_' + i + '.cpp',
  id: String(i),
  dir: false,
  cached: false,
  pinned: false,
  stale: false,
  rev: 'v' + i,
  version: '1',
  size: 128,
  mtime: 1780000000 - i,
}));
const report = {};
const stats = () => ({
  used: data[0].cached ? 128 : 0,
  pinned: data[0].pinned ? 128 : 0,
  limit: 20000000,
  count: data[0].cached ? 1 : 0,
  untracked: 456,
});
const copy = (x) => JSON.parse(JSON.stringify(x));
let epoch = 0;
let writable = false;
let task = null;
let nextTick = null;
const pair = { local: '/tmp/example', path: '/' };
// Advance only the sync timer. Leave normal UI animations and toasts alone.
const realTimer = window.setTimeout.bind(window);
const realClear = window.clearTimeout.bind(window);
window.setTimeout = (fn, ms, ...args) => {
  if (ms !== 300000) return realTimer(fn, ms, ...args);
  if (nextTick) throw Error('Duplicate sync timer');
  nextTick = fn;
  return -100;
};
window.clearTimeout = (id) => {
  if (id === -100) nextTick = null;
  else realClear(id);
};
window.onerror = (m) => {
  document.title = 'ERROR ' + m;
};
window.__TAURI_INTERNALS__ = {
  invoke: async (cmd, { action, kw }) => {
    ops.push(action);
    if (action === 'state')
      return {
        demo: !writable,
        writable,
        sync: task,
        online: true,
        last: { port: 6690 },
        space: '1',
        profile: 'Test',
        spaces: [{ id: '1', name: 'Bench' }],
        activity: [],
        stats: stats(),
        evictionEpoch: epoch,
      };
    if (action === 'list') return { entries: copy(data) };
    if (action === 'cached')
      return { entries: copy(data.filter((row) => row.cached)) };
    if (action === 'upload_plan' || action === 'sync_plan') {
      if (!writable || kw.path !== '/' || Object.keys(kw).length !== 1)
        throw Error('Unexpected plan arguments');
      const sync = action === 'sync_plan';
      const items = [{ action: 'upload', path: 'a.cpp', reason: '' }];
      if (sync)
        items.push(
          { action: 'download', path: 'b.cpp', reason: '' },
          { action: 'conflict', path: 'c.cpp', reason: '两端均已修改' },
        );
      return {
        ...pair,
        id: action,
        local: sync ? pair.local : pair.local + '/a.cpp',
        items,
        upload: 1,
        download: sync ? 1 : 0,
        conflicts: sync ? 1 : 0,
        unchanged: sync ? 2 : 0,
      };
    }
    if (action === 'sync_apply') {
      const sync = kw.id === 'sync_plan';
      if (
        (!sync && kw.id !== 'upload_plan') ||
        kw.auto !== sync ||
        Object.keys(kw).length !== 2
      )
        throw Error('Unexpected apply arguments');
      if (sync) task = pair;
      return {
        uploaded: 1,
        downloaded: sync ? 1 : 0,
        conflicts: sync ? 1 : 0,
        issues: sync ? ['c.cpp'] : [],
        auto: sync,
      };
    }
    if (action === 'sync_tick' && task)
      return {
        uploaded: 0,
        downloaded: 1,
        conflicts: 0,
        issues: [],
        auto: true,
      };
    if (action === 'sync_stop' && task) {
      task = null;
      return {};
    }
    if (kw.path !== data[0].path || kw.rev !== data[0].rev)
      throw Error('Unexpected selection');
    const row = data[0];
    if (action === 'preview') row.cached = true;
    else if (action === 'pin') row.pinned = row.cached = true;
    else if (action === 'unpin') row.pinned = false;
    else throw Error(action);
    return {
      kind: 'text',
      text: 'Hello World',
      truncated: false,
      item: copy(row),
      stats: stats(),
      evictionEpoch: epoch,
    };
  },
};
const $ = (s) => document.querySelector(s);
const count = () => document.querySelectorAll('.row.entry').length;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(predicate, reason, dialog = false) {
  for (let i = 0; i < 200; i++) {
    if (predicate() && (dialog || !$('.shell[inert]'))) return;
    await sleep(25);
  }
  throw Error(reason);
}
function expectCalls(label, expected) {
  const actual = ops.splice(0);
  report[label] = actual;
  if (actual.join() !== expected.join()) throw Error(label);
}
async function exercise() {
  await until(() => count() === 100, 'initial');
  if ($('.headline').innerText.includes('上传文件'))
    throw Error('Writes offered without permission');
  expectCalls('start', ['list', 'state']);
  for (let i = 0; i < 9; i++) {
    $('.more').click();
    await until(() => count() === (i + 2) * 100, 'page ' + i);
  }
  report.rows = count();
  expectCalls('pages', []);
  for (let i = 0; i < 4; i++) {
    $('.row.entry .filename').click();
    await until(
      () =>
        $('.dialog h2')?.innerText.includes('item_0.cpp') &&
        $('.close') &&
        !$('.dialog [disabled]'),
      'preview',
      true,
    );
    $('.close').click();
    await until(
      () => !$('.dialog') && $('.row.entry .status.cached'),
      'cached state',
    );
  }
  expectCalls('previews', Array(4).fill('preview'));
  $('.row.entry .status').click();
  await until(() => $('.row.entry .status.pinned'), 'pin');
  expectCalls('pin', ['pin']);
  for (let i = 0; i < 4; i++) {
    $('button[title^="刷新"]').click();
    await until(() => ops.length === (i + 1) * 2, 'refresh');
  }
  expectCalls('refresh', Array(4).fill(['list', 'state']).flat());
  const input = $('input[type=search]');
  input.value = 'item_2784.cpp';
  input.dispatchEvent(new Event('input'));
  await until(() => count() === 1, 'filter');
  $('.layouts button:last-child').click();
  await sleep(150);
  expectCalls('filterAndLayout', []);
  $('.layouts button:first-child').click();
  $('nav button:nth-child(2)').click();
  await until(() => count() === 1 && $('.status.pinned'), 'pins view');
  expectCalls('pinsView', ['cached', 'state']);
  $('.row.entry .status').click();
  await until(() => count() === 0, 'remove from pins');
  expectCalls('unpin', ['unpin']);
  $('nav button:nth-child(3)').click();
  await until(
    () => count() === 1 && document.body.innerText.includes('456 B'),
    'untracked storage',
  );
  expectCalls('cacheView', ['cached', 'state']);
  // Simulate another file having been evicted by the mount since our last view.
  epoch++;
  $('.row.entry .status').click();
  await until(() => $('.status.pinned'), 'fallback after eviction');
  expectCalls('eviction', ['pin', 'cached', 'state']);
  await transfers();
  document.title = 'OK ' + JSON.stringify(report);
}
async function transfers() {
  const button = (parent, text) =>
    [...document.querySelectorAll(parent + ' button')].find(
      (el) => el.textContent.trim() === text,
    );
  const ready = (test, reason) =>
    until(() => !$('.busy') && test(), reason, true);
  async function close() {
    $('.dialog .close').click();
    await until(() => !$('.dialog'), 'close transfer');
  }
  writable = true;
  $('nav button').click();
  await until(() => button('.headline', '上传文件'), 'writable space');
  expectCalls('writable', ['list', 'state']);
  const header = $('.headline');
  if (
    header.scrollWidth > header.clientWidth ||
    !button('.headline', '双向同步')
  )
    throw Error('Transfer toolbar clipped');
  button('.headline', '上传文件').click();
  await ready(() => button('.transfer', '确认上传'), 'upload confirmation');
  expectCalls('uploadPlan', ['upload_plan']);
  await close();
  expectCalls('cancelUpload', []);
  button('.headline', '上传文件').click();
  await ready(
    () => button('.transfer', '确认上传'),
    'second upload confirmation',
  );
  button('.transfer', '确认上传').click();
  await ready(
    () => $('.transfer h2')?.innerText.includes('上传完成'),
    'upload result',
  );
  expectCalls('upload', ['upload_plan', 'sync_apply', 'list', 'state']);
  if (nextTick) throw Error('Auto task for a single file');
  await close();
  button('.headline', '双向同步').click();
  await ready(() => $('.opt-in input'), 'sync preview');
  expectCalls('syncPlan', ['sync_plan']);
  const toggle = $('.opt-in input');
  if (
    toggle.checked ||
    !$('.changes').innerText.includes('c.cpp') ||
    !$('.transfer').innerText.includes('.pinedock-history')
  )
    throw Error('Unsafe plan defaults');
  toggle.click();
  await ready(() => button('.transfer', '同步并开启自动同步'), 'sync consent');
  button('.transfer', '同步并开启自动同步').click();
  await ready(
    () => nextTick && $('.transfer .issues') && $('nav .sync-task'),
    'sync result',
  );
  expectCalls('sync', ['sync_apply', 'list', 'state']);
  await close();
  const tick = nextTick;
  nextTick = null;
  await tick();
  await until(() => nextTick, 'automatic run');
  expectCalls('tick', ['sync_tick', 'list', 'state']);
  $('nav .sync-task').click();
  await ready(() => button('.transfer', '暂停自动同步'), 'task');
  button('.transfer', '暂停自动同步').click();
  await until(
    () => !$('.dialog') && !nextTick && !$('nav .sync-task'),
    'pause',
  );
  expectCalls('stop', ['sync_stop', 'state']);
}
window.addEventListener('load', () =>
  exercise().catch((e) => {
    document.title = 'ERROR ' + e.message + ' ' + JSON.stringify(report);
  }),
);
