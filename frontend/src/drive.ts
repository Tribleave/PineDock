import { invoke } from '@tauri-apps/api/core';
import { computed, ref } from 'vue';

export type Section = 'all' | 'pins' | 'cache' | 'activity';
export type Modal =
  '' | 'login' | 'prefs' | 'preview' | 'clear' | 'mount' | 'evict' | 'transfer' | 'tasks';
export type FileItem = {
  name: string;
  path: string;
  rev: string;
  dir: boolean;
  size: number;
  mtime: number;
  pinned: boolean;
  cached: boolean;
  stale: boolean;
};
type Profile = { host: string; port: number; username: string; server_name: string };
export type SyncTask = {
  id: string;
  local: string;
  path: string;
  active: boolean;
  watching: boolean;
  incremental: boolean;
  last: number;
  uploaded: number;
  downloaded: number;
  moved?: number;
  savedBytes?: number;
  transferTime?: number;
  conflicts: number;
  issues: string[];
  error: string;
  revision: number;
};
export type SyncStatus = {
  tasks: SyncTask[];
  background: boolean;
};
export type Notifications = { alerts: boolean; summary: boolean; updates: boolean };
export type ReleaseInfo = {
  current: string;
  checked: number;
  checking: boolean;
  available: boolean;
  failed: boolean;
  message: string;
};
type State = SyncStatus & {
  notifications: Notifications;
  update: ReleaseInfo;
  demo: boolean;
  online: boolean;
  profile: string;
  mounted: boolean;
  writable?: boolean;
  mountpoint: string;
  mountReason?: string;
  hasSaved: boolean;
  last: Profile;
  spaces: { id: string; name: string }[];
  space: string;
  stats: { count: number; used: number; pinned: number; limit: number; untracked?: number };
  evictionEpoch?: number;
  activity: { time: string; message: string }[];
};
type Place = { section: Section; path: string };
type Preview = { kind: string; text?: string; url?: string; truncated: boolean };
type FileReply = Preview & {
  cancelled?: boolean;
  item?: FileItem & { removed?: boolean };
  stats?: State['stats'];
  refresh?: boolean;
  evictionEpoch?: number;
};
const start: Place = { section: 'all', path: '/' };
export const command = <T = unknown>(action: string, kw: object = {}) =>
  invoke<T>('perform', { action, kw });
export function bytes(size: number) {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
  let i = 0;
  while (size >= 1024 && i < units.length - 1) {
    size /= 1024;
    i++;
  }
  return Number(size.toFixed(1)) + ' ' + units[i];
}
export function stamp(t: number, full = false) {
  if (!t) return '—';
  const d = new Date(t * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return (
    [d.getFullYear(), pad(d.getMonth() + 1), pad(d.getDate())].join('-') +
    (full ? ' ' + pad(d.getHours()) + ':' + pad(d.getMinutes()) : '')
  );
}
export function useDrive() {
  const state = ref<State>(),
    entries = ref<FileItem[]>([]),
    active = ref<FileItem>(),
    preview = ref<Preview>();
  const history = ref<Place[]>([start]),
    index = ref(0),
    place = computed(() => history.value[index.value]);
  const busy = ref(''),
    toast = ref(''),
    error = ref(''),
    modal = ref<Modal>(''),
    query = ref(''),
    page = ref(1);
  const secret = ref({ password: '', otp: '' });
  const profile = ref<Profile>({ host: '', port: 6690, username: '', server_name: '' });
  const limit = ref(2),
    gib = 1024 ** 3;
  let timer: number | undefined;
  function notify(message: string) {
    window.clearTimeout(timer);
    toast.value = message;
    timer = window.setTimeout(() => (toast.value = ''), 3600);
  }
  function dialog(next: Modal = '') {
    modal.value = next;
    secret.value = { password: '', otp: '' };
    error.value = '';
    if (next === 'login' && state.value) profile.value = { ...state.value.last };
    if (next === 'prefs' && state.value) limit.value = state.value.stats.limit / gib;
    if (next !== 'preview') preview.value = undefined;
  }
  let generation = 0;
  async function run(label: string, task: () => Promise<void>) {
    if (busy.value) return;
    generation++;
    busy.value = label;
    error.value = '';
    toast.value = '';
    try {
      await task();
    } catch (e) {
      error.value = String(e);
    } finally {
      busy.value = '';
    }
  }
  async function update() {
    state.value = await command<State>('state');
  }
  async function load(where = place.value, refresh = false) {
    const { section, path } = where;
    let rows: FileItem[] = [];
    if (section !== 'activity') {
      const r =
        section === 'all'
          ? await command<{ entries: FileItem[] }>('list', { path, refresh })
          : await command<{ entries: FileItem[] }>('cached');
      rows = section === 'pins' ? r.entries.filter((e) => e.pinned) : r.entries;
    }
    entries.value = rows;
    await update();
  }
  // A background response must never replace a newer selection, login or file action.
  async function refreshAfterSync() {
    const current = generation;
    const { section, path } = place.value;
    if (section === 'all') {
      const result = await command<{ entries: FileItem[] }>('list', { path, refresh: true });
      if (generation === current) entries.value = result.entries;
    } else if (section === 'activity') {
      const result = await command<State>('state');
      if (generation === current && state.value) state.value.activity = result.activity;
    }
  }
  function resetView() {
    query.value = '';
    page.value = 1;
    document.querySelector('main')?.scrollTo(0, 0);
  }
  async function initial() {
    entries.value = [];
    history.value = [start];
    index.value = 0;
    resetView();
    try {
      await load();
    } catch (e) {
      // A saved offline profile can exist before the first successful listing.
      await update();
      throw e;
    }
  }
  function navigate(where: Place, target?: number) {
    return run('正在读取目录', async () => {
      await load(where);
      if (target !== undefined) index.value = target;
      else if (where.section !== place.value.section || where.path !== place.value.path) {
        history.value.splice(index.value + 1, Infinity, where);
        index.value++;
      }
      resetView();
    });
  }
  function refresh() {
    return run('正在刷新', async () => {
      await load(place.value, true);
      notify('已刷新');
    });
  }
  function switchTo(action: 'connect' | 'demo' | 'offline' | 'space', id?: string) {
    return run(action === 'connect' ? '正在验证并连接 NAS' : '正在切换空间', async () => {
      try {
        await command(
          action,
          action === 'connect'
            ? { ...profile.value, ...secret.value, port: Number(profile.value.port) }
            : action === 'space'
              ? { id }
              : {},
        );
      } finally {
        secret.value = { password: '', otp: '' };
      }
      dialog();
      await initial();
    });
  }
  function fileAction(
    action: 'save' | 'preview' | 'pin' | 'unpin' | 'evict',
    file: FileItem,
    confirmed = false,
  ) {
    if (busy.value) return;
    if (action === 'evict' && !confirmed) {
      active.value = file;
      dialog('evict');
      return;
    }
    return run(
      {
        save: '正在另存副本',
        preview: '正在读取文件',
        pin: '正在固定文件',
        unpin: '正在取消固定',
        evict: '正在释放空间',
      }[action],
      async () => {
        const res = await command<FileReply>(action, {
          path: file.path,
          rev: file.rev,
        });
        if (res.cancelled) return;
        if (action === 'preview') {
          dialog('preview');
          preview.value = res;
        } else {
          if (modal.value !== 'preview') dialog();
          notify(
            { save: '副本已保存', pin: '已固定到本机', unpin: '已取消固定', evict: '已移除本地副本' }[
              action
            ],
          );
        }
        const item = res.item;
        const matches = (row: FileItem) => row.path === file.path && row.rev === file.rev;
        active.value = item && matches(item) && !item.removed ? item : file;
        if (
          !item ||
          !matches(item) ||
          !state.value ||
          !res.stats ||
          res.refresh ||
          res.evictionEpoch !== state.value.evictionEpoch
        ) {
          await load();
          return;
        }
        state.value.stats = res.stats;
        const section = place.value.section;
        if (
          item.removed ||
          (section === 'pins' && !item.pinned) ||
          (section === 'cache' && !item.cached)
        ) {
          entries.value = entries.value.filter((row) => !matches(row));
        } else {
          // A preview can outlive the row it came from after a quota eviction.
          const row = entries.value.find(matches);
          if (row) Object.assign(row, item);
          else if (section !== 'all') await load();
        }
      },
    );
  }
  function setting(action: 'mount' | 'unmount' | 'limit' | 'release') {
    return run('正在更新', async () => {
      if (
        action === 'limit' &&
        (!Number.isFinite(limit.value) || limit.value <= 0 || limit.value > 1048576)
      )
        throw new Error('请输入有效的缓存容量。');
      const r = await command<{ bytes: number }>(
        action,
        action === 'limit' ? { limit: Math.round(limit.value * gib) } : {},
      );
      dialog();
      await load();
      notify(
        {
          mount: '已挂载到 ' + state.value?.mountpoint,
          unmount: '挂载已解除',
          limit: '缓存上限已更新',
          release: '已释放 ' + bytes(r.bytes || 0),
        }[action],
      );
    });
  }
  function saveNotifications(prefs: Notifications) {
    return run('正在保存通知偏好', async () => {
      const saved = await command<Notifications>('notification_settings', { ...prefs });
      if (state.value) state.value.notifications = saved;
      dialog();
      notify('已保存通知与更新设置');
    });
  }
  function check(action: 'notification_test' | 'check_update' | 'open_releases') {
    const labels = {
      notification_test: '正在发送测试通知',
      check_update: '正在检查 GitHub 正式版',
      open_releases: '正在打开发布页',
    };
    return run(labels[action], async () => {
      if (action === 'check_update') {
        const result = await command<ReleaseInfo>(action);
        if (state.value) state.value.update = result;
      } else {
        await command(action);
        if (action === 'notification_test') notify('已交给桌面通知服务，显示方式由系统设置决定');
      }
    });
  }
  return {
    state,
    entries,
    history,
    index,
    place,
    busy,
    toast,
    error,
    modal,
    profile,
    secret,
    limit,
    active,
    preview,
    query,
    page,
    init: () => run('正在打开文件库', initial),
    dialog,
    navigate,
    refresh,
    switchTo,
    fileAction,
    setting,
    check,
    saveNotifications,
    run,
    notify,
    load,
    update,
    refreshAfterSync,
  };
}
