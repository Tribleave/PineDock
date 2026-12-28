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
window.onerror = (m) => {
  document.title = 'ERROR ' + m;
};
window.__TAURI_INTERNALS__ = {
  invoke: async (cmd, { action, kw }) => {
    ops.push(action);
    if (action === 'state')
      return {
        demo: true,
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
  document.title = 'OK ' + JSON.stringify(report);
}
window.addEventListener('load', () =>
  exercise().catch((e) => {
    document.title = 'ERROR ' + e.message + ' ' + JSON.stringify(report);
  }),
);
