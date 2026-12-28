<script setup lang="ts">
import LocalFolder from './LocalFolder.vue';
import { t, locale } from './i18n';
import {
  ArrowLeftRight,
  MoveRight,
  ListChecks,
  ArrowDown,
  ArrowUp,
  Cloud,
  HardDrive,
  Pause,
  X,
  TriangleAlert,
} from '@lucide/vue';
import { stamp, bytes, type SyncTask } from './drive';

defineProps<{
  tasks: SyncTask[];
  background: boolean;
  space?: string;
  busy: boolean;
  stale: boolean;
}>();
const emit = defineEmits<{ stop: [id?: string]; review: [id: string]; close: [] }>();
</script>

<template>
  <div class="tasks">
    <div class="heading">
      <div class="medal"><ArrowLeftRight /></div>
      <div>
        <h2 id="modal-title">{{ t('同步任务') }}</h2>
        <small>{{ space }} · {{ background ? t('后台服务运行中') : t('前台运行中') }}</small>
      </div>
    </div>
    <p v-if="stale" class="issue" role="alert">{{ t('任务状态暂不可用') }}</p>
    <div class="task-list">
      <article v-for="task in tasks" :key="task.id" class="task">
        <div class="status-line">
          <b :class="{ issue: !task.active || task.conflicts }">
            <i></i>{{ !task.active ? t('已停止') : task.conflicts ? t('需核对') : t('运行中') }}
          </b>
          <small v-if="task.active">
            {{ task.watching ? t('本机监听') : t('本机扫描') }} ·
            {{ task.incremental ? t('NAS 增量') : t('NAS 扫描') }}
          </small>
          <button class="btn task-review" :disabled="busy || stale" @click="emit('review', task.id)">
            <ListChecks />{{ task.active ? t('核对变更') : t('重新预览') }}
          </button>
          <button class="btn" :disabled="busy" @click="emit('stop', task.id)">
            <Pause v-if="task.active" /><X v-else />{{ task.active ? t('停止') : t('移除记录') }}
          </button>
        </div>
        <div class="location">
          <Cloud :aria-label="t('远端')" /><bdi>{{ task.spaceName || space }} · {{ task.path }}</bdi>
        </div>
        <div class="location">
          <HardDrive :aria-label="t('本机')" /><LocalFolder :path="task.local" :task="task.id" />
        </div>
        <div
          class="summary"
          :title="task.transferTime ? t('上次传输 ') + stamp(task.transferTime, true) : t('暂无传输')"
        >
          <small>{{ task.last ? t('上次检查 ') + stamp(task.last, true) : t('等待首次检查') }}</small>
          <small v-if="task.savedBytes" class="saving"
            >{{ t('节省') }} {{ bytes(task.savedBytes) }}</small
          >
          <span v-if="task.moved" :title="t('移动')"><MoveRight />{{ task.moved }}</span>
          <span :title="t('上传')"><ArrowUp />{{ task.uploaded }}</span>
          <span :title="t('下载')"><ArrowDown />{{ task.downloaded }}</span>
        </div>
        <div v-if="task.error" class="issue reason"><TriangleAlert />{{ task.error }}</div>
        <details v-if="task.issues.length || task.conflicts" class="issue">
          <summary>{{ task.conflicts }} {{ t('项待处理 · 查看详情') }}</summary>
          <div v-for="(issue, i) in task.issues" :key="i">
            <bdi>{{ issue }}</bdi>
          </div>
          <small v-if="task.conflicts > task.issues.length">{{
            t('仅列出前 {0} 项', task.issues.length)
          }}</small>
        </details>
      </article>
    </div>
    <p v-if="!tasks.length">
      {{ t('暂无同步任务') }}
    </p>
    <div class="actions">
      <button v-if="tasks.length > 1" class="btn" :disabled="busy" @click="emit('stop')">
        <Pause />{{ t('停止全部') }}
      </button>
      <button class="btn primary" :disabled="busy" @click="emit('close')">{{ t('完成') }}</button>
    </div>
  </div>
</template>

<style scoped>
.heading,
.status-line,
.location,
.summary,
.summary span,
.reason {
  display: flex;
  align-items: center;
  gap: 9px;
}
.heading {
  gap: 13px;
  padding-right: 24px;
  margin-bottom: 16px;
}
.heading .medal {
  margin: 0;
}
.task-list {
  display: grid;
  gap: 12px;
  max-height: 52vh;
  overflow: auto;
}
.task {
  background: var(--tint);
  border: 1px solid var(--line);
  border-radius: 13px;
  padding: 13px 15px;
  font-size: 13px;
  min-width: 0;
  overflow-wrap: anywhere;
}
.status-line {
  margin-bottom: 10px;
  flex-wrap: wrap;
}
.status-line b {
  color: var(--good);
  font-weight: 600;
}
.status-line i {
  background: currentColor;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  display: inline-block;
  vertical-align: 2px;
  margin-right: 7px;
}
.status-line .task-review {
  margin-left: auto;
  color: var(--accent);
}
.summary .saving {
  color: var(--good);
  margin-right: 4px;
}
.status-line .btn {
  height: 30px;
  padding: 0 10px;
  gap: 5px;
}
.task svg {
  width: 15px;
  height: 15px;
}
.location {
  margin-top: 5px;
}
.location svg {
  color: var(--accent);
}
bdi {
  white-space: pre-wrap;
}
.summary {
  margin-top: 12px;
  padding-top: 10px;
  border-top: 1px solid var(--line);
  color: var(--secondary);
  flex-wrap: wrap;
}
.summary small {
  margin-right: auto;
}
.summary span {
  gap: 3px;
}
.tasks .issue,
.tasks .issue summary {
  color: var(--warn);
}
details div,
.reason {
  margin-top: 6px;
}
.tasks .issue summary {
  margin-top: 10px;
}
@media (max-width: 440px) {
  .heading,
  .location {
    flex-wrap: wrap;
  }
  .summary small {
    white-space: normal;
  }
}
</style>
