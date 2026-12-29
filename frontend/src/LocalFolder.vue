<script setup lang="ts">
import { ref } from 'vue';
import { FolderOpen, Terminal } from '@lucide/vue';
import { t } from './i18n';
import { command } from './drive';

const props = defineProps<{
  path: string;
  name?: string;
  task?: string;
  folder?: number;
  area?: 'pending' | 'history';
}>();
const error = ref('');
async function launch(app: 'files' | 'terminal') {
  error.value = '';
  try {
    await command('open_location', {
      app,
      name: props.name,
      task: props.task,
      folder: props.folder,
      area: props.area,
    });
  } catch (e) {
    error.value = String(e);
  }
}
</script>
<template>
  <div class="local-folder">
    <bdi :title="path">{{ path }}</bdi>
    <div class="open-tools">
      <button
        class="icon"
        :aria-label="t('在文件管理器中打开')"
        :title="t('在文件管理器中打开')"
        @click="launch('files')"
      >
        <FolderOpen />
      </button>
      <button
        class="icon"
        :aria-label="t('在终端中打开')"
        :title="t('在终端中打开')"
        @click="launch('terminal')"
      >
        <Terminal />
      </button>
    </div>
    <small v-if="error" role="alert">{{ error }}</small>
  </div>
</template>
<style scoped>
.local-folder {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 10px;
  align-items: center;
  min-width: 0;
  width: 100%;
}
bdi {
  user-select: text;
  flex: 1 1 150px;
  min-width: 0;
  font-size: 14px;
  font-weight: 400;
  color: var(--fg);
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}
.open-tools {
  display: flex;
  gap: 4px;
  color: var(--secondary);
}
.open-tools button:hover {
  background: var(--pressed);
}
small {
  color: var(--warn);
  width: 100%;
  white-space: normal;
}
</style>
