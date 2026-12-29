<script setup lang="ts">
import { nextTick, ref, computed, onMounted } from 'vue';
import { FolderPlus, Pencil, Trash2, RotateCcw } from '@lucide/vue';
import type { ItemChange } from './items';
import { t } from './i18n';
const props = defineProps<{
  op: ItemChange;
  space?: string;
  item: { name: string; dir: boolean; path: string };
}>();
const emit = defineEmits<{ save: [name: string]; close: [] }>();
const value = ref(props.op === 'mkdir' ? '' : props.item.name);
const input = ref<HTMLInputElement>();
const cancel = ref<HTMLButtonElement>();
const valid = computed(
  () =>
    props.op === 'recycle' ||
    (!!value.value &&
      value.value === value.value.trim() &&
      !/[/\\\u0000-\u001f\u007f]/.test(value.value) &&
      !['.', '..'].includes(value.value) &&
      new TextEncoder().encode(value.value).length <= 255 &&
      (props.op !== 'rename' || value.value !== props.item.name)),
);
const title = computed(
  () =>
    ({ mkdir: t('新建文件夹'), rename: t('重命名'), restore: t('还原'), recycle: t('移入回收区') })[
      props.op
    ],
);
onMounted(async () => {
  await nextTick();
  if (props.op === 'recycle') cancel.value?.focus();
  input.value?.focus();
  const end = props.item.dir ? -1 : value.value.lastIndexOf('.');
  input.value?.setSelectionRange(0, end > 0 ? end : value.value.length);
});
</script>
<template>
  <form class="item-dialog" @submit.prevent="valid && emit('save', value)">
    <div class="medal">
      <component :is="{ mkdir: FolderPlus, rename: Pencil, restore: RotateCcw, recycle: Trash2 }[op]" />
    </div>
    <h2 id="modal-title">{{ title }}</h2>
    <p class="item-path" v-if="op === 'recycle' || op === 'mkdir'" dir="auto">
      <bdi>{{ space }}</bdi
      >{{ item.path === '/' && space ? '' : item.path }}
    </p>
    <label v-if="op !== 'recycle'">
      {{ item.dir ? t('文件夹名称') : t('文件名') }}
      <input ref="input" v-model="value" autocomplete="off" spellcheck="false" />
    </label>
    <div class="actions">
      <button ref="cancel" class="btn" type="button" @click="emit('close')">{{ t('取消') }}</button>
      <button
        class="btn primary"
        :class="{ discard: op === 'recycle' }"
        type="submit"
        :disabled="!valid"
      >
        {{ op === 'rename' ? t('保存') : title }}
      </button>
    </div>
  </form>
</template>
<style scoped>
.item-path {
  overflow-wrap: anywhere;
  color: var(--secondary);
}
.item-dialog .discard {
  background: #b33341;
  border-color: #b33341;
  color: #fff;
}
.item-dialog input {
  display: block;
  width: 100%;
  margin-top: 8px;
}
</style>
