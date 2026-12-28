<script setup lang="ts">
import { t, locale } from './i18n';
import { computed, ref } from 'vue';
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  ArrowUpDown,
  CircleCheck,
  CircleAlert,
  FolderSync,
  Gauge,
  Cloud,
  HardDrive,
  Upload,
  TriangleAlert,
} from '@lucide/vue';
import type { Panel } from './transfers';
import { bytes } from './drive';
import MoveList from './MoveList.vue';

const props = defineProps<{
  panel: Panel;
  space?: string;
  server: string;
  background: boolean;
  busy: boolean;
}>();
const emit = defineEmits<{ apply: [auto: boolean, reviews: number[]]; close: []; manage: [] }>();
const auto = ref(!!props.panel.plan?.task);
const selection = ref<number[]>([]);
const sync = computed(() => props.panel.kind === 'sync');
const names = {
  upload: t('上传'),
  download: t('下载'),
  mkdir_local: t('本地建目录'),
  mkdir_remote: t('远端建目录'),
  conflict: t('跳过冲突'),
};
const pending = computed(() => props.panel.plan);
const reviews = computed(() => pending.value?.reviews ?? []);
const ordinary = computed(() => {
  const names = new Set(reviews.value.map((move) => move.path));
  return pending.value?.items.filter((entry) => !names.has(entry.path)) ?? [];
});
const affected = computed(() =>
  selection.value.reduce((sum, index) => sum + reviews.value[index].count, 0),
);
const result = computed(() => props.panel.result);
const partial = computed(
  () => !!result.value && (result.value.conflicts > 0 || result.value.issues.length > 0),
);
const title = computed(() => {
  if (props.panel.failure) return sync.value ? t('同步未完成') : t('上传未完成');
  if (pending.value?.task) return t('核对同步变更');
  if (pending.value) return sync.value ? t('预览双向同步') : t('确认上传文件');
  if (partial.value) return t('传输结束，部分项目需检查');
  return sync.value ? t('双向同步完成') : t('上传完成');
});
const summary = computed(() => {
  const plan = pending.value;
  if (!plan) return;
  const { upload, download, conflicts, unchanged, items } = plan;
  return {
    upload,
    download,
    conflicts: Math.max(0, conflicts - selection.value.length),
    unchanged,
    truncated: items.length < upload + download + conflicts,
  };
});
</script>

<template>
  <div class="transfer">
    <div class="transfer-title">
      <div class="medal" :class="{ done: result && !partial, trouble: panel.failure || partial }">
        <CircleAlert v-if="panel.failure || partial" />
        <CircleCheck v-else-if="result" />
        <ArrowUpDown v-else-if="sync" />
        <Upload v-else />
      </div>
      <div>
        <h2 id="modal-title">{{ title }}</h2>
        <small v-if="pending">{{ t('尚未写入，请核对两端路径和变更') }}</small>
        <small v-else-if="result && sync">{{
          result.auto ? t('已开启自动同步') : t('已执行一次同步')
        }}</small>
      </div>
    </div>

    <div class="transfer-body" :key="panel.plan?.id ?? title">
      <div class="pair">
        <div>
          <HardDrive /><span>{{ t('本机') }}</span
          ><bdi>{{ panel.local }}</bdi>
        </div>
        <div>
          <Cloud /><span>{{ t('远端') }}</span
          ><bdi>{{ server }} · {{ space }} {{ panel.path }}</bdi>
        </div>
      </div>

      <template v-if="pending && summary">
        <div v-if="sync" class="counts">
          <span
            ><ArrowUpFromLine />{{ t('上传') }} <b>{{ summary.upload }}</b></span
          >
          <span
            ><ArrowDownToLine />{{ t('下载') }} <b>{{ summary.download }}</b></span
          >
          <span :class="{ trouble: summary.conflicts }"
            ><TriangleAlert />{{ t('待处理') }} <b>{{ summary.conflicts }}</b></span
          >
          <span
            >{{ t('未变') }} <b>{{ summary.unchanged }}</b></span
          >
        </div>
        <template v-if="reviews.length">
          <div class="review-title">
            <b>{{ t('改名与回收') }}</b><small>{{
              t(
                '已选 {0} / {1} 组，影响 {2} 项',
                selection.length,
                pending.reviewCount ?? reviews.length,
                affected,
              )
            }}</small>
          </div>
          <MoveList :entries="reviews" v-model="selection" :disabled="busy" />
          <p v-if="(pending.reviewCount ?? 0) > reviews.length">
            {{ t('本次可核对前 {0} 组，其余项目将保留原样。', reviews.length) }}
          </p>
          <p class="fine">
            {{ t('仅移动勾选项。回收后原件仍在原目录，名称隐藏。回收 NAS 原件前另存本地备份。') }}
          </p>
        </template>
        <div
          v-if="ordinary.length"
          class="changes"
          :class="{ compact: reviews.length }"
          tabindex="0"
          :aria-label="t('传输计划')"
        >
          <div v-for="(entry, i) in ordinary" :key="i" :class="{ trouble: entry.action === 'conflict' }">
            <span>{{ names[entry.action] }}</span>
            <div>
              <bdi>{{ entry.path }}</bdi>
              <div v-if="entry.reason" class="reason">{{ entry.reason }}</div>
            </div>
          </div>
        </div>
        <p v-if="summary.truncated">{{ t('常规传输清单已截断，确认后会执行全部可用的上传和下载。') }}</p>
        <template v-if="sync">
          <p class="fine">{{ t('跳过冲突和隐藏项。旧版保存在本机的 .pinedock-history 目录。') }}</p>
          <p v-if="pending.task" class="preserve">
            <FolderSync />{{ t('确认后继续自动同步。之后的改名和回收仍需逐项确认。') }}
          </p>
          <label v-else class="opt-in">
            <input type="checkbox" v-model="auto" :disabled="busy" />
            <span
              >{{ t('自动同步') }}
              <small
                >{{ t('自动传输新增和单边修改。改名与回收需确认。')
                }}{{ background ? t('关闭窗口后后台继续运行。') : t('退出客户端后停止。')
                }}{{ t('断开连接即停止。') }}</small
              >
            </span>
          </label>
        </template>
        <p v-else>
          {{
            summary.upload
              ? t('仅上传所选文件，远端已有同名文件时跳过。')
              : t('没有可上传的变更，远端同名文件会保留。')
          }}
        </p>
      </template>
      <template v-else>
        <p v-if="panel.failure" class="trouble">
          {{ panel.failure }}<br />{{ t('请先刷新并检查两端文件，再重新预览变更。') }}
        </p>
        <template v-if="result">
          <div class="counts">
            <span
              ><ArrowUpFromLine />{{ t('已上传') }} <b>{{ result.uploaded }}</b></span
            >
            <span v-if="sync"
              ><ArrowDownToLine />{{ t('已下载') }} <b>{{ result.downloaded }}</b></span
            >
            <span :class="{ trouble: result.conflicts }"
              >{{ t('已跳过') }} <b>{{ result.conflicts }}</b></span
            >
          </div>
          <p v-if="result.savedBytes" class="preserve">
            <Gauge />{{
              t(
                '差量上传 {0} 次，差量下载 {1} 次，节省 {2}。',
                result.deltaUploads || 0,
                result.deltaDownloads || 0,
                bytes(result.savedBytes),
              )
            }}
          </p>
          <template v-if="result.moved?.length">
            <div class="review-title">
              <b>{{ t('已完成移动') }}</b><small>{{ result.moved.length }} {{ t('组') }}</small>
            </div>
            <MoveList :entries="result.moved" completed />
            <p v-if="result.moved.some((m) => m.action.startsWith('recycle'))">
              {{ t('恢复时，在原目录显示隐藏文件，再将回收项改回原名。') }}
            </p>
          </template>
          <div
            v-if="result.issues.length"
            class="changes issues"
            tabindex="0"
            :aria-label="t('需要检查的项目')"
          >
            <div v-for="(issue, i) in result.issues" :key="i">
              <CircleAlert /><bdi>{{ issue }}</bdi>
            </div>
          </div>
          <p v-if="result.conflicts">{{ t('未确认的变更保留原样，可在同步任务中重新核对。') }}</p>
        </template>
      </template>
    </div>
    <div class="actions" v-if="pending && summary">
      <button class="btn" @click="emit('close')" :disabled="busy">
        {{ sync || summary.upload ? t('取消') : t('关闭') }}
      </button>
      <button
        class="btn primary"
        v-if="sync || summary.upload"
        @click="emit('apply', auto, selection)"
        :disabled="busy"
      >
        <component :is="sync ? ArrowUpDown : Upload" />
        {{
          pending.task
            ? t('确认并继续同步')
            : sync
              ? auto
                ? t('同步并开启自动同步')
                : t('仅同步一次')
              : t('确认上传')
        }}<span v-if="selection.length"> · {{ selection.length }} {{ t('组移动') }}</span>
      </button>
    </div>
    <div class="actions" v-else>
      <button class="btn" v-if="result?.auto && sync" :disabled="busy" @click="emit('manage')">
        <ArrowUpDown />{{ t('管理任务') }}
      </button>
      <button class="btn primary" :disabled="busy" @click="emit('close')">{{ t('完成') }}</button>
    </div>
  </div>
</template>

<style scoped>
.transfer {
  max-height: 93vh;
  display: flex;
  flex-direction: column;
}
.transfer-title,
.actions {
  flex: none;
}
.transfer-body {
  min-height: 0;
  overflow-y: auto;
  margin-inline: -14px;
  padding-inline: 14px;
}
.transfer-body > :last-child {
  margin-bottom: 0;
}
.review-title,
.preserve {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
}
.review-title small {
  margin-left: auto;
  white-space: normal;
}
.transfer .fine {
  font-size: 12px;
  line-height: 1.7;
  margin: 10px 0 12px;
}
.transfer .preserve {
  padding: 11px 13px;
  background: var(--tint);
  color: var(--accent);
  border-radius: 10px;
}
.changes.compact {
  max-height: min(24vh, 120px);
}

.transfer-title,
.pair > div,
.counts,
.counts span,
.transfer .opt-in {
  display: flex;
  align-items: center;
  gap: 9px;
}
.transfer-title {
  gap: 13px;
  padding-right: 28px;
  margin-bottom: 14px;
}
.transfer-title .medal {
  margin: 0;
  flex: none;
}
.transfer-title small {
  margin-top: 2px;
}
.transfer .done {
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
  padding: 8px 0;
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
  margin: 13px 0;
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
</style>
