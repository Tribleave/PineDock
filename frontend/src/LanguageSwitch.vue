<script setup lang="ts">
import { Languages, ChevronDown } from '@lucide/vue';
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
    <div class="language-control">
      <Languages aria-hidden="true" />
      <select :title="t('语言')" :aria-label="t('语言')" :value="language" @change="select">
        <option value="system">{{ t('跟随系统') }}</option>
        <option value="zh-CN">{{ t('简体中文') }}</option>
        <option value="en">English</option>
      </select>
      <ChevronDown aria-hidden="true" />
    </div>
    <small v-if="failure" role="alert">{{ failure }}</small>
  </div>
</template>
<style scoped>
.language-control {
  position: relative;
  display: flex;
  align-items: center;
  color: var(--secondary);
}
.language-control select {
  appearance: none;
  -webkit-appearance: none;
  cursor: pointer;
  border: 1px solid var(--line);
  background: var(--base);
  font: inherit;
  font-weight: 500;
  font-size: 14px;
  color: inherit;
  letter-spacing: 0;
  min-height: 40px;
  padding: 0 32px 0 38px;
  border-radius: 12px;
  line-height: 1.5;
}
.language-control svg {
  position: absolute;
  pointer-events: none;
  left: 12px;
}
.language-control svg:last-child {
  width: 16px;
  left: auto;
  right: 10px;
}
.language-control select:hover {
  background: var(--pressed);
}
.language-control select:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}
small {
  color: var(--warn);
}
@media (max-width: 440px) {
  .language-control {
    width: 40px;
    height: 40px;
    overflow: hidden;
    justify-content: center;
    border-radius: 12px;
    background: var(--base);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  .language-control:hover {
    background: var(--pressed);
    color: var(--accent);
  }
  .language-control:focus-within {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .language-control svg {
    position: static;
  }
  .language-control svg:last-child {
    display: none;
  }
  .language-control select {
    position: absolute;
    inset: 0;
    width: 100%;
    min-width: 0;
    max-width: 100%;
    height: 100%;
    padding: 0;
    opacity: 0;
  }
}
</style>
