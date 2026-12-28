<script setup lang="ts">
import {
  ArrowLeftRight,
  ArrowDown,
  ArrowUp,
  Cloud,
  HardDrive,
  Pause,
  X,
  TriangleAlert,
} from '@lucide/vue';
import { stamp, type SyncTask } from './drive';

defineProps<{
  tasks: SyncTask[];
  background: boolean;
  space?: string;
  busy: boolean;
  stale: boolean;
}>();
const emit = defineEmits<{ stop: [id?: string]; close: [] }>();
</script>

<template>
  <div class="tasks">
    <div class="heading">
      <div class="medal"><ArrowLeftRight /></div>
      <div>
        <h2 id="modal-title">同步任务</h2>
        <small>{{ space }} · {{ background ? '后台服务运行中' : '前台运行中' }}</small>
      </div>
    </div>
    <p v-if="stale" class="issue" role="alert">暂时无法读取最新状态，请检查客户端连接。</p>
    <p v-else>
      {{
        background ? '关闭窗口后继续同步。' : '退出客户端后停止同步。'
      }}切换连接或空间会停止所有任务。停止后保留两端文件。
    </p>
    <div class="task-list">
      <article v-for="task in tasks" :key="task.id" class="task">
        <div class="status-line">
          <b :class="{ issue: !task.active || task.conflicts }">
            <i></i>{{ !task.active ? '已停止' : task.conflicts ? '有冲突' : '运行中' }}
          </b>
          <small v-if="task.active">
            {{ task.watching ? '本机监听' : '本机扫描' }} ·
            {{ task.incremental ? 'NAS 增量' : 'NAS 扫描' }}
          </small>
          <button class="btn" :disabled="busy" @click="emit('stop', task.id)">
            <Pause v-if="task.active" /><X v-else />{{ task.active ? '停止' : '移除记录' }}
          </button>
        </div>
        <div class="location">
          <Cloud aria-label="远端" /><bdi>{{ task.path }}</bdi>
        </div>
        <div class="location">
          <HardDrive aria-label="本机" /><bdi>{{ task.local }}</bdi>
        </div>
        <div class="summary">
          <small>{{ task.last ? '上次检查 ' + stamp(task.last, true) : '等待首次检查' }}</small>
          <span title="上传"><ArrowUp />{{ task.uploaded }}</span>
          <span title="下载"><ArrowDown />{{ task.downloaded }}</span>
        </div>
        <div v-if="task.error" class="issue reason"><TriangleAlert />{{ task.error }}</div>
        <details v-if="task.issues.length || task.conflicts" class="issue">
          <summary>跳过 {{ task.conflicts }} 个冲突 · 查看详情</summary>
          <div v-for="(issue, i) in task.issues" :key="i">
            <bdi>{{ issue }}</bdi>
          </div>
          <small v-if="task.conflicts > task.issues.length">仅列出前 {{ task.issues.length }} 项</small>
        </details>
      </article>
    </div>
    <p v-if="!tasks.length">尚无任务。在远端目标目录点击「双向同步」，预览时勾选「自动同步」。</p>
    <div class="actions">
      <button v-if="tasks.length > 1" class="btn" :disabled="busy" @click="emit('stop')">
        <Pause />停止全部
      </button>
      <button class="btn primary" :disabled="busy" @click="emit('close')">完成</button>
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
.status-line .btn {
  margin-left: auto;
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
</style>
