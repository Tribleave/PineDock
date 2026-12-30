<script setup lang="ts">
import LocalFolder from './LocalFolder.vue';
import DraftRecovery from './DraftRecovery.vue';
import FolderManager from './FolderManager.vue';
import { t } from './i18n';
import { computed } from 'vue';
import { HardDrive } from '@lucide/vue';
import { type State, type Link, spaceTitle } from './drive';
const props = defineProps<{ state: State; busy: boolean }>();
const emit = defineEmits<{
  sync: [folder: number];
  toggle: [action: 'mount' | 'unmount', folder?: number];
  save: [links: Link[]];
  action: [action: 'mount' | 'unmount'];
  close: [];
  connect: [];
  refreshed: [state: State];
}>();
const locations = computed(() => {
  const state = props.state;
  const rows = state.demo ? [] : state.links || [];
  if (!rows.length)
    return [
      {
        title: state.spaces.find((s) => s.id === state.space)?.name || t('根目录'),
        path: state.mountpoint,
        name: undefined,
      },
    ];
  return rows.map((link, index) => {
    const space = state.spaces.find((s) => s.id === link.space);
    return {
      title:
        (space ? spaceTitle(space) : link.space) + ' · ' + (link.path === '/' ? t('根目录') : link.path),
      path: state.locations?.[index]?.local || state.mountpoint + '/' + link.name,
      name: link.name,
    };
  });
});
</script>
<template>
  <FolderManager
    v-if="state.perFolder"
    :state="state"
    :busy="busy"
    @refreshed="emit('refreshed', $event)"
    @connect="emit('connect')"
    @save="emit('save', $event)"
    @close="emit('close')"
    @sync="emit('sync', $event)"
    @toggle="(action, i) => emit('toggle', action, i)"
  />
  <div class="mapping" v-else>
    <h2 id="modal-title"><HardDrive />{{ t('文件夹设置') }}</h2>
    <div class="mounted-folders">
      <DraftRecovery v-if="state.pendingEdits" :state="state" @refreshed="emit('refreshed', $event)" />
      <div class="mounted-location" v-for="row in locations" :key="row.path">
        <div class="source">
          <bdi>NAS · {{ row.title }}</bdi>
          <span>{{ t('按需只读') }}</span>
        </div>
        <div class="destination">
          <span>{{ t('本机') }}</span>
          <LocalFolder v-if="state.mounted" :path="row.path" :name="row.name" />
          <bdi v-else dir="ltr">{{ row.path }}</bdi>
        </div>
      </div>
    </div>
    <p v-if="!state.mounted && state.mountReason">{{ state.mountReason }}</p>
    <div class="actions">
      <button class="btn" @click="emit('close')">{{ t('关闭') }}</button>
      <button
        class="btn"
        v-if="!state.demo && !state.mounted"
        :disabled="busy || !!state.tasks.length"
        @click="emit('connect')"
      >
        {{ t('重新连接并设置') }}
      </button>
      <button
        class="btn primary"
        v-if="state.mounted || !state.mountReason"
        :disabled="busy"
        @click="emit('action', state.mounted ? 'unmount' : 'mount')"
      >
        {{ state.mounted ? t('卸载') : t('只读挂载') }}
      </button>
    </div>
  </div>
</template>
<style scoped>
.mounted-folders {
  margin: 12px 0 18px;
}
.mounted-location {
  padding: 12px 0;
  border-top: 1px solid var(--line);
  font-size: 14px;
  overflow-wrap: anywhere;
}
h2,
.source,
.destination {
  display: flex;
  gap: 8px;
  align-items: center;
}
.source {
  justify-content: space-between;
  flex-wrap: wrap;
  font-weight: 600;
  margin-bottom: 8px;
}
.source span,
.destination span {
  color: var(--secondary);
  font-weight: 400;
  font-size: 13px;
  flex-shrink: 0;
}
.destination bdi {
  min-width: 0;
  user-select: text;
}
.actions {
  flex-wrap: wrap;
}
</style>
