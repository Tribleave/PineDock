<script setup lang="ts">
import { computed, ref } from 'vue';
import { ChevronRight, Check, Folder, FolderOpen, LoaderCircle, RotateCw } from '@lucide/vue';
import { t } from './i18n';
import { command, type FileItem, type Space, spaceTitle } from './drive';
import { useTree, pageSize } from './tree';
import TreeNotice from './TreeNotice.vue';

const props = defineProps<{ space: Space; path: string; setup: boolean }>();
const emit = defineEmits<{ select: [path: string]; close: [] }>();
const chosen = ref(props.path);
const roots = computed(() => [
  { path: '/', name: spaceTitle(props.space), dir: true, rev: props.space.id } as FileItem,
]);
const tree = useTree(
  () => roots.value,
  (a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }),
  async (path) =>
    (
      await command<{ entries: FileItem[] }>(props.setup ? 'setup_folders' : 'folders', {
        space: props.space.id,
        path,
      })
    ).entries,
);
const rows = tree.rows;
void tree.expand('/');
</script>
<template>
  <div class="folder-picker" @keydown.esc.stop="emit('close')">
    <div class="picker-list">
      <template v-for="row in rows" :key="row.key">
        <TreeNotice
          v-if="row.kind !== 'node'"
          :kind="row.kind"
          :error="row.branch.error"
          :style="{ '--level': row.level }"
          @retry="tree.expand(row.item.path)"
          @more="row.branch.limit += pageSize"
        />
        <div
          v-else
          class="pick-row"
          :class="{ selected: chosen === row.item.path }"
          :style="{ '--level': row.level }"
        >
          <button
            type="button"
            class="expander"
            :aria-label="row.item.name"
            :aria-expanded="!!row.branch"
            @click="tree.toggle(row.item.path)"
          >
            <LoaderCircle v-if="row.branch?.pending" class="spin" />
            <RotateCw v-else-if="row.branch?.error" @click.stop="tree.expand(row.item.path)" />
            <ChevronRight v-else :class="{ down: row.branch }" />
          </button>
          <button
            type="button"
            class="pick-name"
            :title="row.item.path"
            :aria-pressed="chosen === row.item.path"
            @click="chosen = row.item.path"
            @dblclick="tree.toggle(row.item.path)"
            @keydown.right.prevent="tree.expand(row.item.path)"
            @keydown.left.prevent="tree.collapse(row.item.path)"
          >
            <component :is="row.branch ? FolderOpen : Folder" /><span class="cut">{{
              row.item.name
            }}</span
            ><Check v-if="chosen === row.item.path" />
          </button>
        </div>
      </template>
    </div>
    <div class="picker-actions">
      <bdi class="cut" :title="chosen">{{ chosen }}</bdi>
      <button type="button" class="btn" @click="emit('close')">{{ t('取消') }}</button>
      <button type="button" class="btn primary" @click="emit('select', chosen)">{{ t('选择') }}</button>
    </div>
  </div>
</template>
<style scoped>
.folder-picker {
  padding: 6px;
  border: 1px solid var(--line);
  border-radius: 10px;
  min-width: 0;
  background: var(--base);
  margin: 6px 0;
}
.picker-list {
  max-height: min(34vh, 252px);
  overflow: auto;
  overscroll-behavior: contain;
}
.pick-row,
.pick-name,
.expander,
.picker-actions {
  display: flex;
  align-items: center;
}
.pick-row {
  padding-left: min(calc(var(--level) * 15px), 30%);
  border-radius: 7px;
}
.pick-row:hover {
  background: var(--bar);
}
.pick-row.selected {
  background: var(--pressed);
  color: var(--accent);
}
.expander {
  justify-content: center;
  flex: none;
  width: 26px;
  height: 32px;
  color: var(--secondary);
}
.expander svg {
  width: 14px;
}
.down {
  transform: rotate(90deg);
}
.pick-name {
  flex: 1;
  min-width: 0;
  gap: 7px;
  min-height: 33px;
  text-align: left;
  padding-right: 6px;
}
.pick-name svg {
  width: 16px;
  color: var(--accent);
}
.pick-name .cut {
  flex: 1;
}
.picker-actions {
  border-top: 1px solid var(--line);
  margin-top: 6px;
  gap: 6px;
  padding: 7px 2px 2px;
  flex-wrap: wrap;
}
.picker-actions bdi {
  flex: 1;
  min-width: 0;
  padding: 0 4px;
  color: var(--secondary);
}
.picker-actions .btn {
  padding: 5px 9px;
  min-height: 29px;
  height: auto;
  font-size: 13px;
}
@media (max-width: 460px) {
  .picker-actions bdi {
    flex-basis: 100%;
  }
}
</style>
