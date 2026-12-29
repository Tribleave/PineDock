<script setup lang="ts">
import { t, locale } from './i18n';
import { ref, computed, onMounted, onBeforeUnmount, watch, nextTick } from 'vue';
import {
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronsUpDown,
  Check,
  Cloud,
  Clock3,
  CloudCheck,
  Home,
  HardDrive,
  History,
  Search,
  Pin,
  PinOff,
  Plus,
  RefreshCw,
  Settings2,
  List,
  LayoutGrid,
  LockKeyhole,
  Ellipsis,
  Eye,
  X,
  Download,
  Folder,
  FolderOpen,
  Server,
  Trash2,
  Sun,
  Moon,
  LoaderCircle,
  WifiOff,
  Info,
  ArrowDownUp,
  ArrowLeftRight,
  Upload,
  PanelLeft,
  FileBox,
  FolderTree,
  Archive,
  Database,
} from '@lucide/vue';
import logo from '../../assets/pinedock.svg';
import { useColumns } from './columns';
import { pageSize, useTree } from './tree';
import TreeNotice from './TreeNotice.vue';
import PdfReader from './PdfReader.vue';
import ConnectView from './ConnectView.vue';
import MountDialog from './MountDialog.vue';
import { useDrive, command, spaceTitle, stamp, bytes, type Section, type FileItem } from './drive';
import { categories, kind, type Category } from './filetypes';
import PreferencesDialog from './PreferencesDialog.vue';
import TransferDialog from './TransferDialog.vue';
import TaskDialog from './TaskDialog.vue';
import { useTransfers } from './transfers';
const drive = useDrive();
const {
  state,
  entries,
  history,
  index,
  place,
  busy,
  toast,
  error,
  modal,
  channels,
  limit,
  active,
  preview,
  query,
  page,
  init,
  dialog,
  navigate,
  refresh,
  switchTo,
  fileAction,
  setting,
} = drive;
const {
  panel,
  writable,
  tasks,
  activeCount,
  attention,
  stale,
  choose,
  syncFolder,
  scan,
  cancelScan,
  review,
  apply,
  stop,
} = useTransfers(drive);
const sections = computed(
  () =>
    [
      { id: 'all', title: t('全部文件'), icon: FolderOpen },
      { id: 'pins', title: t('已固定'), icon: Pin },
      { id: 'cache', title: t('本机缓存'), icon: HardDrive },
      { id: 'activity', title: t('活动记录'), icon: History },
    ] as const,
);
const term = ref<HTMLInputElement>();
const layout = ref(localStorage.getItem('layout') === 'grid' ? 'grid' : 'list');
const night = ref(localStorage.getItem('night') === 'true');
const collapsed = ref(false);
const compactScreen = window.matchMedia('(max-width: 760px)');
const compact = ref(compactScreen.matches);
const drawer = ref(false);
const toggle = ref<HTMLButtonElement>();
const profile = ref<HTMLButtonElement>();
function resize() {
  compact.value = compactScreen.matches;
  drawer.value = false;
  menu.value = '';
}
function closeDrawer() {
  if (!drawer.value) return;
  drawer.value = false;
  nextTick(() => toggle.value?.focus());
}
function toggleNavigation() {
  if (!compact.value) collapsed.value = !collapsed.value;
  else if (drawer.value) closeDrawer();
  else {
    drawer.value = true;
    nextTick(() => profile.value?.focus());
  }
}
watch(layout, (v) => localStorage.setItem('layout', v));
watch(night, (v) => localStorage.setItem('night', String(v)));
const onboarding = computed(
  () =>
    state.value &&
    (modal.value === 'login' ||
      (state.value.hasSaved === false && !state.value.demo && !state.value.online)),
);
const menu = ref(''),
  pos = ref({ left: '', top: '' }),
  chosen = ref<FileItem>();
type Order = 'name' | 'size' | 'mtime';
const orders = computed(() => ({ name: t('名称'), size: t('大小'), mtime: t('修改时间') }));
const sort = ref<Order>('mtime'),
  asc = ref(false);
function order(key: Order) {
  asc.value = sort.value === key ? !asc.value : key === 'name';
  sort.value = key;
}
const path = computed(() => place.value.path),
  tab = computed(() => place.value.section);
const title = computed(() =>
  path.value === '/'
    ? sections.value.find((x) => x.id === tab.value)?.title
    : path.value.split('/').pop(),
);
const currentSpace = computed(() => {
  const space = state.value?.spaces.find((s) => s.id === state.value?.space);
  return space && spaceTitle(space);
});
const crumbs = computed(() => path.value.split('/').filter(Boolean));
const percent = computed(() =>
  state.value
    ? Math.min(
        100,
        (100 * (state.value.stats.total ?? state.value.stats.used)) / state.value.stats.limit,
      )
    : 0,
);
const filtered = computed(() =>
  entries.value.filter((x) =>
    x.name.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase()),
  ),
);
const category = ref<Category>('all');
const grouped = computed(() => {
  const groups = new Map<Category, FileItem[]>([['all', []]]);
  for (const file of filtered.value) {
    if (file.dir) continue;
    const group = kind(file)[2];
    groups.get('all')!.push(file);
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group)!.push(file);
  }
  return groups;
});
const filters = computed(() =>
  (Object.keys(categories) as Category[]).filter(
    (id) => id === category.value || id === 'all' || grouped.value.has(id),
  ),
);
watch([path, tab, () => state.value?.space, () => state.value?.profile], () => {
  category.value = 'all';
});
watch(category, () => {
  page.value = 1;
  menu.value = '';
});
const collator = computed(() => new Intl.Collator(locale.value, { numeric: true }));
function compare(a: FileItem, b: FileItem) {
  if (a.dir !== b.dir) return a.dir ? -1 : 1;
  if (a.dir && sort.value !== 'name') return collator.value.compare(a.name, b.name);
  const key = sort.value;
  return (
    (asc.value ? 1 : -1) * (key === 'name' ? collator.value.compare(a.name, b.name) : a[key] - b[key])
  );
}
const {
  header: columnHeader,
  style: columnStyle,
  sizes: columnSizes,
  active: resizing,
  start: startResize,
  keydown: resizeKey,
  reset: resetWidths,
} = useColumns();
const headers = computed(
  () =>
    [
      { label: orders.value.name, key: 'name' },
      { label: t('状态'), key: undefined },
      { label: orders.value.size, key: 'size' },
      { label: orders.value.mtime, key: 'mtime' },
    ] as const,
);
const files = computed(() => grouped.value.get(category.value) ?? []);
const folders = computed(() =>
  category.value === 'all' ? filtered.value.filter((row) => row.dir) : [],
);
const roots = computed(() => [...folders.value, ...files.value].sort(compare));
const tree = useTree(() => roots.value.slice(0, page.value * pageSize), compare);
const treeRows = tree.rows;
drive.attachTree(tree.refreshExpanded);
watch(entries, (rows, old) => tree.prune(old, rows), { flush: 'sync' });
let checkTimer: number | undefined;
let signalTimer: number | undefined;
let checking = false;
let readingSignal = false;
let lastCheck = 0;
let lastSignal = 0;
let revision = 0;
let watching = false;
function visibleLibrary() {
  return (
    !document.hidden &&
    state.value?.online &&
    !state.value.demo &&
    !modal.value &&
    !busy.value &&
    tab.value === 'all'
  );
}
watch(
  [() => state.value?.space, () => state.value?.profile, () => state.value?.online],
  () => {
    revision = lastCheck = lastSignal = 0;
    watching = false;
  },
  { flush: 'sync' },
);
async function checkFolders(reason?: Event | 'signal' | 'timer') {
  if (checking || !visibleLibrary()) return false;
  const age = Date.now() - lastCheck;
  if (age < 2500 || (reason === 'timer' && watching && Date.now() - lastSignal < 5000 && age < 120000))
    return false;
  checking = true;
  lastCheck = Date.now();
  try {
    return await drive.refreshAfterSync(reason === 'signal');
  } catch {
    // A temporary disconnect should not empty the visible tree.
    return false;
  } finally {
    checking = false;
  }
}
// This asks the local daemon for a counter, never the NAS. Only a change
// re-reads the open tree. Leave the counter pending when a dialog intervenes.
async function readSignal() {
  const current = state.value;
  if (readingSignal || !current || !visibleLibrary()) return;
  readingSignal = true;
  try {
    const next = await command<{ space: string; revision: number; watching: boolean }>('folder_changes');
    if (current !== state.value || next.space !== current.space) return;
    watching = next.watching;
    lastSignal = Date.now();
    if (revision !== next.revision && (await checkFolders('signal')) && current === state.value)
      revision = next.revision;
  } catch {
    watching = false;
  } finally {
    readingSignal = false;
  }
}
watch(
  [layout, query, category, tab, path, () => state.value?.space, () => state.value?.profile],
  tree.clear,
  { flush: 'sync' },
);
function browseTree(e: KeyboardEvent) {
  if (
    !['ArrowUp', 'ArrowDown', 'ArrowRight', 'ArrowLeft'].includes(e.key) ||
    e.altKey ||
    e.ctrlKey ||
    e.metaKey
  )
    return;
  const current = e.target as HTMLElement;
  if (!current.matches('.branch-toggle, .filename')) return;
  const rows = Array.from(
    (e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('.branch-toggle, .filename'),
  );
  const i = rows.indexOf(current);
  if (i < 0) return;
  const expanded = current.getAttribute('aria-expanded');
  const level = Number(current.dataset.level);
  e.preventDefault();
  if (e.key === 'ArrowUp') rows[i - 1]?.focus();
  else if (e.key === 'ArrowDown') rows[i + 1]?.focus();
  else if (e.key === 'ArrowRight') {
    if (expanded === 'false') current.click();
    else if (Number(rows[i + 1]?.dataset.level) > level) rows[i + 1]?.focus();
  } else if (expanded === 'true') current.click();
  else if (level > 0)
    rows
      .slice(0, i)
      .reverse()
      .find((n) => Number(n.dataset.level) === level - 1)
      ?.focus();
}
const logs = computed(
  () =>
    state.value?.activity.filter((a) => a.message.toLowerCase().includes(query.value.toLowerCase())) ||
    [],
);
watch([query, path, tab], () => {
  page.value = 1;
});
const status = (f: FileItem) =>
  f.stale ? t('旧版副本') : f.pinned ? t('已固定') : f.cached ? t('已缓存') : t('按需读取');
const statusHelp = (f: FileItem) =>
  f.stale || (!state.value?.online && !f.cached)
    ? status(f)
    : status(f) + ' · ' + (f.pinned ? t('取消固定') : t('固定到本机'));
function section(s: Section) {
  closeDrawer();
  return navigate({ section: s, path: '/' });
}
const enter = (p: string) => navigate({ section: 'all', path: p });
const togglePin = (f: FileItem) => fileAction(f.pinned ? 'unpin' : 'pin', f);
function popup(e: MouseEvent, which: string, f?: FileItem) {
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
  const x = e.type === 'contextmenu' ? e.clientX : which === 'spaces' ? r.left : r.right - 200;
  const y = e.type === 'contextmenu' ? e.clientY : r.bottom + 6;
  chosen.value = f;
  pos.value = {
    left: Math.max(10, Math.min(x, innerWidth - 232)) + 'px',
    top: Math.max(8, Math.min(innerHeight - (which === 'spaces' ? 350 : 213), y)) + 'px',
  };
  menu.value = menu.value === which && which !== 'file' ? '' : which;
}
function keys(e: KeyboardEvent) {
  if (onboarding.value) return;
  if (e.key === 'Escape') {
    if (menu.value) menu.value = '';
    else if (drawer.value) closeDrawer();
    else if (modal.value && !busy.value) dialog();
    else {
      error.value = '';
      query.value = '';
      term.value?.blur();
    }
    return;
  }
  if (modal.value || drawer.value) return;
  if (e.ctrlKey && e.key.toLowerCase() === 'k') {
    e.preventDefault();
    term.value?.select();
  }
  if (e.ctrlKey && e.key.toLowerCase() === 'r') {
    e.preventDefault();
    refresh();
  }
  if (e.altKey && ['ArrowLeft', 'ArrowRight'].includes(e.key)) {
    e.preventDefault();
    const i = index.value + (e.key === 'ArrowLeft' ? -1 : 1);
    if (history.value[i]) navigate(history.value[i], i);
  }
}
watch(modal, async (m) => {
  if (m) drawer.value = false;
  menu.value = '';
  await nextTick();
  if (m && m !== 'login') document.querySelector<HTMLElement>('.dialog .close')?.focus();
});
onMounted(() => {
  init();
  signalTimer = window.setInterval(readSignal, 1500);
  checkTimer = window.setInterval(() => checkFolders('timer'), 20000);
  window.addEventListener('focus', checkFolders);
  document.addEventListener('visibilitychange', checkFolders);
  document.addEventListener('keydown', keys);
  compactScreen.addEventListener('change', resize);
});
onBeforeUnmount(() => {
  window.clearInterval(checkTimer);
  window.clearInterval(signalTimer);
  window.removeEventListener('focus', checkFolders);
  document.removeEventListener('visibilitychange', checkFolders);
  document.removeEventListener('keydown', keys);
  compactScreen.removeEventListener('change', resize);
});
</script>

<template>
  <div
    class="app"
    :class="{ night, collapsed: collapsed && !compact, compact }"
    @click="menu = ''"
    @contextmenu.prevent
  >
    <ConnectView
      v-if="onboarding && state"
      :state="state"
      v-model:night="night"
      @done="drive.connected"
      @close="dialog()"
    />
    <div class="shell" v-else-if="state" :inert="!!modal || !!busy">
      <div v-if="drawer" class="drawer-shade" @click="closeDrawer"></div>
      <aside id="navigation" v-show="!compact || drawer">
        <div class="brand">
          <img :src="logo" alt="" /><b>PineDock</b>
          <button v-if="compact" class="icon" @click="closeDrawer" :aria-label="t('关闭')"><X /></button>
        </div>
        <button
          ref="profile"
          class="profile"
          :title="
            t('切换空间') +
            ' · ' +
            (state.demo
              ? t('本地示例')
              : !state.online
                ? t('离线浏览')
                : writable
                  ? state.background
                    ? t('后台 · 读写')
                    : t('在线 · 读写')
                  : t('在线 · 只读'))
          "
          @click.stop="popup($event, 'spaces')"
        >
          <span class="server"><Server /><i :class="{ offline: !state.online }"></i></span>
          <span class="cut"
            ><b>{{ state.profile }}</b
            ><small>{{ currentSpace || state.profile }}</small></span
          >
          <ChevronsUpDown />
        </button>
        <div class="caption">{{ t('文件库') }}</div>
        <nav>
          <button
            v-for="item in sections"
            :key="item.id"
            :title="item.title"
            :class="{ current: tab === item.id }"
            @click="section(item.id)"
          >
            <component :is="item.icon" /><span>{{ item.title }}</span>
          </button>
          <button
            v-if="writable || tasks.length"
            class="sync-task"
            :class="{ attention: attention || stale }"
            :title="t('查看和管理同步任务')"
            @click="dialog('tasks')"
          >
            <ArrowLeftRight /><span
              >{{ t('同步任务')
              }}<small>{{
                stale
                  ? t('状态暂不可用')
                  : attention
                    ? t('{0} 个任务需检查', attention)
                    : state.background
                      ? t('{0} 个后台任务', activeCount)
                      : t('{0} 个前台任务', activeCount)
              }}</small></span
            >
          </button>
        </nav>
        <div class="spacer"></div>
        <button class="quota" :title="t('缓存设置')" @click="dialog('prefs')">
          <div><Database />{{ t('总缓存') }}<ChevronRight /></div>
          <div class="track">
            <i
              :style="{
                width: Math.max(percent, (state.stats.total ?? state.stats.used) ? 1.5 : 0) + '%',
              }"
            ></i>
          </div>
          <p>
            <b>{{ bytes(state.stats.total ?? state.stats.used) }}</b> / {{ bytes(state.stats.limit) }}
          </p>
        </button>
        <div class="foot">
          <button :title="t('偏好设置')" @click="dialog('prefs')">
            <Settings2 /><span>{{ t('偏好设置') }}</span></button
          ><button :title="night ? t('切换浅色') : t('切换深色')" @click="night = !night">
            <component :is="night ? Sun : Moon" />
          </button>
        </div>
      </aside>
      <section class="desk" :inert="drawer">
        <header>
          <button
            class="icon toggle"
            ref="toggle"
            aria-controls="navigation"
            :aria-expanded="compact ? drawer : !collapsed"
            @click="toggleNavigation"
            :title="t('切换侧栏')"
          >
            <PanelLeft />
          </button>
          <button
            class="icon"
            :disabled="index === 0"
            @click="navigate(history[index - 1], index - 1)"
            :title="t('后退 (Alt+←)')"
          >
            <ChevronLeft />
          </button>
          <button
            class="icon"
            :disabled="index === history.length - 1"
            @click="navigate(history[index + 1], index + 1)"
            :title="t('前进 (Alt+→)')"
          >
            <ChevronRight />
          </button>
          <div class="divider"></div>
          <div class="crumbs">
            <button class="crumb" :title="t('根目录')" @click="section('all')">
              <Home /><span class="cut">{{ currentSpace }}</span>
            </button>
            <template v-if="crumbs.length > 2"
              ><ChevronRight /><button @click.stop="popup($event, 'crumbs')"><Ellipsis /></button
            ></template>
            <template v-for="(c, i) in crumbs" :key="i"
              ><template v-if="i >= crumbs.length - 2">
                <ChevronRight /><button
                  class="cut"
                  @click="enter('/' + crumbs.slice(0, i + 1).join('/'))"
                >
                  {{ c }}
                </button>
              </template></template
            >
            <template v-if="tab !== 'all'"
              ><ChevronRight /><span>{{ title }}</span></template
            >
          </div>
          <label class="search"
            ><Search /><input
              type="search"
              v-model="query"
              ref="term"
              :placeholder="tab === 'all' ? t('搜索当前目录') : t('搜索') + title"
              :aria-label="t('搜索')"
            /><kbd v-if="!query">Ctrl K</kbd></label
          >
          <button class="icon" @click="refresh" :title="t('刷新 (Ctrl+R)')"><RefreshCw /></button>
        </header>
        <div v-if="scan" class="folder-scan">
          <LoaderCircle class="rotating" />
          <span role="status">{{
            t(
              '全量对比 · 本机 {0} · NAS {1} · 已核对 {2}',
              scan.localCount,
              scan.remoteCount,
              scan.compared,
            )
          }}</span>
          <button type="button" class="btn" @click="cancelScan">{{ t('取消扫描') }}</button>
        </div>
        <main @scroll="menu = ''">
          <div class="headline">
            <h1 class="cut" :title="title">{{ title }}</h1>
            <span v-if="!writable" class="readonly" role="img" :title="t('只读')" :aria-label="t('只读')"
              ><LockKeyhole
            /></span>
            <div class="spacer"></div>
            <button
              class="btn"
              v-if="tab === 'cache'"
              :disabled="state.stats.used <= state.stats.pinned"
              @click="dialog('clear')"
            >
              <Trash2 />{{ t('清理缓存') }}
            </button>
            <template v-else-if="state.perFolder || (!state.demo && state.links.length)">
              <button class="btn" @click="dialog('mount')"><HardDrive />{{ t('文件夹设置') }}</button>
              <button
                v-if="writable && tab === 'all'"
                class="btn primary"
                @click="choose('upload')"
                :title="t('将文件上传到当前目录')"
              >
                <Upload />{{ t('上传文件') }}
              </button>
              <button v-else-if="!state.online" class="btn primary" @click="dialog('login')">
                <Plus />{{ t('重新连接') }}
              </button>
            </template>
            <template v-else-if="writable && tab === 'all'">
              <button class="btn" @click="dialog('mount')" :title="t('只读挂载')">
                <HardDrive />{{ state.mounted ? t('已挂载') : t('只读挂载') }}
              </button>
              <button
                class="btn"
                @click="choose('sync')"
                :title="t('选择一个本地目录，与当前目录双向同步')"
              >
                <ArrowLeftRight />{{ t('双向同步') }}
              </button>
              <button class="btn primary" @click="choose('upload')" :title="t('将文件上传到当前目录')">
                <Upload />{{ t('上传文件') }}
              </button>
            </template>
            <template v-else>
              <button class="btn" @click="dialog('mount')"><HardDrive />{{ t('文件夹设置') }}</button>
              <button class="btn primary" @click="dialog('login')">
                <Plus />{{ state.demo ? t('连接 NAS') : state.online ? t('切换连接') : t('重新连接') }}
              </button>
            </template>
          </div>
          <div class="info" v-if="!state.online"><WifiOff />{{ t('离线模式') }}</div>
          <div class="info" v-if="tab === 'cache'">
            <Database />{{
              t(
                '{0} 个文件，占用 {1}。清理时保留已固定的 {2}。',
                state.stats.count,
                bytes(state.stats.used),
                bytes(state.stats.pinned),
              )
            }}
          </div>
          <div class="info" v-if="tab === 'cache' && state.stats.untracked">
            <Info />{{ t('未计入缓存的文件 · {0}', bytes(state.stats.untracked)) }}
          </div>
          <template v-if="tab === 'activity'">
            <div v-for="(log, i) in logs" :key="i" class="event">
              <Clock3 /><time>{{ log.time }}</time
              ><span>{{ log.message }}</span>
            </div>
            <div class="empty" v-if="!logs.length"><History />{{ t('没有匹配的活动') }}</div>
          </template>
          <template v-else>
            <section
              v-if="filtered.length || category !== 'all'"
              class="file-section"
              :style="columnStyle"
              :class="{ resizing: resizing >= 0 }"
            >
              <div class="toolbar">
                <h2>
                  <template v-if="folders.length"
                    >{{ t('文件夹') }} <span>{{ folders.length }}</span></template
                  >
                  <template v-if="files.length || !folders.length"
                    >{{ tab === 'all' ? t('文件') : t('文件列表') }}
                    <span>{{ files.length }}</span></template
                  >
                </h2>
                <div
                  v-if="filters.length > 2 || category !== 'all'"
                  class="categories"
                  role="group"
                  :aria-label="t('按文件类型筛选')"
                >
                  <button
                    v-for="id in filters"
                    :key="id"
                    :data-filter="id"
                    :title="t(categories[id]) + ' · ' + (grouped.get(id)?.length ?? 0) + t(' 个文件')"
                    :aria-pressed="category === id"
                    @click="category = id"
                  >
                    {{ t(categories[id]) }}
                    <span v-if="id !== 'all'">{{ grouped.get(id)?.length ?? 0 }}</span>
                  </button>
                </div>
                <div class="spacer"></div>
                <button class="sort" @click.stop="popup($event, 'sort')">
                  <ArrowDownUp />{{ orders[sort] }}<ChevronDown />
                </button>
                <div class="layouts">
                  <button
                    :title="t('列表视图')"
                    :class="{ selected: layout === 'list' }"
                    @click="layout = 'list'"
                  >
                    <List /></button
                  ><button
                    :title="t('网格视图')"
                    :class="{ selected: layout === 'grid' }"
                    @click="layout = 'grid'"
                  >
                    <LayoutGrid />
                  </button>
                </div>
              </div>
              <div class="empty filter-empty" v-if="!roots.length">
                <Search /><b>{{ t('没有匹配的文件 · {0}', t(categories[category])) }}</b>
                <button class="btn" @click="category = 'all'">{{ t('显示全部类型') }}</button>
              </div>
              <div ref="columnHeader" class="row columns" v-if="layout === 'list' && roots.length">
                <div class="col-label" v-for="(col, i) in headers" :key="i">
                  <button v-if="col.key" @click="order(col.key)">
                    {{ col.label }}<component v-if="sort === col.key" :is="asc ? ArrowUp : ArrowDown" />
                  </button>
                  <span v-else>{{ col.label }}</span>
                  <span
                    v-if="i < 3"
                    role="separator"
                    aria-orientation="vertical"
                    tabindex="0"
                    class="resize-handle"
                    :class="{ dragging: resizing === i }"
                    :aria-label="t('调整{0}列宽', col.label)"
                    :aria-valuenow="columnSizes[i]"
                    :aria-valuemax="columnHeader?.clientWidth"
                    :title="t('拖动调整列宽，双击恢复默认')"
                    @pointerdown.prevent="startResize($event, i)"
                    @dblclick.prevent="resetWidths"
                    @keydown="resizeKey($event, i)"
                  ></span>
                </div>
                <span></span>
              </div>
              <div
                class="files"
                :class="[layout, { 'tree-list': folders.length && layout === 'list' }]"
                @keydown="layout === 'list' && browseTree($event)"
              >
                <template v-for="row in treeRows" :key="row.key">
                  <TreeNotice
                    v-if="row.kind !== 'node'"
                    :kind="row.kind"
                    :error="row.branch.error"
                    :style="{ '--level': row.level }"
                    @retry="tree.expand(row.item.path)"
                    @more="row.branch.limit += pageSize"
                  />
                  <div v-else-if="row.item.dir" class="row folder-row" :style="{ '--level': row.level }">
                    <button
                      class="branch-toggle"
                      :title="row.item.path"
                      :data-level="row.level"
                      :aria-expanded="layout === 'list' ? !!row.branch : undefined"
                      :aria-busy="row.branch?.pending"
                      @click="layout === 'list' ? tree.toggle(row.item.path) : enter(row.item.path)"
                    >
                      <ChevronRight v-if="layout === 'list'" class="disclosure" />
                      <component :is="row.branch ? FolderOpen : Folder" class="folder-symbol" />
                      <span class="cut">{{ row.item.name }}</span>
                    </button>
                    <time v-if="layout === 'list'" :title="stamp(row.item.mtime, true)">{{
                      stamp(row.item.mtime)
                    }}</time>
                    <button
                      v-if="layout === 'list'"
                      class="icon folder-enter"
                      :title="t('进入文件夹') + ' · ' + row.item.name"
                      @click="enter(row.item.path)"
                    >
                      <ArrowUpRight />
                    </button>
                  </div>
                  <div
                    v-else
                    class="row entry"
                    :style="{ '--level': row.level }"
                    @click="fileAction('preview', row.item)"
                    @contextmenu.stop.prevent="popup($event, 'file', row.item)"
                  >
                    <div class="name-cell">
                      <button class="filename" :data-level="row.level" :title="row.item.path">
                        <span class="type" :class="kind(row.item)[1]"
                          ><component :is="kind(row.item)[0]" /></span
                        ><span class="cut"
                          ><b>{{ row.item.name }}</b
                          ><small v-if="tab !== 'all'">{{
                            row.item.path.slice(0, row.item.path.lastIndexOf('/')) || '/'
                          }}</small></span
                        >
                      </button>
                      <div class="quick" @click.stop>
                        <button
                          class="icon quick-pin"
                          v-if="!row.item.stale"
                          :disabled="!state.online && !row.item.cached"
                          :title="
                            (row.item.pinned ? t('取消固定') : t('固定到本机')) + ' · ' + row.item.name
                          "
                          :aria-label="
                            (row.item.pinned ? t('取消固定') : t('固定到本机')) + ' · ' + row.item.name
                          "
                          @click="togglePin(row.item)"
                        >
                          <component :is="row.item.pinned ? PinOff : Pin" />
                        </button>
                        <button
                          class="icon quick-save"
                          :disabled="!state.online && !row.item.cached"
                          :title="t('另存副本 · ') + row.item.name"
                          :aria-label="t('另存副本 · ') + row.item.name"
                          @click="fileAction('save', row.item)"
                        >
                          <Download />
                        </button>
                      </div>
                    </div>
                    <button
                      :disabled="row.item.stale || (!state.online && !row.item.cached)"
                      :title="statusHelp(row.item)"
                      :aria-label="row.item.name + ' · ' + statusHelp(row.item)"
                      class="status"
                      :class="{
                        pinned: row.item.pinned,
                        cached: row.item.cached,
                        stale: row.item.stale,
                      }"
                      @click.stop="togglePin(row.item)"
                    >
                      <component
                        :is="
                          row.item.stale
                            ? Archive
                            : row.item.pinned
                              ? Pin
                              : row.item.cached
                                ? CloudCheck
                                : Cloud
                        "
                      />
                    </button>
                    <span class="size">{{ bytes(row.item.size) }}</span><time
                      :title="stamp(row.item.mtime, true)"
                      >{{ stamp(row.item.mtime) }}</time
                    >
                    <button
                      class="icon dots"
                      :title="t('更多操作 · ') + row.item.name"
                      @click.stop="popup($event, 'file', row.item)"
                    >
                      <Ellipsis />
                    </button>
                  </div>
                </template>
              </div>
              <button v-if="roots.length > page * pageSize" class="more" @click="page++">
                {{ folders.length ? t('显示更多') : t('显示更多文件') }}
              </button>
            </section>
            <div class="empty" v-if="!filtered.length && category === 'all'">
              <component
                :is="query ? Search : tab === 'pins' ? Pin : tab === 'cache' ? HardDrive : FolderOpen"
              />
              <b>{{
                query
                  ? t('没有找到匹配的文件')
                  : tab === 'pins'
                    ? t('还没有固定的文件')
                    : tab === 'cache'
                      ? t('本机缓存为空')
                      : t('此文件夹为空')
              }}</b>
              <button class="btn" v-if="query" @click="query = ''">{{ t('清空搜索') }}</button>
              <button class="btn" v-else-if="tab !== 'all'" @click="section('all')">
                {{ t('浏览全部文件') }}
              </button>
            </div>
          </template>
        </main>
      </section>
    </div>
    <div class="popup" v-if="menu && state" :style="pos">
      <template v-if="menu === 'file' && chosen">
        <button @click="fileAction('preview', chosen)"><Eye />{{ t('预览') }}</button>
        <button v-if="!chosen.stale" @click="togglePin(chosen)">
          <component :is="chosen.pinned ? PinOff : Pin" />{{
            chosen.pinned ? t('取消固定') : t('固定到本机')
          }}
        </button>
        <button @click="fileAction('save', chosen)"><Download />{{ t('另存副本') }}</button>
        <button
          class="danger"
          v-if="chosen.cached && (!chosen.pinned || chosen.stale)"
          @click="fileAction('evict', chosen)"
        >
          <Trash2 />{{ t('移除本地副本') }}
        </button>
      </template>
      <template v-if="menu === 'sort'">
        <button v-for="(name, id) in orders" :key="id" @click="order(id)">
          {{ name }}<component v-if="sort === id" :is="asc ? ArrowUp : ArrowDown" />
        </button>
      </template>
      <template v-if="menu === 'crumbs'"
        ><button
          v-for="(name, i) in crumbs"
          :key="i"
          @click="enter('/' + crumbs.slice(0, i + 1).join('/'))"
        >
          <Folder />{{ name }}
        </button></template
      >
      <template v-if="menu === 'spaces'">
        <p>{{ t('当前连接') }}</p>
        <button
          v-for="s in state.spaces"
          :key="s.id"
          @click="
            closeDrawer();
            s.id !== state.space && switchTo('space', s.id);
          "
        >
          <FolderTree /><span class="cut">{{ spaceTitle(s) }}</span
          ><Check v-if="s.id === state.space" />
        </button>
        <hr />
        <button @click="dialog('login')"><Plus />{{ t('连接 NAS') }}</button>
        <button
          v-if="state.hasSaved && (state.online || state.demo)"
          @click="
            closeDrawer();
            switchTo('offline');
          "
        >
          <WifiOff />{{ t('浏览离线副本') }}
        </button>
        <button @click="dialog('mount')"><HardDrive />{{ t('管理挂载目录') }}</button>
      </template>
    </div>
    <Transition>
      <div v-if="modal && !onboarding && state" class="backdrop" @mousedown.self="!busy && dialog()">
        <div
          class="dialog"
          :class="{
            wide: modal === 'preview',
            'pdf-dialog': modal === 'preview' && preview?.kind === 'pdf',
            'preferences-dialog': modal === 'prefs',
            'mapping-dialog': modal === 'mount',
            'transfer-dialog': modal === 'transfer' || modal === 'tasks',
          }"
          role="dialog"
          aria-modal="true"
          aria-labelledby="modal-title"
        >
          <button class="icon close" :title="t('关闭')" @click="dialog()" :disabled="!!busy">
            <X />
          </button>
          <TransferDialog
            v-if="modal === 'transfer' && panel"
            :panel="panel"
            :space="panel.spaceName || currentSpace"
            :server="state.profile"
            :background="state.background"
            :busy="!!busy"
            @apply="apply"
            @close="dialog()"
            @manage="dialog('tasks')"
          />
          <TaskDialog
            v-else-if="modal === 'tasks'"
            :tasks="tasks"
            :space="currentSpace"
            :background="state.background"
            :stale="stale"
            :busy="!!busy"
            @stop="stop"
            @review="review"
            @close="dialog()"
          />
          <template v-else-if="modal === 'preview' && preview && active">
            <div class="preview-title">
              <span class="type" :class="kind(active)[1]"><component :is="kind(active)[0]" /></span>
              <h2 id="modal-title" class="cut">{{ active.name }}</h2>
            </div>
            <PdfReader
              v-if="
                preview.kind === 'pdf' &&
                preview.document &&
                preview.length &&
                preview.chunk &&
                preview.data
              "
              :document-id="preview.document"
              :length="preview.length"
              :chunk="preview.chunk"
              :data="preview.data"
            />
            <div v-else class="preview">
              <img v-if="preview.kind === 'image'" :src="preview.url" :alt="active.name" />
              <pre
                v-else-if="
                  preview.kind === 'text'
                ">{{preview.text}}<span v-if="preview.truncated">{{t('\n… 仅显示前 128 KiB')}}</span></pre>
              <div v-else class="empty"><FileBox />{{ t('不支持预览此文件') }}</div>
            </div>
            <div class="actions">
              <small>{{ bytes(active.size) }} · {{ stamp(active.mtime, true) }}</small>
              <div class="spacer"></div>
              <button v-if="!active.stale" class="btn" @click="togglePin(active)">
                <component :is="active.pinned ? PinOff : Pin" />{{
                  active.pinned ? t('取消固定') : t('固定到本机')
                }}
              </button>
              <button class="btn primary" @click="fileAction('save', active)">
                <Download />{{ t('另存副本') }}
              </button>
            </div>
          </template>
          <PreferencesDialog
            v-else-if="modal === 'prefs'"
            v-model:limit="limit"
            v-model:channels="channels"
            :active-channels="state.activeChannels"
            :policy="state.channelPolicy"
            :stats="state.stats"
            v-model:night="night"
            :notifications="state.notifications"
            :update="state.update"
            :busy="busy"
            @check="drive.check"
            @save="drive.saveNotifications"
            @general="drive.saveGeneral"
            @refreshed="state.update = $event"
            @close="dialog()"
          />
          <MountDialog
            v-else-if="modal === 'mount'"
            :state="state"
            :busy="!!busy"
            @connect="dialog('login')"
            @save="drive.saveLinks"
            @toggle="drive.toggleFolder"
            @sync="syncFolder"
            @action="setting"
            @close="dialog()"
          />
          <template v-else>
            <div class="medal"><Trash2 /></div>
            <h2 id="modal-title">{{ modal === 'clear' ? t('清理本机缓存？') : t('移除本地副本？') }}</h2>
            <p v-if="modal === 'clear'">{{ t('当前空间的未固定副本') }}</p>
            <p v-else-if="active?.stale">{{ t('永久删除这个本地旧版本？') }}</p>
            <div class="actions">
              <button class="btn" @click="dialog()">{{ t('取消') }}</button><button
                class="btn primary"
                @click="
                  modal === 'clear' ? setting('release') : active && fileAction('evict', active, true)
                "
              >
                {{ t('确认') }}
              </button>
            </div>
          </template>
        </div>
      </div>
    </Transition>
    <div v-if="busy" class="busy">
      <span><LoaderCircle />{{ busy }}</span>
    </div>
    <button
      v-if="error || toast"
      class="toast"
      :class="{ warn: error }"
      role="status"
      @click="
        toast = '';
        error = '';
      "
    >
      <component :is="error ? Info : Check" />{{ error || toast }}<X />
    </button>
  </div>
</template>
