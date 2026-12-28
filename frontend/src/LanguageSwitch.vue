<script setup lang="ts">
import { Languages } from '@lucide/vue';
import { language, t, changeLanguage } from './i18n';
import { ref } from 'vue';
const failure = ref('');
async function select(e: Event) {
  const target = e.target as HTMLSelectElement;
  failure.value = '';
  try {
    await changeLanguage(target.value);
  } catch (err) {
    target.value = language.value;
    failure.value = String(err);
  }
}
</script>
<template>
  <div class="language">
    <Languages /><select :aria-label="t('语言')" :value="language" @change="select">
      <option value="system">{{ t('跟随系统') }}</option>
      <option value="zh-CN">{{ t('简体中文') }}</option>
      <option value="en">English</option></select
    ><small v-if="failure" role="alert">{{ failure }}</small>
  </div>
</template>
<style scoped>
.language {
  display: flex;
  gap: 6px;
  align-items: center;
  color: var(--secondary);
}
.language select {
  border: 1px solid var(--line);
  background: var(--base);
  font: inherit;
  font-size: 13px;
  color: inherit;
  letter-spacing: 0;
  padding: 6px;
  border-radius: 8px;
}
small {
  color: var(--warn);
}
</style>
