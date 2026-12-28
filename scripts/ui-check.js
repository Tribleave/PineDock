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
data[2780].name = '高山.JPG';
data[2780].path = '/高山.JPG';
data[2781].name = '文档.pdf';
data[2781].path = '/文档.pdf';
const report = {};
let notifications = {alerts:true,summary:false,updates:false};
let release = {current:'0.8.0',checked:0,checking:false,failed:false,available:false,message:'尚未检查更新'};
const reviewItems = [
  {
    path: 'previous.cpp',
    to: 'new.cpp',
    action: 'rename_remote',
    count: 1,
    directory: false,
  },
  {
    path: 'old',
    to: '.pinedock-recycle-test-old',
    action: 'recycle_local',
    count: 3,
    directory: true,
  },
];
let poolLimit = 5, cacheLimit = 20000000, settingsSaved = {};
const stats = () => ({
  used: data[0].cached ? 128 : 0,
  pinned: data[0].pinned ? 128 : 0,
  limit: cacheLimit,
  count: data[0].cached ? 1 : 0,
  untracked: 456,
});
const copy = (x) => JSON.parse(JSON.stringify(x));
let epoch = 0;
let writable = false;
let spaceId = '1';
let tasks = [];
let pollStatus = null, pollFolders = null, pollSignal = null, upstream = 0;
const pair = { local: '/tmp/example', path: '/work' };
const task = {
  id: 'work',
  ...pair,
  active: true,
  watching: true,
  incremental: true,
  revision: 1,
  last: 1780000000,
  uploaded: 1,
  downloaded: 1,
  conflicts: 1,
  issues: ['c.cpp'],
  error: '',
};
const sibling = {
  ...task,
  id: 'archive',
  path: '/archive',
  local: '/tmp/other',
  conflicts: 0,
  issues: [],
};
const status = () => ({
  tasks: copy(tasks),
  background: writable,
  sync: tasks.find((t) => t.active) ?? null,
});
// Advance only the status polling interval. Synchronization itself belongs to the core.
const realTimer = window.setInterval.bind(window);
const realClear = window.clearInterval.bind(window);
window.setInterval = (fn, ms, ...args) => {
  if (ms === 1500) { pollSignal = fn; return -150; }
  if (ms === 20000) { pollFolders = fn; return -200; }
  if (ms !== 4000) return realTimer(fn, ms, ...args);
  if (pollStatus) throw Error('Duplicate status interval');
  pollStatus = fn;
  return -100;
};
window.clearInterval = (id) => {
  if (id === -100) pollStatus = null;
  else realClear(id);
};
window.onerror = (m) => {
  document.title = 'ERROR ' + m;
};
window.__TAURI_INTERNALS__ = {
  invoke: async (cmd, { action, kw }) => {
    ops.push(action);
    if (action === 'folder_changes') return {space:spaceId, revision:upstream,watching:true};
    if (action === 'notification_settings') {
      if (Object.keys(kw).sort().join(',') !== 'alerts,summary,updates') throw Error('unexpected flags');
      notifications = copy(kw);
      return copy(kw);
    }
    if (action === 'update_status') return copy(release);
    if (action === 'notification_test' || action === 'open_releases') {
      if (Object.keys(kw).length) throw Error('unexpected destination');
      return {};
    }
    if (action === 'check_update') {
      release = {...release,checked:1780000000,available:true,message:'发现新版本 2.0.0'};
      return copy(release);
    }
    if (action === 'general_settings') {
      settingsSaved = copy(kw);
      if (kw.channels !== undefined) poolLimit = kw.channels;
      if (kw.limit !== undefined) cacheLimit = kw.limit;
      return {};
    }
    if (action === 'state')
      return {
        demo: !writable,language:"zh-CN",hasSaved:writable,channels:poolLimit,activeChannels:5,links:[],
        channelPolicy:{min:3,max:16,default:5,reserved:2},
        notifications:copy(notifications),
        update:copy(release),
        writable,
        ...status(),
        online: true,
        last: { port: 6690 },
        space: spaceId,
        profile: 'Test',
        spaces: [{ id: '1', name: 'Bench' },{ id:'2',name:'Team' }],
        activity: [],
        stats: stats(),
        evictionEpoch: epoch,
      };
    if(action === 'space') {
      spaceId = kw.id;
      return {};
    }
    if (action === 'list') {
      if (writable && kw.path === '/') {
        return {
          entries: [{ ...data[0], name: 'work', path: '/work', dir: true }],
        };
      }
      return { entries: copy(data) };
    }
    if (action === 'cached')
      return { entries: copy(data.filter((row) => row.cached)) };
    if (action === 'upload_plan' || action === 'sync_plan') {
      if (!writable || kw.path !== pair.path || Object.keys(kw).length !== 1)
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
    if (action === 'sync_review') {
      if (kw.id !== 'work' || Object.keys(kw).length !== 1)
        throw Error('Unexpected review target');
      return {
        ...pair,
        task: kw.id,
        id: 'review',
        reviewCount: 2,
        reviews: copy(reviewItems),
        upload: 0,
        download: 0,
        unchanged: 35,
        conflicts: 2,
        items: reviewItems.map((x) => ({
          path: x.path,
          action: 'conflict',
          reason: '待核对',
        })),
      };
    }
    if (action === 'sync_apply') {
      if (kw.id === 'review') {
        if (
          kw.auto !== true ||
          JSON.stringify(kw.reviews) !== '[1]' ||
          Object.keys(kw).length !== 3
        )
          throw Error('Only approved review indexes are allowed');
        return {
          uploaded: 0,
          downloaded: 0,
          conflicts: 1,
          issues: ['previous.cpp'],
          auto: true,
          moved: reviewItems.slice(1),
          savedBytes: 3145728,
          deltaUploads: 1,
          deltaDownloads: 1,
        };
      }
      const sync = kw.id === 'sync_plan';
      if (
        (!sync && kw.id !== 'upload_plan') ||
        kw.auto !== sync ||
        Object.keys(kw).length !== 2
      )
        throw Error('Unexpected apply arguments');
      if (sync) tasks.push({ ...task });
      return {
        uploaded: 1,
        downloaded: sync ? 1 : 0,
        conflicts: sync ? 1 : 0,
        issues: sync ? ['c.cpp'] : [],
        auto: sync,
      };
    }
    if (action === 'sync_status') {
      if (Object.keys(kw).length !== 0)
        throw Error('Status should take no arguments');
      return status();
    }
    if (action === 'sync_stop') {
      if (
        Object.keys(kw).length > 1 ||
        (kw.id && !tasks.some((t) => t.id === kw.id))
      )
        throw Error('Bad task selection');
      tasks = kw.id ? tasks.filter((t) => t.id !== kw.id) : [];
      return {};
    }
    if (kw.path !== data[0].path || kw.rev !== data[0].rev)
      throw Error('Unexpected selection');
    if (action === 'save') return { cancelled: true };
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
  const statusIcon = $('.entry .status');
  if (statusIcon.textContent.trim() || !statusIcon.querySelector('svg') ||
      !statusIcon.title.includes('按需读取') || !statusIcon.getAttribute('aria-label'))
    throw Error('File status must be an accessible icon');
  const grip = $('.resize-handle');
  const nameWidth = () => $('.col-label').getBoundingClientRect().width;
  const beforeWidth = nameWidth();
  grip.dispatchEvent(new PointerEvent('pointerdown', { pointerId:9, clientX:450 }));
  for (const type of ['pointermove','pointerup'])
    window.dispatchEvent(new PointerEvent(type,{pointerId:9, clientX:394}));
  await until(() => nameWidth() < beforeWidth-50,'column drag');
  if (!localStorage.getItem('list-column-widths') ||
       Math.abs(nameWidth()-$('.entry .name-cell').getBoundingClientRect().width)>1)
    throw Error('Misaligned or unsaved columns');
  grip.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight'}));
  await until(() => nameWidth() > beforeWidth-50,'keyboard column resize');
  grip.dispatchEvent(new MouseEvent('dblclick'));
  await until(() => Math.abs(nameWidth()-beforeWidth)<1,'column reset');
  $('[data-filter="images"]').click();
  await until(
    () => count() === 1 && $('.filename').innerText.includes('高山.JPG'),
    'image filter',
  );
  $('[data-filter="documents"]').click();
  await until(
    () => count() === 1 && $('.filename').innerText.includes('文档.pdf'),
    'document filter',
  );
  $('[data-filter="all"]').click();
  await until(() => count() === 100, 'reset type filter');
  expectCalls('categories', []);
  $('.quick-save').focus();
  await sleep(200);
  if (getComputedStyle($('.quick')).opacity !== '1')
    throw Error('Quick actions inaccessible by keyboard');
  $('.quick-save').click();
  await until(() => ops.length > 0, 'quick save');
  expectCalls('quickSave', ['save']);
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
  await budgets();
  await notificationSettings();
  await transfers();
  document.title = 'OK ' + JSON.stringify(report);
}
async function budgets() {
  async function open() {
    $('button[title="偏好设置"]').click();
    await until(() => $('#channel-count'), 'general settings', true);
  }
  function edit(input, value) {
    input.value = value;
    input.dispatchEvent(new Event('input'));
  }
  async function save() {
    $('.preferences form .primary').click();
    await until(() => !$('.dialog') && !$('.busy'), 'settings saved');
  }
  await open();
  const channels = $('#channel-count');
  if (channels.value !== '5' || channels.min !== '3' || channels.max !== '16') throw Error('connection policy');
  edit(channels, '8');
  await until(() => $('#pool-help').innerText.includes('6 个文件') && $('.pool-status')?.innerText.includes('5'), 'live connection hint', true);
  await save();
  expectCalls('channelsOnly', ['general_settings','state']);
  if (JSON.stringify(settingsSaved) !== '{"channels":8}' || !$('.toast')?.innerText.includes('常规连接数已保存')) throw Error('connection save touched cache');
  await open();
  if ($('#channel-count').value !== '8') throw Error('setting not persisted');
  await save();
  expectCalls('unchangedSettings', []);
  await open();
  $('.reset-pool').click();
  await until(() => $('#channel-count').value === '5', 'reset', true);
  edit($('.preferences form input'), '1');
  await save();
  expectCalls('bothSettings', ['general_settings','cached','state']);
  if (settingsSaved.limit !== 1073741824 || settingsSaved.channels !== 5 || !$('.toast')?.innerText.includes('下次连接')) throw Error('combined budget save');
  await open();
  edit($('.preferences form input'), '2');
  await save();
  expectCalls('cacheOnly', ['general_settings','cached','state']);
  if (settingsSaved.limit !== 2147483648 || 'channels' in settingsSaved || !$('.toast')?.innerText.includes('缓存上限已更新')) throw Error('cache-only save');
}
async function notificationSettings() {
  async function open() {
    $('button[title="偏好设置"]').click();
    await until(() => $('.setting-tabs'), 'settings', true);
    $('.setting-tabs button:last-child').click();
    await until(() => $('.notice-option') && ops.includes('update_status'), 'notifications', true);
  }
  await open();
  expectCalls('openNotifications', ['update_status']);
  const toggles = () => Array.from(document.querySelectorAll('.notice-option'));
  const values = () => toggles().map(b => b.getAttribute('aria-checked')).join();
  if (values() !== 'true,false,false') throw Error('unexpected defaults');
  toggles()[1].click();
  $('.notice-tools button').click();
  await until(() => $('.toast')?.innerText.includes('已发送测试通知') && !$('.busy'), 'test notice',true);
  $('.release-info button').click();
  await until(() => $('.release-info .newer')?.innerText.includes('2.0.0') && !$('.busy'),'new version',true);
  $('.notice-tools button:last-child').click();
  await until(() => ops.includes('open_releases') && !$('.busy'), 'release link',true);
  await sleep(60);
  $('.preferences form:last-child .primary').click();
  await until(() => !$('.dialog'), 'saved');
  expectCalls('notifyAndCheck',['notification_test','check_update','open_releases','notification_settings']);
  await open();
  if (values() !== 'true,true,false' || notifications.updates) throw Error('preferences lost');
  toggles()[2].click();
  $('.preferences form:last-child .actions button').click();
  await until(() => !$('.dialog'), 'discarded changes');
  if (notifications.updates) throw Error('opted in without saving');
  expectCalls('cancelNotifications',['update_status']);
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
  await until(() => $('.folder-row .branch-toggle'), 'folder tree');
  expectCalls('writable', ['list', 'state']);
  const header = $('.headline');
  if (
    header.scrollWidth > header.clientWidth ||
    !button('.headline', '双向同步')
  )
    throw Error('Transfer toolbar clipped');
  const rootToggle = $('.branch-toggle');
  if (rootToggle.getAttribute('aria-expanded') !== 'false') throw Error('directory eagerly expanded');
  rootToggle.click();
  await until(() => count() === 100 && $('.tree-note button'), 'expand one level');
  expectCalls('treeExpand', ['list']);
  const oldName = data[0].name;
  data[0].name='newarrival.cpp';
  data[0].path='/work/'+data[0].name;
  await pollSignal();
  expectCalls('unchangedSignal',['folder_changes']);
  upstream++;
  await pollSignal();
  await until(()=>$('.entry .filename')?.innerText.includes('newarrival.cpp'),'refresh nested folder');
  if (rootToggle.getAttribute('aria-expanded')!=='true') throw Error('refresh closed the folder');
  expectCalls('automaticFolders',['folder_changes','list','list']);
  await pollFolders();
  await pollSignal();
  expectCalls('coalescedRefresh',['folder_changes']);
  data[0].name=oldName;
  data[0].path='/'+oldName;
  $('.tree-note button').click();
  await until(() => count() === 200, 'page expanded folder');
  rootToggle.click();
  await until(() => count() === 0 && !$('.tree-note'), 'collapse directory');
  expectCalls('treeCollapse', []);
  $('.folder-enter').click();
  await until(() => !$('.folder-row') && count() === 100, 'open folder');
  expectCalls('folder', ['list', 'state']);
  // Replacing a long navigation history previously left the synchronous
  // directory-tree observer reading an out-of-bounds entry.
  $('.profile').click();
  await until(() => button('.popup','Team'), 'space menu');
  button('.popup','Team').click();
  await until(() => spaceId==='2' && $('.folder-enter') && !$('.toast.error'), 'switch from subfolder');
  expectCalls('switchFromSubfolder',['space','list','state']);
  $('.folder-enter').click();
  await until(() => count() === 100, 'enter second space');
  expectCalls('reenter',['list','state']);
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
  if (pollStatus) throw Error('Auto task for a single file');
  await close();
  // Attach to a session in which an unrelated sibling task is already active.
  tasks = [copy(sibling)];
  $('button[title^="刷新"]').click();
  await until(
    () => pollStatus && $('.sync-task').innerText.includes('后台'),
    'background session',
  );
  expectCalls('attach', ['list', 'state']);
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
  if (!$('.opt-in').innerText.includes('后台继续'))
    throw Error('Background lifetime missing');
  await pollStatus();
  expectCalls('idleDuringPreview', []);
  toggle.click();
  await ready(() => button('.transfer', '同步并开启自动同步'), 'sync consent');
  button('.transfer', '同步并开启自动同步').click();
  await ready(
    () => pollStatus && $('.transfer .issues') && $('nav .sync-task'),
    'sync result',
  );
  expectCalls('sync', ['sync_apply', 'list', 'state']);
  await close();
  await pollStatus();
  expectCalls('idle', ['sync_status']);
  tasks[1].revision++;
  tasks[1].uploaded = 2;
  await pollStatus();
  expectCalls('changed', ['sync_status', 'list']);
  $('nav .sync-task').click();
  await ready(() => button('.tasks', '停止全部'), 'multiple tasks');
  if (
    document.querySelectorAll('.tasks article').length !== 2 ||
    !$('.tasks').innerText.includes('本机监听')
  )
    throw Error('Incomplete task list');
  $('.task details summary').click();
  await ready(
    () => $('.task details').innerText.includes('c.cpp'),
    'conflict details',
  );
  document.querySelectorAll('.task-review')[1].click();
  await ready(() => $('.moves input'), 'live task review');
  if (
    [...document.querySelectorAll('.moves input')].some((el) => el.checked) ||
    $('.opt-in')
  )
    throw Error('Unsafe move selection');
  if (
    !$('.moves').innerText.includes('NAS') ||
    !$('.moves').innerText.includes('本机')
  )
    throw Error('Missing sides');
  document.querySelectorAll('.moves input')[1].click();
  await ready(() => $('.move.selected'), 'review selection');
  $('.transfer .actions .primary').click();
  await ready(
    () =>
      $('.transfer .moves') &&
      !$('.move input') &&
      $('.transfer').innerText.includes('3 MiB'),
    'review result',
  );
  if (!$('.moves').innerText.includes('.pinedock-recycle-test-old'))
    throw Error('Missing recovery path');
  expectCalls('review', ['sync_review', 'sync_apply', 'list', 'state']);
  await close();
  $('nav .sync-task').click();
  await ready(() => button('.tasks', '停止全部'), 'return to tasks');
  tasks[0].revision++;
  tasks[0].active = false;
  tasks[0].error = '传输中断';
  await pollStatus();
  await ready(
    () =>
      $('.tasks').innerText.includes('传输中断') &&
      button('.tasks', '移除记录'),
    'task error',
  );
  expectCalls('failure', ['sync_status', 'list']);
  button('.tasks', '移除记录').click();
  await ready(
    () => tasks.length === 1 && !button('.tasks', '停止全部'),
    'stop one',
  );
  if (!pollStatus || tasks[0].id !== 'work') throw Error('Other task stopped');
  expectCalls('stopOne', ['sync_stop', 'state']);
  await close();
  // Add another task in place of the stopped sibling and exercise Stop All.
  tasks.push(copy(sibling));
  await pollStatus();
  expectCalls('second', ['sync_status', 'list']);
  $('nav .sync-task').click();
  await ready(() => button('.tasks', '停止全部'), 'stop all action');
  button('.tasks', '停止全部').click();
  await until(() => !$('.dialog') && !pollStatus && !tasks.length, 'stop all');
  expectCalls('stopAll', ['sync_stop', 'state']);
}
window.addEventListener('load', () =>
  exercise().catch((e) => {
    document.title = 'ERROR ' + e.message + ' ' + JSON.stringify(report);
  }),
);
