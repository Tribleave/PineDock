<script setup lang="ts">
import { ref, watch } from 'vue';
import {
  ChevronDown,
  FolderOpen,
  FolderTree,
  Plus,
  RotateCcw,
  Trash2,
  Pencil,
  Check,
  UsersRound,
  UserRound,
} from '@lucide/vue';
import { t } from './i18n';
import { command, spaceTitle, type Mapping, type Space, type FolderMode } from './drive';
import { defaultName, uniqueName, modeTitle, hasLocation } from './folders';
import FolderPicker from './FolderPicker.vue';

const rows = defineModel<Mapping[]>({ required: true });
const props = defineProps<{
  spaces: Space[];
  point: string;
  setup: boolean;
  mountable: boolean;
  busy: boolean;
  locked?: string[];
}>();
const emit = defineEmits<{ editing: [active: boolean] }>();
const server = ref(-1),
  editingName = ref(-1),
  choosing = ref(false),
  failure = ref('');
// Lock the original rows, not any new row that temporarily spells the
// same path while the user is typing a different destination.
const lockedRows = new Set(
  rows.value.filter(
    (row) => hasLocation(row) && props.locked?.includes(row.local || props.point + '/' + row.name),
  ),
);
const adding = ref(false);
const modes: FolderMode[] = ['mount', 'lazy', 'browse', 'upload', 'sync'];
const spaceFor = (row: Mapping) => props.spaces.find((s) => s.id === row.space)!;
const local = (row: Mapping) => row.local || props.point + '/' + row.name;

function reset() {
  adding.value = false;
  server.value = editingName.value = -1;
  failure.value = '';
}
watch([server, editingName, choosing], () =>
  emit('editing', server.value !== -1 || editingName.value !== -1 || choosing.value),
);
function add(space: Space) {
  const name = uniqueName(defaultName(space), rows.value);
  rows.value.push({ space: space.id, mode: props.mountable ? 'mount' : 'browse', path: '/', name });
  reset();
  server.value = rows.value.length - 1;
  adding.value = true;
}
function cancelRemote() {
  if (adding.value && server.value >= 0) rows.value.splice(server.value, 1);
  reset();
}
function toggleRemote(index: number) {
  if (server.value === index) return cancelRemote();
  reset();
  server.value = index;
}
function changeMode(row: Mapping, mode: FolderMode) {
  reset();
  row.mode = mode;
  if (mode === 'sync') row.automatic = false;
  else delete row.automatic;
  if (!hasLocation(row)) delete row.local;
}
function pickRemote(row: Mapping, path: string) {
  if (!row.local && row.path !== path)
    row.name = uniqueName(defaultName(spaceFor(row), path), rows.value, row);
  row.path = path;
  reset();
}
async function changeLocation(row: Mapping) {
  if (choosing.value) return;
  reset();
  choosing.value = true;
  try {
    const picked = await command<{ cancelled?: boolean; local?: string }>('choose_folder');
    if (picked.local) row.local = picked.local;
  } catch (e) {
    failure.value = String(e);
  } finally {
    choosing.value = false;
  }
}
</script>
<template>
  <div class="folder-editor" :class="{ setup }">
    <section class="folder-group" v-for="space in spaces" :key="space.id">
      <div class="folder-label">
        <component :is="space.personal ? UserRound : UsersRound" />
        <strong class="cut" :title="spaceTitle(space)">{{ spaceTitle(space) }}</strong>
        <button
          type="button"
          class="add-folder"
          @click="add(space)"
          :disabled="busy || choosing || adding"
          :aria-label="t('添加文件夹')"
          :title="t('添加文件夹')"
        >
          <Plus /><span>{{ t('添加文件夹') }}</span>
        </button>
      </div>
      <template v-for="(row, index) in rows" :key="index">
        <fieldset
          v-if="row.space === space.id"
          class="folder-config"
          :disabled="busy || choosing || lockedRows.has(row) || (adding && index !== server)"
        >
          <div class="folder-line top">
            <button
              type="button"
              class="folder-path remote"
              :title="t('远端目录') + ' · ' + row.path"
              @click="toggleRemote(index)"
            >
              <FolderTree /><span class="side">NAS</span
              ><bdi class="cut">{{ row.path === '/' ? t('根目录') : row.path }}</bdi>
            </button>
            <div class="mode-select">
              <select
                class="folder-mode"
                :disabled="adding"
                :aria-label="t('工作模式')"
                :value="row.mode"
                @change="changeMode(row, ($event.target as HTMLSelectElement).value as FolderMode)"
              >
                <option
                  v-for="mode in modes"
                  :value="mode"
                  :key="mode"
                  :disabled="
                    ((mode === 'mount' || mode === 'lazy') && !mountable) ||
                    ((mode === 'sync' || mode === 'lazy' || mode === 'upload') && !space.writable)
                  "
                >
                  {{ modeTitle(mode) }}
                </option></select
              ><ChevronDown aria-hidden="true" />
            </div>
            <button
              v-if="rows.filter((l) => l.space === space.id).length > 1"
              type="button"
              class="icon delete-folder"
              :title="t('移除映射')"
              @click="
                reset();
                rows.splice(index, 1);
              "
            >
              <Trash2 />
            </button>
          </div>
          <FolderPicker
            v-if="server === index"
            :space="space"
            :path="row.path"
            :setup="setup"
            @select="pickRemote(row, $event)"
            @close="cancelRemote"
          />
          <div v-if="hasLocation(row) && !(adding && index === server)" class="folder-line local">
            <template v-if="editingName === index">
              <span class="prefix" dir="ltr">{{ point }}/</span>
              <input
                dir="ltr"
                v-model="row.name"
                :aria-label="t('文件夹名称')"
                @keydown.enter.prevent="reset"
              />
              <button type="button" class="icon" :title="t('确定')" @click="reset"><Check /></button>
            </template>
            <template v-else>
              <button
                type="button"
                class="folder-path choose-local"
                :title="t('选择本地文件夹') + ' · ' + local(row)"
                @click="changeLocation(row)"
              >
                <FolderOpen /><span class="side">{{ t('本机') }}</span
                ><bdi dir="ltr">{{ local(row) }}</bdi
                ><span class="change">{{ t('更改') }}</span>
              </button>
              <button
                v-if="row.local"
                class="icon"
                type="button"
                :title="t('恢复默认位置')"
                @click="
                  delete row.local;
                  reset();
                "
              >
                <RotateCcw />
              </button>
              <button
                v-else
                class="icon"
                type="button"
                :title="t('修改文件夹名称')"
                @click="
                  editingName = index;
                  server = -1;
                "
              >
                <Pencil />
              </button>
            </template>
          </div>
          <label v-if="row.mode === 'sync'" class="automatic"
            ><input type="checkbox" v-model="row.automatic" />{{ t('自动同步') }}</label
          >
        </fieldset>
      </template>
    </section>
    <p role="alert" v-if="failure">{{ failure }}</p>
  </div>
</template>
<style scoped>
.folder-editor {
  min-width: 0;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 20px;
}
.folder-group {
  min-width: 0;
  display: grid;
  gap: 8px;
  grid-template-columns: minmax(0, 1fr);
}
.folder-label,
.folder-line,
.add-folder,
.folder-path,
.folder-editor label.automatic {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.folder-label > svg {
  color: var(--secondary);
  width: 17px;
}
.folder-label strong {
  font-weight: 600;
  font-size: 14px;
  flex: 1;
}
.add-folder {
  gap: 4px;
  font-size: 12px;
  color: var(--accent);
  font-weight: 500;
  padding: 4px 2px;
}
.add-folder svg,
.folder-line .icon svg {
  width: 15px;
  height: 15px;
}
.folder-config {
  min-inline-size: 0;
  width: 100%;
  max-width: 100%;
  box-sizing: border-box;
  border: 1px solid var(--line);
  padding: 10px 12px;
  min-width: 0;
  margin: 0;
  border-radius: 12px;
  background: var(--bar);
  font-size: 13px;
}
.folder-config:disabled {
  opacity: 0.66;
}
.folder-line {
  flex-wrap: wrap;
  gap: 5px;
}
.folder-line.local {
  margin-top: 6px;
}
.folder-path {
  flex: 1 1 100px;
  text-align: left;
  min-height: 30px;
  overflow-wrap: anywhere;
  white-space: normal;
  line-height: 1.45;
}
.side,
.prefix {
  color: var(--secondary);
  font-size: 12px;
  flex-shrink: 0;
}
.prefix {
  max-width: 100%;
  overflow-wrap: anywhere;
  user-select: text;
}
.change {
  color: var(--accent);
  font-size: 12px;
  margin-left: auto;
  flex-shrink: 0;
}
.folder-path bdi {
  min-width: 0;
}
.folder-path svg {
  width: 16px;
  color: var(--accent);
}
.folder-path.remote {
  font-weight: 500;
}
.folder-path.choose-local {
  color: var(--fg);
  user-select: text;
}
.folder-path.choose-local:hover {
  color: var(--accent);
}
.folder-path.choose-local svg {
  color: var(--secondary);
}
.folder-line .icon {
  width: 28px;
  height: 28px;
}
.folder-line > * {
  min-width: 0;
  max-width: 100%;
  box-sizing: border-box;
}
.mode-select {
  position: relative;
}
.mode-select > svg {
  position: absolute;
  pointer-events: none;
  top: 50%;
  right: 7px;
  width: 14px;
  height: 14px;
  transform: translateY(-50%);
}
.folder-mode {
  -webkit-appearance: none;
  appearance: none;
  width: 100%;
  box-sizing: border-box;
  border: 1px solid var(--line);
  background: var(--base);
  color: var(--fg);
  font: inherit;
  line-height: normal;
  border-radius: 7px;
  height: 32px;
  max-width: 100%;
  padding: 0 26px 0 8px;
  cursor: pointer;
  min-width: 0;
}
.folder-line input {
  flex: 1 1 80px;
  min-width: 0;
  background: var(--base);
  height: 32px;
  margin: 0;
  font: inherit;
  padding: 6px;
  border: 1px solid var(--line);
  border-radius: 6px;
  color: var(--fg);
}
.folder-editor label.automatic {
  cursor: pointer;
  font-size: 13px;
  color: var(--secondary);
  margin: 5px 0 0;
  font-weight: 400;
}
.automatic input[type='checkbox'] {
  width: 15px;
  height: 15px;
  margin: 0;
  padding: 0;
  accent-color: var(--brand);
}
.delete-folder:hover {
  color: var(--warn);
}
.folder-editor p {
  color: var(--warn);
  margin: 0;
}
@media (min-width: 481px) and (max-height: 590px) {
  .folder-editor.setup {
    gap: 10px;
  }
  .setup .folder-config {
    padding-block: 6px;
  }
  .setup .folder-line.local {
    margin-top: 4px;
  }
}
@media (max-width: 430px) {
  .folder-line .folder-path.remote {
    flex-basis: 100%;
  }
  .mode-select {
    flex: 1;
  }
  .folder-config {
    padding: 8px;
  }
}
@media (max-width: 380px) {
  .choose-local {
    flex-wrap: wrap;
    gap: 4px;
  }
  .choose-local bdi {
    order: 1;
    width: 100%;
  }
}
@media (max-width: 310px) {
  .add-folder span {
    display: none;
  }
  .folder-line .choose-local {
    flex-basis: 65px;
  }
  .folder-line {
    gap: 2px;
  }
}
</style>
