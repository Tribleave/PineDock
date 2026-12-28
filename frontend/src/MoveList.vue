<script setup lang="ts">
import { t, locale } from './i18n';
import { ArrowRight, Folder, ArchiveRestore, MoveRight, Cloud, HardDrive } from '@lucide/vue';
import type { ReviewedMove } from './transfers';

defineProps<{ entries: ReviewedMove[]; completed?: boolean; disabled?: boolean }>();
const selected = defineModel<number[]>({ default: () => [] });
const labels = {
  rename_local: t('本机改名或移动'),
  rename_remote: t('NAS 改名或移动'),
  recycle_local: t('回收本机原件'),
  recycle_remote: t('回收 NAS 原件'),
};
</script>

<template>
  <div class="moves" :aria-label="completed ? t('已移动项目') : t('选择要确认的变更')">
    <component
      :is="completed ? 'div' : 'label'"
      v-for="(entry, i) in entries"
      :key="entry.path"
      class="move"
      :class="{
        selected: !completed && selected.includes(i),
        recycle: entry.action.startsWith('recycle'),
      }"
    >
      <input v-if="!completed" type="checkbox" :value="i" v-model="selected" :disabled="disabled" />
      <span class="operation">
        <component :is="entry.action.endsWith('remote') ? Cloud : HardDrive" />
        {{ labels[entry.action] }}
        <small v-if="entry.directory"><Folder />{{ t('含目录共 {0} 项', entry.count) }}</small>
      </span>
      <span class="move-path">
        <bdi>{{ entry.path }}</bdi>
        <span
          ><ArrowRight /><bdi>{{ entry.to }}</bdi></span
        >
      </span>
      <component
        v-if="completed"
        class="result-mark"
        :is="entry.action.startsWith('recycle') ? ArchiveRestore : MoveRight"
      />
    </component>
  </div>
</template>

<style scoped>
.moves {
  margin: 10px 0;
  overflow: auto;
  max-height: min(28vh, 248px);
  border: 1px solid var(--line);
  border-radius: 12px;
  font-size: 13px;
}
.moves .move {
  display: grid;
  grid-template-columns: 18px 145px minmax(0, 1fr);
  align-items: center;
  padding: 11px 13px;
  gap: 10px;
  margin: 0;
  font-size: 13px;
  font-weight: 400;
}
.moves div.move {
  grid-template-columns: 145px minmax(0, 1fr) 18px;
}
.move + .move {
  border-top: 1px solid var(--line);
}
label.move {
  cursor: pointer;
}
label.move:hover {
  background: var(--tint);
}
label.move.selected {
  background: var(--pressed);
}
.move input[type='checkbox'] {
  width: 16px;
  height: 16px;
  accent-color: var(--brand);
  margin: 0;
  cursor: pointer;
  padding: 0;
}
.move input:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 3px;
}
.operation,
.move-path span,
small {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}
.operation {
  color: var(--accent);
  font-weight: 600;
}
.recycle .operation {
  color: var(--warn);
}
.move svg {
  width: 15px;
  height: 15px;
}
.move-path {
  min-width: 0;
  line-height: 1.55;
  color: var(--fg);
}
.move-path span {
  color: var(--secondary);
  flex-wrap: nowrap;
}
.move-path bdi {
  overflow-wrap: anywhere;
  white-space: pre-wrap;
  user-select: text;
}
.operation small {
  flex-basis: 100%;
  font-weight: 400;
  font-size: 11px;
}
.result-mark {
  color: var(--good);
}
@media (max-height: 680px) {
  .moves {
    max-height: 156px;
  }
}
</style>
