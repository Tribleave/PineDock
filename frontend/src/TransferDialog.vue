<script setup lang="ts">
import { computed, ref } from 'vue';
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  ArrowUpDown,
  CircleCheck,
  CircleAlert,
  Clock3,
  Cloud,
  HardDrive,
  Pause,
  Upload,
  TriangleAlert,
} from '@lucide/vue';
import type { Panel } from './transfers';

const props = defineProps<{
  panel: Panel;
  space?: string;
  server: string;
  running: boolean;
  next: string;
  busy: boolean;
}>();
const emit = defineEmits<{ apply: [auto: boolean]; close: []; pause: [] }>();
const auto = ref(false);
const sync = computed(() => props.panel.kind === 'sync');
const names = {
  upload: '上传',
  download: '下载',
  mkdir_local: '本地建目录',
  mkdir_remote: '远端建目录',
  conflict: '跳过冲突',
};
const pending = computed(() => props.panel.plan);
const result = computed(() => props.panel.result);
const partial = computed(
  () => !!result.value && (result.value.conflicts > 0 || result.value.issues.length > 0),
);
const title = computed(() => {
  if (props.panel.task) return '自动同步任务';
  if (props.panel.failure) return sync.value ? '同步未完成' : '上传未完成';
  if (pending.value) return sync.value ? '预览双向同步' : '确认上传文件';
  if (partial.value) return '传输结束，部分项目需检查';
  return sync.value ? '双向同步完成' : '上传完成';
});
const summary = computed(() => {
  const plan = pending.value;
  if (!plan) return;
  const { upload, download, conflicts, unchanged, items } = plan;
  return {
    upload,
    download,
    conflicts,
    unchanged,
    truncated: items.length < upload + download + conflicts,
  };
});
</script>

<template>
  <div class="transfer">
    <div class="transfer-title">
      <div
        class="medal"
        :class="{ done: result && !partial && !panel.task, trouble: panel.failure || partial }"
      >
        <Clock3 v-if="panel.task" />
        <CircleAlert v-else-if="panel.failure || partial" />
        <CircleCheck v-else-if="result" />
        <ArrowUpDown v-else-if="sync" />
        <Upload v-else />
      </div>
      <div>
        <h2 id="modal-title">{{ title }}</h2>
        <small v-if="pending">尚未写入，请核对两端路径和变更</small>
        <small v-else-if="panel.task">客户端运行期间，每 5 分钟检查一次</small>
        <small v-else-if="result && sync">{{ running ? '已开启自动同步' : '自动同步未运行' }}</small>
      </div>
    </div>

    <div class="pair">
      <div>
        <HardDrive /><span>本机</span><bdi>{{ panel.local }}</bdi>
      </div>
      <div>
        <Cloud /><span>远端</span><bdi>{{ server }} · {{ space }} {{ panel.path }}</bdi>
      </div>
    </div>

    <template v-if="pending && summary">
      <div v-if="sync" class="counts">
        <span
          ><ArrowUpFromLine />上传 <b>{{ summary.upload }}</b></span
        >
        <span
          ><ArrowDownToLine />下载 <b>{{ summary.download }}</b></span
        >
        <span :class="{ trouble: summary.conflicts }"
          ><TriangleAlert />冲突 <b>{{ summary.conflicts }}</b></span
        >
        <span
          >未变 <b>{{ summary.unchanged }}</b></span
        >
      </div>
      <div v-if="pending.items.length" class="changes" tabindex="0" aria-label="传输计划">
        <div
          v-for="(entry, i) in pending.items"
          :key="i"
          :class="{ trouble: entry.action === 'conflict' }"
        >
          <span>{{ names[entry.action] }}</span>
          <div>
            <bdi>{{ entry.path }}</bdi>
            <div v-if="entry.reason" class="reason">{{ entry.reason }}</div>
          </div>
        </div>
      </div>
      <p v-if="summary.truncated">仅列出前 {{ pending.items.length }} 项。确认后将执行全部可用变更。</p>
      <template v-if="sync">
        <p>
          本机新增或单独修改的文件会上传到 NAS，NAS
          新增或单独修改的文件会写入本机。首次同名但内容不同或两端都修改时，会跳过冲突并保留两份。删除操作不会同步。
          默认跳过以点开头的隐藏文件和目录。替换前的版本保存在本地同步目录下的 .pinedock-history 中。
        </p>
        <label class="opt-in">
          <input type="checkbox" v-model="auto" :disabled="busy" />
          <span
            >每 5 分钟自动同步
            <small>后续变更无需逐次确认。退出客户端或切换空间后停止。</small>
          </span>
        </label>
      </template>
      <p v-else>
        {{
          summary.upload
            ? '仅上传所选文件，远端已有同名文件时跳过。'
            : '没有可上传的变更，远端同名文件会保留。'
        }}
      </p>
      <div class="actions">
        <button class="btn" @click="emit('close')" :disabled="busy">
          {{ sync || summary.upload ? '取消' : '关闭' }}
        </button>
        <button
          class="btn primary"
          v-if="sync || summary.upload"
          @click="emit('apply', auto)"
          :disabled="busy"
        >
          <component :is="sync ? ArrowUpDown : Upload" />
          {{ sync ? (auto ? '同步并开启自动同步' : '仅同步一次') : '确认上传' }}
        </button>
      </div>
    </template>
    <template v-else>
      <p v-if="panel.failure" class="trouble">
        {{ panel.failure }}<br />请先刷新并检查两端文件，再重新预览变更。
      </p>
      <template v-if="result">
        <p v-if="panel.task">最近一次同步</p>
        <div class="counts">
          <span
            ><ArrowUpFromLine />已上传 <b>{{ result.uploaded }}</b></span
          >
          <span v-if="sync"
            ><ArrowDownToLine />已下载 <b>{{ result.downloaded }}</b></span
          >
          <span :class="{ trouble: result.conflicts }"
            >冲突 <b>{{ result.conflicts }}</b></span
          >
        </div>
        <div v-if="result.issues.length" class="changes issues" tabindex="0" aria-label="需要检查的项目">
          <div v-for="(issue, i) in result.issues" :key="i">
            <CircleAlert /><bdi>{{ issue }}</bdi>
          </div>
        </div>
        <p v-if="result.conflicts">冲突文件已跳过，请检查两端内容后手动处理。</p>
      </template>
      <p v-if="running && sync" class="schedule">
        <Clock3 />{{ next ? '下次检查 ' + next : '等待下一次检查' }} · 暂停后保留两端文件
      </p>
      <div class="actions">
        <button class="btn" v-if="running && sync" :disabled="busy" @click="emit('pause')">
          <Pause />暂停自动同步
        </button>
        <button class="btn primary" :disabled="busy" @click="emit('close')">
          {{ panel.task ? '关闭' : '完成' }}
        </button>
      </div>
    </template>
  </div>
</template>

<style scoped>
.transfer-title,
.pair > div,
.counts,
.counts span,
.schedule,
.transfer .opt-in {
  display: flex;
  align-items: center;
  gap: 9px;
}
.transfer-title {
  gap: 13px;
  padding-right: 28px;
  margin-bottom: 20px;
}
.transfer-title .medal {
  margin: 0;
  flex: none;
}
.transfer-title small {
  margin-top: 2px;
}
.transfer .done,
.schedule {
  color: var(--good);
}
.transfer .trouble {
  color: var(--warn);
}
.pair {
  background: var(--tint);
  border-radius: 12px;
  padding: 4px 15px;
}
.pair > div {
  padding: 10px 0;
  font-size: 13px;
}
.pair > div + div {
  border-top: 1px solid var(--line);
}
.pair span {
  color: var(--secondary);
  white-space: nowrap;
  padding-right: 3px;
}
.pair svg {
  color: var(--accent);
}
bdi {
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}
.counts {
  flex-wrap: wrap;
  column-gap: 18px;
  margin: 17px 0;
  font-size: 13px;
  color: var(--secondary);
}
.counts span {
  gap: 5px;
}
.counts b {
  font-size: 15px;
}
.counts svg,
.issues svg,
.schedule svg {
  width: 15px;
}
.changes {
  font-size: 13px;
  margin-top: 14px;
  max-height: min(25vh, 200px);
  overflow: auto;
  border: 1px solid var(--line);
  border-radius: 11px;
}
.changes > div {
  display: grid;
  grid-template-columns: 78px minmax(0, 1fr);
  gap: 10px;
  padding: 9px 13px;
  overflow-wrap: anywhere;
}
.changes > div + div {
  border-top: 1px solid var(--line);
}
.changes span {
  color: var(--good);
  font-weight: 500;
}
.trouble span {
  color: inherit;
}
.reason {
  font-size: 12px;
  color: var(--secondary);
}
.issues > div {
  grid-template-columns: 16px minmax(0, 1fr);
  color: var(--warn);
}
.transfer .opt-in {
  background: var(--tint);
  padding: 12px 14px;
  border-radius: 11px;
  cursor: pointer;
  gap: 12px;
}
.opt-in input {
  width: 17px;
  height: 17px;
  flex: none;
  accent-color: var(--brand);
  margin: 0;
  padding: 0;
  cursor: pointer;
}
.opt-in input:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 3px;
}
.opt-in small {
  margin-top: 2px;
  white-space: normal;
  font-weight: 400;
}
.transfer .schedule {
  color: var(--good);
  font-size: 13px;
}
</style>
