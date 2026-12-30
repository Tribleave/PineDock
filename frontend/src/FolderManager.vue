<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { ArrowLeftRight, Cloud, FolderCog, HardDrive, Pencil, LockKeyhole } from '@lucide/vue';
import { t } from './i18n';
import { spaceTitle, type Link, type State, type Mapping } from './drive';
import { initialMappings, issue, modeTitle, isMount } from './folders';
import LocalFolder from './LocalFolder.vue';
import FolderEditor from './FolderEditor.vue';
const props = defineProps<{ state: State; busy: boolean }>();
const emit = defineEmits<{
  save: [links: Link[]];
  toggle: [action: 'mount' | 'unmount', folder?: number];
  sync: [folder: number];
  close: [];
  connect: [];
}>();
const rows = ref<Mapping[]>([]),
  editing = ref(false),
  choosing = ref(false);
const issueText = computed(() => issue(rows.value, props.state.spaces, props.state.mountpoint));
const activeLocations = computed(
  () => props.state.locations?.filter((l) => l.mounted).map((l) => l.local!) || [],
);
const locked = computed(() => [...activeLocations.value, ...props.state.tasks.map((t) => t.local)]);
const byId = (id: string) => props.state.spaces.find((s) => s.id === id)!;
const location = (index: number) => props.state.locations?.[index];
const job = (index: number) => props.state.tasks.find((t) => t.local === location(index)?.local);
function edit() {
  rows.value = initialMappings(props.state.spaces, props.state.links, !props.state.mountReason);
  editing.value = true;
  choosing.value = false;
}
watch(
  () => props.state.links,
  () => {
    editing.value = false;
  },
);
</script>
<template>
  <div class="mapping">
    <h2 id="modal-title"><FolderCog />{{ t('文件夹设置') }}</h2>
    <template v-if="editing">
      <FolderEditor
        v-model="rows"
        :locked="locked"
        :spaces="state.spaces"
        :point="state.mountpoint"
        :setup="false"
        :busy="busy"
        :mountable="!state.mountReason"
        @editing="choosing = $event"
      />
      <p v-if="issueText" role="alert">{{ issueText }}</p>
      <div class="actions">
        <button class="btn" :disabled="busy" @click="editing = false">{{ t('取消') }}</button>
        <button
          class="btn primary"
          :disabled="busy || !!issueText || choosing"
          @click="emit('save', rows)"
        >
          {{ t('保存') }}
        </button>
      </div>
    </template>
    <template v-else>
      <div class="mounted-folders">
        <div class="mounted-location" v-for="(link, index) in state.links" :key="index">
          <div class="map-head">
            <bdi>{{ spaceTitle(byId(link.space)) }}{{ link.path === '/' ? '' : ' · ' + link.path }}</bdi>
            <span class="mode" :class="{ running: location(index)?.mounted || job(index)?.active }">
              <HardDrive v-if="link.mode === 'mount'" />
              <ArrowLeftRight v-else-if="link.mode === 'sync' || link.mode === 'lazy'" />
              <Cloud v-else-if="link.mode === 'upload'" /><LockKeyhole v-else />
              {{ modeTitle(link.mode!) }}
            </span>
            <button
              class="btn toggle-folder"
              v-if="isMount(link)"
              :disabled="
                busy ||
                (!location(index)?.mounted &&
                  (!!state.mountReason ||
                    !!location(index)?.pendingEdits ||
                    (link.mode === 'lazy' && !state.online)))
              "
              @click="emit('toggle', location(index)?.mounted ? 'unmount' : 'mount', index)"
            >
              {{ location(index)?.mounted ? t('卸载') : t('挂载') }}
            </button>
            <button
              v-if="link.mode === 'sync'"
              class="btn start-folder"
              :disabled="busy || !state.online"
              @click="emit('sync', index)"
            >
              {{ job(index)?.active ? t('核对变更') : t('开始同步') }}
            </button>
          </div>
          <span class="draft-count" v-if="location(index)?.pendingEdits">
            {{ t('待恢复的改动 · {0}', location(index)?.pendingEdits || 0) }}
          </span>
          <template v-if="location(index)?.local">
            <LocalFolder
              v-if="location(index)?.mounted || link.mode === 'sync'"
              :path="location(index)!.local!"
              :folder="index"
            />
            <bdi class="path" v-else>{{ location(index)?.local }}</bdi>
          </template>
        </div>
        <div class="mounted-location" v-if="state.recoveryFolder">
          <strong>{{ t('待恢复的改动 · {0}', state.pendingEdits || 0) }}</strong>
          <LocalFolder :path="state.recoveryFolder" area="pending" />
        </div>
        <div class="mounted-location" v-if="state.historyFolder">
          <strong>{{ t('覆盖前的版本') }}</strong>
          <LocalFolder :path="state.historyFolder" area="history" />
        </div>
      </div>
      <p v-if="state.mountReason && state.links.some(isMount)">
        {{ state.mountReason }}
      </p>
      <div class="actions">
        <button
          v-if="!state.mounted && !state.tasks.length && !state.online"
          type="button"
          class="btn"
          :disabled="busy"
          @click="emit('connect')"
        >
          {{ t('重新连接并设置') }}
        </button>
        <button v-if="state.online" type="button" class="btn" :disabled="busy" @click="edit">
          <Pencil />{{ t('编辑') }}
        </button>
        <button
          v-if="activeLocations.length > 1"
          type="button"
          class="btn"
          :disabled="busy"
          @click="emit('toggle', 'unmount')"
        >
          {{ t('全部卸载') }}
        </button>
        <button
          class="btn"
          v-else-if="!state.mounted && state.links.filter(isMount).length > 1"
          :disabled="busy || !!state.mountReason || state.locations?.some((l) => !!l.pendingEdits)"
          @click="emit('toggle', 'mount')"
        >
          {{ t('全部挂载') }}
        </button>
        <button class="btn primary" type="button" :disabled="busy" @click="emit('close')">
          {{ t('完成') }}
        </button>
      </div>
    </template>
  </div>
</template>
<style scoped>
.mapping h2,
.map-head,
.mode {
  display: flex;
  align-items: center;
  gap: 8px;
}
.mapping h2 {
  margin: 0 28px 20px 0;
}
.mapping h2 svg {
  color: var(--accent);
  width: 21px;
  height: 21px;
}
.mounted-location {
  padding: 14px 0;
  border-top: 1px solid var(--line);
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
}
.map-head {
  flex-wrap: wrap;
  gap: 5px 12px;
}
.draft-count {
  color: var(--accent);
  font-size: 12px;
}
.map-head bdi {
  font-weight: 600;
  font-size: 14px;
  flex: 1 1 156px;
  overflow-wrap: anywhere;
  min-width: 0;
}
.mode {
  font-size: 12px;
  color: var(--secondary);
  gap: 5px;
}
.mode.running {
  color: var(--good);
}
.mode svg {
  width: 15px;
  height: 15px;
}
.map-head .btn {
  font-size: 12px;
  height: 30px;
  min-height: 30px;
  padding: 4px 10px;
}
.mapping .path {
  font-size: 14px;
  color: var(--secondary);
  overflow-wrap: anywhere;
  user-select: text;
}
.mapping .actions {
  flex-wrap: wrap;
  border-top: 1px solid var(--line);
  margin-top: 12px;
  padding-top: 14px;
}
.mapping p[role='alert'] {
  color: var(--warn);
}
</style>
