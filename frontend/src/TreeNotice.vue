<script setup lang="ts">
import { LoaderCircle, RefreshCw, ChevronDown } from '@lucide/vue';
import { t } from './i18n';
defineProps<{ kind: 'loading' | 'empty' | 'more' | 'error'; error: string }>();
defineEmits<{ retry: []; more: [] }>();
</script>
<template>
  <div class="tree-note" role="status">
    <template v-if="kind === 'loading'"><LoaderCircle />{{ t('正在读取目录') }}</template>
    <template v-else-if="kind === 'error'">
      <span>{{ error }}</span>
      <button @click="$emit('retry')"><RefreshCw />{{ t('重试') }}</button>
    </template>
    <button v-else-if="kind === 'more'" @click="$emit('more')">
      <ChevronDown />{{ t('显示更多') }}
    </button>
    <template v-else>{{ t('此文件夹为空') }}</template>
  </div>
</template>
<style scoped>
.tree-note {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  padding: 8px 4px 8px min(calc(34px + var(--level, 0) * 18px), 30%);
  color: var(--secondary);
  font-size: 13px;
  overflow-wrap: anywhere;
}
.tree-note button {
  color: var(--accent);
}
.tree-note svg {
  width: 15px;
  height: 15px;
}
.tree-note span {
  color: var(--warn);
}
</style>
