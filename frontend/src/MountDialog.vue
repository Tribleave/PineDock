<script setup lang="ts">
import { t, locale } from './i18n';
import { ref, computed } from 'vue';
import { HardDrive, Trash2, Plus, FolderTree } from '@lucide/vue';
import { type State, type Link, spaceTitle } from './drive';
const props = defineProps<{ state: State; path: string; busy: boolean }>();
const emit = defineEmits<{ save: [links: Link[]]; action: [action: 'mount' | 'unmount']; close: [] }>();
const links = ref((props.state.links || []).map((l) => ({ ...l })));
const dirty = computed(() => JSON.stringify(links.value) !== JSON.stringify(props.state.links || []));
function add() {
  const space = props.state.spaces.find((s) => s.id === props.state.space);
  if (!space) return;
  const path = props.path;
  links.value.push({
    space: space.id,
    name: path === '/' ? (space.personal ? 'Personal' : space.name) : path.split('/').pop()!,
    path,
  });
}
</script>
<template>
  <div class="mapping">
    <div class="medal"><HardDrive /></div>
    <h2 id="modal-title">{{ state.mounted ? t('已挂载到本机') : t('挂载到本机') }}</h2>
    <code>{{ state.mountpoint }}</code>
    <p>{{ t('文件管理器只读挂载，读取时下载整个文件。缩略图也可能触发下载。') }}</p>
    <template v-if="!state.demo">
      <div class="link-table" v-if="links.length">
        <div class="map-row">
          <b>{{ t('空间') }}</b><b>{{ t('远端目录') }}</b
          ><b>{{ t('本地目录名') }}</b>
        </div>
        <div class="map-row" v-for="(link, i) in links" :key="i">
          <select v-model="link.space" :aria-label="t('空间')" :disabled="state.mounted">
            <option v-for="s in state.spaces" :value="s.id" :key="s.id">{{ spaceTitle(s) }}</option>
          </select>
          <input
            v-model="link.path"
            :disabled="state.mounted"
            :title="link.path"
            :aria-label="t('远端目录')"
            placeholder="/"
          />
          <input
            v-model="link.name"
            :disabled="state.mounted"
            :title="link.name"
            :aria-label="t('本地目录名')"
          />
          <button v-if="!state.mounted" class="icon" :title="t('移除映射')" @click="links.splice(i, 1)">
            <Trash2 />
          </button>
        </div>
      </div>
      <button v-if="!state.mounted" class="btn add" @click="add"><Plus />{{ t('添加当前目录') }}</button>
      <p v-if="state.mounted"><FolderTree /> {{ t('如需修改目录映射，请先卸载。') }}</p>
      <p v-else>{{ t('可添加多个空间或子目录。移除映射会保留本地缓存和 NAS 文件。') }}</p>
    </template>
    <p class="reason" v-if="!state.mounted && state.mountReason">{{ state.mountReason }}</p>
    <div class="actions">
      <button class="btn" @click="emit('close')">{{ t('关闭') }}</button>
      <button
        class="btn primary"
        v-if="dirty"
        :disabled="busy || !links.length"
        @click="emit('save', links)"
      >
        {{ t('保存映射') }}
      </button>
      <button
        class="btn primary"
        v-else-if="state.mounted || !state.mountReason"
        :disabled="busy"
        @click="emit('action', state.mounted ? 'unmount' : 'mount')"
      >
        {{ state.mounted ? t('卸载') : t('只读挂载') }}
      </button>
    </div>
  </div>
</template>
<style scoped>
.link-table {
  max-height: 255px;
  overflow: auto;
}
.map-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) minmax(0, 1fr) 32px;
  gap: 8px;
  align-items: center;
  margin-bottom: 7px;
}
.map-row b {
  font-weight: 500;
  color: var(--secondary);
  font-size: 12px;
}
.map-row input,
.map-row select {
  padding: 8px 7px;
  background: var(--bar);
  border-radius: 7px;
  border: 1px solid var(--line);
  font: inherit;
  font-size: 13px;
  color: inherit;
  min-width: 0;
  margin: 0;
  height: 36px;
}
.map-row select {
  padding: 0 4px;
  line-height: normal;
}
.add {
  margin-top: 8px;
  color: var(--accent);
}
.mapping .reason {
  color: var(--warn);
  font-size: 12px;
}
.mapping code {
  user-select: text;
}
</style>
