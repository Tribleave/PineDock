// SPDX-License-Identifier: MIT
import { invoke } from '@tauri-apps/api/core';
import { computed, ref, watchEffect } from 'vue';
import messages from '../../locales/en.json';
const en: Record<string, string> = messages;
export const language = ref('system');
const system = ref(navigator.language?.startsWith('zh') ? 'zh-CN' : 'en');
export const locale = computed(() => (language.value === 'system' ? system.value : language.value));
watchEffect(() => (document.documentElement.lang = locale.value));
export function configure(value?: string, fallback?: string) {
  if (fallback) system.value = fallback;
  if (value) language.value = value;
}
export async function changeLanguage(value: string) {
  await invoke('perform', { action: 'language', kw: { language: value } });
  language.value = value;
}
export function t(key: string, ...values: (number | string)[]) {
  const text = locale.value === 'en' ? (en[key] ?? key) : key;
  return text.replace(/\{(\d+)\}/g, (_, n) => String(values[Number(n)] ?? ''));
}
