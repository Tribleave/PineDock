<script setup lang="ts">
import LocalFolder from './LocalFolder.vue';
import FolderManager from './FolderManager.vue';
import { t } from './i18n';
import { ref, computed } from 'vue';
import { HardDrive, Trash2, Plus } from '@lucide/vue';
import { type State, type Link, spaceTitle } from './drive';
const props = defineProps<{ state: State; path: string; busy: boolean }>();
const emit = defineEmits<{
  sync: [folder: number];
  toggle: [action: 'mount' | 'unmount', folder?: number];
  save: [links: Link[]];
  action: [action: 'mount' | 'unmount'];
  close: [];
}>();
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
  <FolderManager
    v-if="state.perFolder"
    :state="state"
    :busy="busy"
    @save="emit('save', $event)"
    @close="emit('close')"
    @sync="emit('sync', $event)"
    @toggle="(action, i) => emit('toggle', action, i)"
  />
  <div class="mapping" v-else>
    <div class="medal"><HardDrive /></div>
    <h2 id="modal-title">{{ state.mounted ? t('已挂载到本机') : t('挂载到本机') }}</h2>
    <div class="mounted-folders" v-if="state.mounted">
      <div class="mounted-location">
        <b>{{ t('本地位置') }}</b>
        <LocalFolder :path="state.mountpoint" />
      </div>
      <div class="mounted-location" v-for="link in links" :key="link.name">
        <b
          >{{ state.spaces.filter((s) => s.id === link.space).map(spaceTitle)[0]
          }}{{ link.path === '/' ? '' : ' · ' + link.path }}</b
        >
        <LocalFolder :path="state.mountpoint + '/' + link.name" :name="link.name" />
      </div>
    </div>
    <code v-else>{{ state.mountpoint }}</code>
    <template v-if="!state.demo && !state.mounted">
      <div class="link-table" v-if="links.length">
        <div class="map-row">
          <b>{{ t('空间') }}</b><b>{{ t('远端目录') }}</b
          ><b>{{ t('本地目录名') }}</b>
        </div>
        <div class="map-row" v-for="(link, i) in links" :key="i">
          <label
            ><span>{{ t('空间') }}</span
            ><select v-model="link.space" :aria-label="t('空间')" :disabled="state.mounted">
              <option v-for="s in state.spaces" :value="s.id" :key="s.id">{{ spaceTitle(s) }}</option>
            </select></label
          >
          <label
            ><span>{{ t('远端目录') }}</span
            ><input
              v-model="link.path"
              :disabled="state.mounted"
              :title="link.path"
              :aria-label="t('远端目录')"
              placeholder="/"
          /></label>
          <label
            ><span>{{ t('本地目录名') }}</span
            ><input
              v-model="link.name"
              :disabled="state.mounted"
              :title="link.name"
              :aria-label="t('本地目录名')"
          /></label>
          <button v-if="!state.mounted" class="icon" :title="t('移除映射')" @click="links.splice(i, 1)">
            <Trash2 />
          </button>
        </div>
      </div>
      <button v-if="!state.mounted" class="btn add" @click="add"><Plus />{{ t('添加当前目录') }}</button>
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
.mounted-folders {
  margin: 12px 0 18px;
}
.mounted-location {
  padding: 12px 0;
  border-top: 1px solid var(--line);
}
.mounted-location b {
  font-size: 13px;
  color: var(--secondary);
  overflow-wrap: anywhere;
}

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
.map-row label {
  min-width: 0;
  margin: 0;
}
.map-row label span {
  display: none;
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
  width: 100%;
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
  margin-bottom: 18px;
}
@media (max-width: 560px) {
  .link-table {
    max-height: min(52vh, 500px);
  }
  .map-row:first-child {
    display: none;
  }
  .map-row {
    position: relative;
    grid-template-columns: minmax(0, 1fr);
    border-bottom: 1px solid var(--line);
    padding: 8px 2px 14px;
  }
  .map-row label span {
    display: block;
    padding-bottom: 4px;
  }
  .map-row label:first-child span {
    padding-right: 34px;
  }
  .map-row button {
    position: absolute;
    right: 0;
    top: 0;
  }
}
</style>
