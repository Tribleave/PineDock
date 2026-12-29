<script setup lang="ts">
import { ref, onMounted } from 'vue';
import { LoaderCircle } from '@lucide/vue';
import { command } from './drive';
import { t } from './i18n';

const emit = defineEmits<{ done: [] }>();
const busy = ref(false),
  error = ref('');

// Enrolling a folder never starts a recursive reconciliation.
async function mount() {
  if (busy.value) return;
  busy.value = true;
  error.value = '';
  try {
    await command('mount');
    emit('done');
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}
onMounted(mount);
</script>
<template>
  <div class="backdrop folder-start">
    <div class="dialog" role="dialog" aria-modal="true">
      <h2 v-if="busy"><LoaderCircle class="rotating" />{{ t('正在挂载') }}</h2>
      <p v-if="error" role="alert">{{ error }}</p>
      <div class="actions" v-if="error">
        <button type="button" class="btn" @click="emit('done')">{{ t('跳过') }}</button>
        <button type="button" class="btn primary" @click="mount">{{ t('重试') }}</button>
      </div>
    </div>
  </div>
</template>
<style scoped>
.folder-start {
  z-index: 10;
}
.folder-start h2 {
  display: flex;
  gap: 10px;
  align-items: center;
  flex-wrap: wrap;
}
.folder-start p {
  color: var(--warn);
}
</style>
