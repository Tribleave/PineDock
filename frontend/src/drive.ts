import { t } from './i18n';
import { configure } from './i18n';
import { invoke } from '@tauri-apps/api/core';
import { computed, ref } from 'vue';

export type Section = 'all' | 'pins' | 'cache' | 'activity';
export type Modal =
  '' | 'login' | 'prefs' | 'preview' | 'clear' | 'mount' | 'evict' | 'transfer' | 'tasks' | 'item';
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
export function sameListing(a: FileItem[], b: FileItem[]) {
  return (
    a.length === b.length &&
    a.every((item, i) => {
      const n = b[i];
      return (
        item.path === n.path &&
        item.rev === n.rev &&
        item.dir === n.dir &&
        item.mtime === n.mtime &&
        item.size === n.size &&
        item.pinned === n.pinned &&
        item.cached === n.cached &&
        item.stale === n.stale
      );
    })
  );
}

type Profile = { host: string; port: number; username: string; server_name: string };
export type SyncTask = {
  space?: string;
  spaceName?: string;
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
export type FolderMode = 'mount' | 'lazy' | 'sync' | 'upload' | 'browse';
export type Link = {
  name: string;
  space: string;
  path: string;
  mode?: FolderMode;
  local?: string;
  automatic?: boolean;
};
export type Mapping = Link & { mode: FolderMode };
export type Location = { index: number; local?: string; mounted: boolean; pendingEdits?: number };
export type Space = {
  id: string;
  name: string;
  personal?: boolean;
  writable?: boolean;
  selected?: boolean;
};
export function spaceTitle(space: Space) {
  return space.personal ? t('我的文件') : space.name;
}
export type State = SyncStatus & {
  channels: number;
  channelPolicy: { min: number; max: number; default: number; reserved: number };
  activeChannels?: number;
  language?: string;
  systemLanguage?: string;
  canImport?: boolean;
  canRemember?: boolean;
  remembered?: boolean;
  restoring?: boolean;
  restoreIssue?: 'network' | 'keyring' | 'login' | 'identity';
  retryIn?: number;
  loginNotice?: string;
  importDrive?: boolean;
  openView?: 'login' | 'mount' | 'tasks';
  reference?: string;
  links: Link[];
  perFolder?: boolean;
  locations?: Location[];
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
  needsConnection?: boolean;
  last: Profile;
  spaces: Space[];
  space: string;
  stats: {
    total?: number;
    count: number;
    used: number;
    pinned: number;
    limit: number;
    untracked?: number;
  };
  evictionEpoch?: number;
  pendingEdits?: number;
  recoveryFolder?: string;
  historyFolder?: string;
  activity: { time: string; message: string }[];
};
type Place = { section: Section; path: string };
export type Pdf = { document: string; length: number; chunk: number; data: string };
type Preview = { kind: string; text?: string; url?: string; truncated: boolean } & Partial<Pdf>;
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
    directoryRev = ref(''),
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
  const channels = ref(0);
  const limit = ref(2),
    gib = 1024 ** 3;
  let timer: number | undefined;
  function notify(message: string) {
    window.clearTimeout(timer);
    toast.value = message;
    timer = window.setTimeout(() => (toast.value = ''), 3600);
  }
  function dialog(next: Modal = '') {
    if (next === 'login' && state.value && waiting(state.value)) {
      void command('cancel_restore')
        .then(update)
        .catch(() => {});
    }
    modal.value = next;
    error.value = '';
    if (next === 'prefs' && state.value) channels.value = state.value.channels;
    if (next === 'prefs' && state.value) limit.value = state.value.stats.limit / gib;
    if (next !== 'preview') preview.value = undefined;
    // Saves can happen entirely outside this UI, e.g. from a terminal.
    const current = state.value;
    if (next === 'mount' && current?.perFolder) {
      void command<State>('state')
        .then((latest) => {
          if (state.value !== current || modal.value !== 'mount') return;
          current.pendingEdits = latest.pendingEdits;
          current.locations = latest.locations;
          current.historyFolder = latest.historyFolder;
          current.recoveryFolder = latest.recoveryFolder;
        })
        .catch(() => {});
    }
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
  function recoveryUpdated(next: State) {
    const previous = state.value;
    state.value = next;
    if ((previous?.pendingEdits || 0) > (next.pendingEdits || 0)) {
      if (next.loginNotice && !next.pendingEdits) error.value = next.loginNotice;
      else notify(t('草稿已归档'));
    }
  }
  async function update() {
    state.value = await command<State>('state');
    configure(state.value.language, state.value.systemLanguage);
  }
  async function load(where = place.value, refresh = false) {
    const { section, path } = where;
    let rows: FileItem[] = [];
    let dirRev = '';
    if (section !== 'activity') {
      const r: { entries: FileItem[]; directoryRev?: string } =
        section === 'all'
          ? await command<{ entries: FileItem[] }>('list', { path, refresh })
          : await command<{ entries: FileItem[] }>('cached');
      dirRev = r.directoryRev || '';
      rows = section === 'pins' ? r.entries.filter((e) => e.pinned) : r.entries;
    }
    entries.value = rows;
    directoryRev.value = dirRev;
    await update();
  }
  // A background response must never replace a newer selection, login or file action.
  let refreshId = 0;
  let expanded: ((valid: () => boolean, all?: boolean) => Promise<void>) | undefined;
  function attachTree(callback: NonNullable<typeof expanded>) {
    expanded = callback;
  }
  async function refreshAfterSync(all = false) {
    const id = ++refreshId;
    const current = generation;
    const { section, path } = place.value;
    if (section === 'all') {
      const result = await command<{ entries: FileItem[]; directoryRev?: string }>('list', {
        path,
        refresh: true,
      });
      const valid = () =>
        generation === current && refreshId === id && place.value.path === path && !modal.value;
      if (!valid()) return false;
      directoryRev.value = result.directoryRev || '';
      if (!sameListing(entries.value, result.entries)) entries.value = result.entries;
      await expanded?.(valid, all);
      return valid();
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
  function waiting(s: State) {
    return !s.online && (s.restoring || s.restoreIssue === 'network' || s.restoreIssue === 'keyring');
  }
  // Backoff lives in the service. An idle UI only asks for local state, never
  // tries a password or starts a second restore on its own.
  let checkingRestore = false;
  async function checkRestore(manual = false) {
    const before = state.value;
    if (!before || !waiting(before) || busy.value || modal.value || checkingRestore) return;
    if (!manual && !before.restoring && before.restoreIssue !== 'network') return;
    checkingRestore = true;
    const current = generation;
    try {
      if (manual) await command('retry_restore').catch(() => {});
      const next = await command<State>('state');
      if (current !== generation || state.value !== before || modal.value) return;
      state.value = next;
      if (next.online) {
        error.value = next.loginNotice || '';
        await refreshAfterSync(true);
      }
    } catch (e) {
      if (manual && generation === current) error.value = String(e);
    } finally {
      checkingRestore = false;
    }
  }
  async function initial(startup = false) {
    entries.value = [];
    // Synchronous tree watchers read the current place during both mutations.
    index.value = 0;
    history.value = [start];
    resetView();
    try {
      // Preserve the one-shot window intent across reconnect polling.
      const first = startup ? await command<State>('state') : undefined;
      let restored = first;
      // Let a fast local restore finish without flashing the offline view.
      // A slow connection must not block the window or show a login prompt.
      for (let i = 0; i < 3 && restored?.restoring; i++) {
        await new Promise((resolve) => window.setTimeout(resolve, 200));
        restored = await command<State>('state');
      }
      if (restored && (restored.restoring || (waiting(restored) && restored.needsConnection))) {
        state.value = restored;
        configure(restored.language, restored.systemLanguage);
      } else await load();
      if (state.value && first?.importDrive) state.value.importDrive = true;
      if (first?.openView) dialog(first.openView);
      else if (startup && state.value?.remembered && !state.value.online && !waiting(state.value))
        dialog('login');
      if (state.value?.loginNotice && !waiting(state.value) && (startup || state.value.online))
        error.value = state.value.loginNotice;
    } catch (e) {
      // A saved offline profile can exist before the first successful listing.
      await update();
      if (state.value && waiting(state.value)) return;
      if (
        startup &&
        state.value?.hasSaved &&
        (state.value.needsConnection || (state.value.remembered && !state.value.online))
      ) {
        dialog('login');
        return;
      }
      throw e;
    }
  }
  function navigate(where: Place, target?: number) {
    return run(t('正在读取目录'), async () => {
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
    return run(t('正在刷新'), async () => {
      if (place.value.section === 'all') {
        await refreshAfterSync(true);
        await update();
      } else await load(place.value, true);
      notify(t('已刷新'));
    });
  }
  function switchTo(action: 'offline' | 'space', id?: string) {
    return run(t('正在切换空间'), async () => {
      await command(action, action === 'space' ? { id } : {});
      dialog();
      await initial();
    });
  }
  function connected() {
    dialog();
    return run(t('正在打开文件库'), initial);
  }
  function saveLinks(links: Link[]) {
    return run(t('正在保存挂载目录'), async () => {
      await command('links_save', { links });
      await update();
      notify(t('已保存挂载目录'));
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
        save: t('正在另存副本'),
        preview: t('正在读取文件'),
        pin: t('正在固定文件'),
        unpin: t('正在取消固定'),
        evict: t('正在释放空间'),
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
            {
              save: t('副本已保存'),
              pin: t('已固定到本机'),
              unpin: t('已取消固定'),
              evict: t('已移除本地副本'),
            }[action],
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
          else if (section === 'all') Object.assign(file, item);
          else await load();
        }
      },
    );
  }
  function saveGeneral() {
    return run(t('正在更新'), async () => {
      const current = state.value;
      if (!current) return;
      const { min, max } = current.channelPolicy;
      if (!Number.isInteger(channels.value) || channels.value < min || channels.value > max)
        throw t('常规连接数应在 3 到 16 之间。');
      const budget = Math.round(limit.value * gib);
      if (!Number.isFinite(budget) || budget < 1 || limit.value > 1048576)
        throw t('请输入有效的缓存容量。');

      const cacheChanged = budget !== current.stats.limit;
      const poolChanged = channels.value !== current.channels;
      if (!cacheChanged && !poolChanged) return dialog();
      await command('general_settings', {
        ...(poolChanged ? { channels: channels.value } : {}),
        ...(cacheChanged ? { limit: budget } : {}),
      });
      dialog();
      // A connection change does not invalidate a directory or evict a file.
      if (cacheChanged) await load();
      else await update();
      notify(
        poolChanged
          ? cacheChanged
            ? t('缓存上限已更新，常规连接数将在下次连接时生效。')
            : t('常规连接数已保存，下次连接生效')
          : t('缓存上限已更新'),
      );
    });
  }
  function toggleFolder(action: 'mount' | 'unmount', folder?: number) {
    return run(t('正在更新'), async () => {
      try {
        await command(action, folder === undefined ? {} : { folder });
      } finally {
        await update();
      }
    });
  }
  function setting(action: 'mount' | 'unmount' | 'release') {
    return run(t('正在更新'), async () => {
      const r = await command<{ bytes: number }>(action);
      dialog();
      await load();
      notify(
        {
          mount: t('已挂载到 ') + state.value?.mountpoint,
          unmount: t('挂载已解除'),
          release: t('已释放 ') + bytes(r.bytes || 0),
        }[action],
      );
    });
  }
  function rememberSession(enabled: boolean) {
    return run(t('正在更新'), async () => {
      try {
        await command('remember_session', { enabled });
      } finally {
        await update();
      }
    });
  }
  function saveNotifications(prefs: Notifications) {
    return run(t('正在保存通知偏好'), async () => {
      const saved = await command<Notifications>('notification_settings', { ...prefs });
      if (state.value) state.value.notifications = saved;
      dialog();
      notify(t('已保存通知与更新设置'));
    });
  }
  function check(action: 'notification_test' | 'check_update' | 'open_releases') {
    const labels = {
      notification_test: t('正在发送测试通知'),
      check_update: t('正在检查 GitHub 正式版'),
      open_releases: t('正在打开发布页'),
    };
    return run(labels[action], async () => {
      if (action === 'check_update') {
        const result = await command<ReleaseInfo>(action);
        if (state.value) state.value.update = result;
      } else {
        await command(action);
        if (action === 'notification_test') notify(t('已发送测试通知'));
      }
    });
  }
  return {
    state,
    entries,
    directoryRev,
    history,
    index,
    place,
    busy,
    toast,
    error,
    modal,
    channels,
    connected,
    waiting,
    checkRestore,
    recoveryUpdated,
    saveLinks,
    limit,
    active,
    preview,
    query,
    page,
    init: () => run(t('正在打开文件库'), () => initial(true)),
    dialog,
    navigate,
    refresh,
    switchTo,
    fileAction,
    saveGeneral,
    setting,
    toggleFolder,
    check,
    saveNotifications,
    rememberSession,
    run,
    notify,
    load,
    update,
    refreshAfterSync,
    attachTree,
  };
}
