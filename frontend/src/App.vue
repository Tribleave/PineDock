<script setup lang="ts">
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
  Eye,
  EyeOff,
  PanelLeft,
  FileBox,
  FolderTree,
  Archive,
  Palette,
  Database,
} from '@lucide/vue';
import logo from '../../assets/pinedock.svg';
import moon from './illustrations/moon.svg';
import lake from './illustrations/lake.svg';
import coast from './illustrations/coast.svg';
import { useDrive, stamp, bytes, type Section, type FileItem } from './drive';
import { categories, kind, type Category } from './filetypes';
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
  profile,
  secret,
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
const { panel, writable, tasks, activeCount, attention, stale, choose, review, apply, stop } =
  useTransfers(drive);
const sections = [
  { id: 'all', title: '全部文件', icon: FolderOpen },
  { id: 'pins', title: '已固定', icon: Pin },
  { id: 'cache', title: '本机缓存', icon: HardDrive },
  { id: 'activity', title: '活动记录', icon: History },
] as const;
const term = ref<HTMLInputElement>(),
  host = ref<HTMLInputElement>();
const layout = ref(localStorage.getItem('layout') === 'grid' ? 'grid' : 'list');
const night = ref(localStorage.getItem('night') === 'true');
const collapsed = ref(false);
watch(layout, (v) => localStorage.setItem('layout', v));
watch(night, (v) => localStorage.setItem('night', String(v)));
const showPassword = ref(false);
const menu = ref(''),
  pos = ref({ left: '', top: '' }),
  chosen = ref<FileItem>();
type Order = 'name' | 'size' | 'mtime';
const orders = { name: '名称', size: '大小', mtime: '修改时间' };
const sort = ref<Order>('mtime'),
  asc = ref(false);
function order(key: Order) {
  asc.value = sort.value === key ? !asc.value : key === 'name';
  sort.value = key;
}
const path = computed(() => place.value.path),
  tab = computed(() => place.value.section);
const title = computed(() =>
  path.value === '/' ? sections.find((x) => x.id === tab.value)?.title : path.value.split('/').pop(),
);
const currentSpace = computed(() => state.value?.spaces.find((s) => s.id === state.value?.space)?.name);
const crumbs = computed(() => path.value.split('/').filter(Boolean));
const percent = computed(() =>
  state.value ? Math.min(100, (100 * state.value.stats.used) / state.value.stats.limit) : 0,
);
const filtered = computed(() =>
  entries.value.filter((x) =>
    x.name.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase()),
  ),
);
const covers = [moon, coast, lake];
const folders = computed(() => filtered.value.filter((x) => x.dir));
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
const files = computed(() => {
  const { value: key } = sort;
  const collator = new Intl.Collator('zh-CN', { numeric: true });
  return [...(grouped.value.get(category.value) ?? [])].sort(
    (a, b) =>
      (asc.value ? 1 : -1) * (key === 'name' ? collator.compare(a.name, b.name) : a[key] - b[key]),
  );
});
const logs = computed(
  () =>
    state.value?.activity.filter((a) => a.message.toLowerCase().includes(query.value.toLowerCase())) ||
    [],
);
const pageSize = 100;
const folderPage = ref(1);
watch([query, path, tab], () => {
  page.value = 1;
  folderPage.value = 1;
});
const status = (f: FileItem) =>
  f.stale ? '旧版副本' : f.pinned ? '已固定' : f.cached ? '已缓存' : '按需读取';
const section = (s: Section) => navigate({ section: s, path: '/' });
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
  if (e.key === 'Escape') {
    if (menu.value) menu.value = '';
    else if (modal.value && !busy.value) dialog();
    else {
      error.value = '';
      query.value = '';
      term.value?.blur();
    }
    return;
  }
  if (modal.value) return;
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
  menu.value = '';
  showPassword.value = false;
  await nextTick();
  if (m === 'login') host.value?.focus();
  else if (m) document.querySelector<HTMLElement>('.dialog .close')?.focus();
});
onMounted(() => {
  init();
  document.addEventListener('keydown', keys);
});
onBeforeUnmount(() => document.removeEventListener('keydown', keys));
</script>

<template>
  <div class="app" :class="{ night, collapsed }" @click="menu = ''" @contextmenu.prevent>
    <div class="shell" v-if="state" :inert="!!modal || !!busy">
      <aside>
        <div class="brand"><img :src="logo" alt="" /><b>PineDock</b></div>
        <button class="profile" title="切换空间" @click.stop="popup($event, 'spaces')">
          <span class="server"><Server /><i :class="{ offline: !state.online }"></i></span>
          <span class="cut"
            ><b>{{ state.profile }}</b
            ><small>{{
              state.demo
                ? '本地示例'
                : state.online
                  ? writable
                    ? state.background
                      ? '后台 · 读写'
                      : '在线 · 读写'
                    : '在线 · 只读'
                  : '离线浏览'
            }}</small></span
          >
          <ChevronsUpDown />
        </button>
        <div class="caption">文件库</div>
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
            title="查看和管理同步任务"
            @click="dialog('tasks')"
          >
            <ArrowLeftRight /><span
              >同步任务<small>{{
                stale
                  ? '状态暂不可用'
                  : attention
                    ? attention + ' 个任务需检查'
                    : activeCount + ' 个' + (state.background ? '后台' : '前台') + '任务'
              }}</small></span
            >
          </button>
        </nav>
        <div class="spacer"></div>
        <button class="quota" title="缓存设置" @click="dialog('prefs')">
          <div><Database />本机缓存<ChevronRight /></div>
          <div class="track">
            <i :style="{ width: Math.max(percent, state.stats.used ? 1.5 : 0) + '%' }"></i>
          </div>
          <p>
            <b>{{ bytes(state.stats.used) }}</b> / {{ bytes(state.stats.limit) }}
          </p>
        </button>
        <div class="foot">
          <button title="偏好设置" @click="dialog('prefs')"><Settings2 /><span>偏好设置</span></button
          ><button :title="night ? '切换浅色' : '切换深色'" @click="night = !night">
            <component :is="night ? Sun : Moon" />
          </button>
        </div>
      </aside>
      <section class="desk">
        <header>
          <button class="icon toggle" @click="collapsed = !collapsed" title="切换侧栏">
            <PanelLeft />
          </button>
          <button
            class="icon"
            :disabled="index === 0"
            @click="navigate(history[index - 1], index - 1)"
            title="后退 (Alt+←)"
          >
            <ChevronLeft />
          </button>
          <button
            class="icon"
            :disabled="index === history.length - 1"
            @click="navigate(history[index + 1], index + 1)"
            title="前进 (Alt+→)"
          >
            <ChevronRight />
          </button>
          <div class="divider"></div>
          <div class="crumbs">
            <button class="crumb" title="根目录" @click="section('all')">
              <Home />{{ currentSpace }}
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
              :placeholder="tab === 'all' ? '搜索当前目录' : '搜索' + title"
              aria-label="搜索"
            /><kbd v-if="!query">Ctrl K</kbd></label
          >
          <button class="icon" @click="refresh" title="刷新 (Ctrl+R)"><RefreshCw /></button>
        </header>
        <main @scroll="menu = ''">
          <div class="headline">
            <h1 class="cut">{{ title }}</h1>
            <span v-if="!writable" class="readonly"><LockKeyhole />只读</span>
            <div class="spacer"></div>
            <button
              class="btn"
              v-if="tab === 'cache'"
              :disabled="state.stats.used <= state.stats.pinned"
              @click="dialog('clear')"
            >
              <Trash2 />清理缓存
            </button>
            <template v-else-if="writable && tab === 'all'">
              <button class="btn" @click="dialog('mount')" title="只读挂载">
                <HardDrive />{{ state.mounted ? '已挂载' : '只读挂载' }}
              </button>
              <button class="btn" @click="choose('sync')" title="选择一个本地目录，与当前目录双向同步">
                <ArrowLeftRight />双向同步
              </button>
              <button class="btn primary" @click="choose('upload')" title="将文件上传到当前目录">
                <Upload />上传文件
              </button>
            </template>
            <template v-else>
              <button class="btn" @click="dialog('mount')">
                <HardDrive />{{ state.mounted ? '已挂载' : '挂载到本机' }}
              </button>
              <button class="btn primary" @click="dialog('login')">
                <Plus />{{ state.demo ? '连接 NAS' : state.online ? '切换连接' : '重新连接' }}
              </button>
            </template>
          </div>
          <div class="info" v-if="!state.online">
            <WifiOff />正在浏览离线索引，仅能打开已缓存的文件。
          </div>
          <div class="info" v-if="tab === 'cache'">
            <Database />{{ state.stats.count }} 个文件，占用 {{ bytes(state.stats.used) }}。已固定
            {{ bytes(state.stats.pinned) }}，清理缓存时会保留。
          </div>
          <div class="info" v-if="tab === 'cache' && state.stats.untracked">
            <Info />所有空间另有
            {{ bytes(state.stats.untracked) }} 未登记文件，未计入限额。清理时会保留这些文件。
          </div>
          <template v-if="tab === 'activity'">
            <div v-for="(log, i) in logs" :key="i" class="event">
              <Clock3 /><time>{{ log.time }}</time
              ><span>{{ log.message }}</span>
            </div>
            <div class="empty" v-if="!logs.length"><History />没有匹配的活动</div>
          </template>
          <template v-else>
            <section v-if="folders.length" class="folderblock">
              <h2>
                文件夹 <span>{{ folders.length }}</span>
              </h2>
              <div class="folders">
                <button
                  v-for="(f, i) in folders.slice(0, folderPage * 24)"
                  :key="f.path"
                  :title="f.name"
                  @click="enter(f.path)"
                  class="cover"
                  :class="'c' + (i % 3)"
                >
                  <img alt="" :src="covers[i % 3]" />
                  <span class="foldericon"><Folder /></span>
                  <b class="cut">{{ f.name }}</b>
                  <ArrowUpRight />
                </button>
              </div>
              <button v-if="folders.length > 24 * folderPage" class="more" @click="folderPage++">
                显示更多文件夹
              </button>
            </section>
            <section v-if="grouped.get('all')!.length || category !== 'all'" class="file-section">
              <div class="toolbar">
                <h2>
                  {{ tab === 'all' ? '文件' : '文件列表' }} <span>{{ files.length }}</span>
                </h2>
                <div
                  v-if="filters.length > 2 || category !== 'all'"
                  class="categories"
                  role="group"
                  aria-label="按文件类型筛选"
                >
                  <button
                    v-for="id in filters"
                    :key="id"
                    :data-filter="id"
                    :title="categories[id] + ' · ' + (grouped.get(id)?.length ?? 0) + ' 个文件'"
                    :aria-pressed="category === id"
                    @click="category = id"
                  >
                    {{ categories[id] }}
                    <span v-if="id !== 'all'">{{ grouped.get(id)?.length ?? 0 }}</span>
                  </button>
                </div>
                <div class="spacer"></div>
                <button class="sort" @click.stop="popup($event, 'sort')">
                  <ArrowDownUp />{{ orders[sort] }}<ChevronDown />
                </button>
                <div class="layouts">
                  <button
                    title="列表视图"
                    :class="{ selected: layout === 'list' }"
                    @click="layout = 'list'"
                  >
                    <List /></button
                  ><button
                    title="网格视图"
                    :class="{ selected: layout === 'grid' }"
                    @click="layout = 'grid'"
                  >
                    <LayoutGrid />
                  </button>
                </div>
              </div>
              <div class="empty filter-empty" v-if="!files.length">
                <Search /><b>没有匹配的{{ categories[category] }}文件</b>
                <button class="btn" @click="category = 'all'">显示全部类型</button>
              </div>
              <div class="row columns" v-if="layout === 'list' && files.length">
                <button @click="order('name')">
                  名称<component v-if="sort === 'name'" :is="asc ? ArrowUp : ArrowDown" />
                </button>
                <span>状态</span
                ><button @click="order('size')">
                  大小<component v-if="sort === 'size'" :is="asc ? ArrowUp : ArrowDown" />
                </button>
                <button @click="order('mtime')">
                  修改时间<component v-if="sort === 'mtime'" :is="asc ? ArrowUp : ArrowDown" /></button
                ><span></span>
              </div>
              <div class="files" :class="layout">
                <div
                  class="row entry"
                  v-for="f in files.slice(0, page * pageSize)"
                  :key="f.rev + f.path"
                  @click="fileAction('preview', f)"
                  @contextmenu.stop.prevent="popup($event, 'file', f)"
                >
                  <div class="name-cell">
                    <button class="filename" :title="f.path">
                      <span class="type" :class="kind(f)[1]"><component :is="kind(f)[0]" /></span
                      ><span class="cut"
                        ><b>{{ f.name }}</b
                        ><small v-if="tab !== 'all'">{{
                          f.path.slice(0, f.path.lastIndexOf('/')) || '/'
                        }}</small></span
                      >
                    </button>
                    <div class="quick" @click.stop>
                      <button
                        class="icon quick-pin"
                        v-if="!f.stale"
                        :disabled="!state.online && !f.cached"
                        :title="(f.pinned ? '取消固定' : '固定到本机') + ' · ' + f.name"
                        :aria-label="(f.pinned ? '取消固定' : '固定到本机') + ' · ' + f.name"
                        @click="togglePin(f)"
                      >
                        <component :is="f.pinned ? PinOff : Pin" />
                      </button>
                      <button
                        class="icon quick-save"
                        :disabled="!state.online && !f.cached"
                        :title="'另存副本 · ' + f.name"
                        :aria-label="'另存副本 · ' + f.name"
                        @click="fileAction('save', f)"
                      >
                        <Download />
                      </button>
                    </div>
                  </div>
                  <button
                    :disabled="f.stale || (!state.online && !f.cached)"
                    :title="f.stale ? '已保留的旧版本' : f.pinned ? '取消固定' : '固定到本机'"
                    class="status"
                    :class="{ pinned: f.pinned, cached: f.cached, stale: f.stale }"
                    @click.stop="togglePin(f)"
                  >
                    <component
                      :is="f.stale ? Archive : f.pinned ? Pin : f.cached ? CloudCheck : Cloud"
                    />{{ status(f) }}
                  </button>
                  <span class="size">{{ bytes(f.size) }}</span><time :title="stamp(f.mtime, true)">{{
                    stamp(f.mtime)
                  }}</time>
                  <button
                    class="icon dots"
                    :title="'更多操作 · ' + f.name"
                    @click.stop="popup($event, 'file', f)"
                  >
                    <Ellipsis />
                  </button>
                </div>
              </div>
              <button v-if="files.length > page * pageSize" class="more" @click="page++">
                显示更多文件
              </button>
            </section>
            <div class="empty" v-if="!filtered.length && category === 'all'">
              <component
                :is="query ? Search : tab === 'pins' ? Pin : tab === 'cache' ? HardDrive : FolderOpen"
              />
              <b>{{
                query
                  ? '没有找到匹配的文件'
                  : tab === 'pins'
                    ? '还没有固定的文件'
                    : tab === 'cache'
                      ? '本机缓存为空'
                      : '此文件夹为空'
              }}</b>
              <p v-if="tab === 'pins' && !query">点击文件旁的状态，即可保留离线副本。</p>
              <button class="btn" v-if="query" @click="query = ''">清空搜索</button>
              <button class="btn" v-else-if="tab !== 'all'" @click="section('all')">浏览全部文件</button>
            </div>
          </template>
        </main>
      </section>
    </div>
    <div class="popup" v-if="menu && state" :style="pos">
      <template v-if="menu === 'file' && chosen">
        <button @click="fileAction('preview', chosen)"><Eye />预览</button>
        <button v-if="!chosen.stale" @click="togglePin(chosen)">
          <component :is="chosen.pinned ? PinOff : Pin" />{{ chosen.pinned ? '取消固定' : '固定到本机' }}
        </button>
        <button @click="fileAction('save', chosen)"><Download />另存副本</button>
        <button
          class="danger"
          v-if="chosen.cached && (!chosen.pinned || chosen.stale)"
          @click="fileAction('evict', chosen)"
        >
          <Trash2 />移除本地副本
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
        <p>当前连接</p>
        <button
          v-for="s in state.spaces"
          :key="s.id"
          @click="s.id !== state.space && switchTo('space', s.id)"
        >
          <FolderTree /><span class="cut">{{ s.name }}</span
          ><Check v-if="s.id === state.space" />
        </button>
        <hr />
        <button @click="dialog('login')"><Plus />连接 NAS</button>
        <button v-if="state.hasSaved && (state.online || state.demo)" @click="switchTo('offline')">
          <WifiOff />浏览离线副本
        </button>
        <button v-if="!state.demo" @click="switchTo('demo')"><FileBox />本地演示空间</button>
      </template>
    </div>
    <Transition>
      <div v-if="modal && state" class="backdrop" @mousedown.self="!busy && dialog()">
        <div
          class="dialog"
          :class="{
            wide: modal === 'preview',
            'transfer-dialog': modal === 'transfer' || modal === 'tasks',
          }"
          role="dialog"
          aria-modal="true"
          aria-labelledby="modal-title"
        >
          <button class="icon close" title="关闭" @click="dialog()" :disabled="!!busy"><X /></button>
          <TransferDialog
            v-if="modal === 'transfer' && panel"
            :panel="panel"
            :space="currentSpace"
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
          <template v-else-if="modal === 'login'">
            <div class="medal"><Server /></div>
            <h2 id="modal-title">连接 Synology Drive</h2>
            <p>使用 NAS 的直连地址。密码和验证码只用于本次连接。</p>
            <form @submit.prevent="switchTo('connect')" autocomplete="off">
              <div class="two">
                <label
                  >主机名或 IP<input
                    ref="host"
                    required
                    v-model.trim="profile.host"
                    placeholder="nas.example.com"
                    spellcheck="false"
                /></label>
                <label
                  >端口<input required type="number" min="1" max="65535" v-model.number="profile.port"
                /></label>
              </div>
              <label
                >用户名<input
                  required
                  v-model.trim="profile.username"
                  placeholder="NAS 账号"
                  spellcheck="false"
              /></label>
              <label
                >密码<span class="secret"
                  ><input
                    required
                    :type="showPassword ? 'text' : 'password'"
                    v-model="secret.password"
                    autocomplete="new-password"
                    placeholder="请输入密码" /><button
                    class="icon"
                    type="button"
                    :title="showPassword ? '隐藏密码' : '显示密码'"
                    @click="showPassword = !showPassword"
                  >
                    <component :is="showPassword ? EyeOff : Eye" /></button></span
              ></label>
              <details>
                <summary>验证码与证书设置</summary>
                <div class="two">
                  <label
                    >证书域名<input v-model.trim="profile.server_name" placeholder="默认与主机名一致"
                  /></label>
                  <label
                    >验证码<input
                      type="password"
                      v-model.trim="secret.otp"
                      placeholder="可选"
                      autocomplete="off"
                  /></label>
                </div>
              </details>
              <div class="actions">
                <button type="button" class="btn" @click="dialog()">取消</button
                ><button class="btn primary" :disabled="!!busy">安全连接</button>
              </div>
            </form>
          </template>
          <template v-else-if="modal === 'preview' && preview && active">
            <div class="preview-title">
              <span class="type" :class="kind(active)[1]"><component :is="kind(active)[0]" /></span>
              <h2 id="modal-title" class="cut">{{ active.name }}</h2>
            </div>
            <div class="preview">
              <img v-if="preview.kind === 'image'" :src="preview.url" :alt="active.name" />
              <pre
                v-else-if="
                  preview.kind === 'text'
                ">{{preview.text}}<span v-if="preview.truncated">{{'\n… 仅显示前 128 KiB'}}</span></pre>
              <div v-else class="empty"><FileBox />暂不支持预览此文件，请另存后查看。</div>
            </div>
            <div class="actions">
              <small>{{ bytes(active.size) }} · {{ stamp(active.mtime, true) }}</small>
              <div class="spacer"></div>
              <button v-if="!active.stale" class="btn" @click="togglePin(active)">
                <component :is="active.pinned ? PinOff : Pin" />{{
                  active.pinned ? '取消固定' : '固定到本机'
                }}
              </button>
              <button class="btn primary" @click="fileAction('save', active)">
                <Download />另存副本
              </button>
            </div>
          </template>
          <template v-else-if="modal === 'prefs'">
            <div class="medal"><Settings2 /></div>
            <h2 id="modal-title">偏好设置</h2>
            <p>两个界面共用缓存和离线副本。固定的文件会一直保留。</p>
            <form @submit.prevent="setting('limit')">
              <label
                >缓存上限（GiB）<input
                  v-model.number="limit"
                  type="number"
                  step="any"
                  min="0.001"
                  max="1048576"
                  required
              /></label>
              <div class="pref">
                <Palette />界面外观
                <div class="spacer"></div>
                <button type="button" class="btn" @click="night = !night">
                  <component :is="night ? Moon : Sun" />{{ night ? '深色' : '浅色' }}
                </button>
              </div>
              <p>PineDock 0.6.0 · Linux 开发预览版</p>
              <div class="actions">
                <button type="button" class="btn" @click="dialog()">关闭</button
                ><button class="btn primary">保存设置</button>
              </div>
            </form>
          </template>
          <template v-else-if="modal === 'mount'">
            <div class="medal"><HardDrive /></div>
            <h2 id="modal-title">{{ state.mounted ? '卸载本机目录' : '挂载到本机' }}</h2>
            <p>挂载期间保持 PineDock 运行。读取文件会下载完整内容，生成缩略图也可能触发下载。</p>
            <code>{{ state.mountpoint }}</code>
            <p v-if="state.mountReason && !state.mounted">{{ state.mountReason }}</p>
            <p v-else-if="!state.mounted">请使用同步目录之外的空目录。可通过 --mountpoint 指定路径。</p>
            <div class="actions">
              <button class="btn" @click="dialog()">关闭</button>
              <button
                v-if="state.mounted || !state.mountReason"
                class="btn primary"
                @click="setting(state.mounted ? 'unmount' : 'mount')"
              >
                {{ state.mounted ? '卸载' : '只读挂载' }}
              </button>
            </div>
          </template>
          <template v-else>
            <div class="medal"><Trash2 /></div>
            <h2 id="modal-title">{{ modal === 'clear' ? '清理本机缓存？' : '移除本地副本？' }}</h2>
            <p>
              {{
                modal === 'clear'
                  ? '将清理当前空间中未固定的文件，固定的离线副本会保留。'
                  : active?.stale
                    ? '此旧版文件可能无法再次获取。移除后将无法恢复。'
                    : '再次打开此文件时需要重新下载。'
              }}NAS 上的文件不会改变。
            </p>
            <div class="actions">
              <button class="btn" @click="dialog()">取消</button
              ><button
                class="btn primary"
                @click="
                  modal === 'clear' ? setting('release') : active && fileAction('evict', active, true)
                "
              >
                确认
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
