<script setup lang="ts">
import { computed } from 'vue';
import {
  ArchiveX,
  ChevronDown,
  ChevronRight,
  Copy,
  Download,
  Eye,
  FolderOpen,
  FolderPlus,
  HardDrive,
  Pin,
  PinOff,
  Pencil,
  RotateCcw,
  Terminal,
  Trash2,
  Upload,
  Link2,
} from '@lucide/vue';
import type { State, FileItem } from './drive';
import { t } from './i18n';
import { locationFor, parent, type ItemChange } from './items';
const props = defineProps<{
  item: FileItem;
  state: State;
  list: boolean;
  expanded: boolean;
  inBin: boolean;
  library: boolean;
  upload: boolean;
}>();
const emit = defineEmits<{
  enter: [];
  toggle: [];
  upload: [];
  copy: [text: string];
  open: [folder: number, remote: string, app: 'files' | 'terminal'];
  file: [op: 'preview' | 'save' | 'pin' | 'unpin' | 'evict'];
  change: [op: ItemChange];
}>();
const loc = computed(() => !props.item.stale && locationFor(props.state, props.item.path));
const editable = computed(() => props.library && loc.value && loc.value.canEdit);
const ownRoot = computed(() => loc.value && loc.value.base === props.item.path);
const directory = computed(() => (props.item.dir ? props.item.path : parent(props.item.path)));
const readable = computed(() => props.state.online || props.item.cached);
</script>
<template>
  <template v-if="inBin">
    <button v-if="editable" @click="emit('change', 'restore')"><RotateCcw />{{ t('还原') }}</button>
    <button v-if="!item.dir" :disabled="!readable" @click="emit('file', 'preview')">
      <Eye />{{ t('预览') }}
    </button>
    <button v-if="!item.dir" :disabled="!readable" @click="emit('file', 'save')">
      <Download />{{ t('另存副本') }}
    </button>
  </template>
  <template v-else>
    <template v-if="item.dir">
      <button @click="emit('enter')"><FolderOpen />{{ t('进入文件夹') }}</button>
      <button v-if="list" @click="emit('toggle')">
        <component :is="expanded ? ChevronDown : ChevronRight" />{{ expanded ? t('折叠') : t('展开') }}
      </button>
      <button v-if="editable" @click="emit('change', 'mkdir')">
        <FolderPlus />{{ t('新建文件夹') }}
      </button>
      <button v-if="library && upload" @click="emit('upload')"><Upload />{{ t('上传文件') }}</button>
    </template>
    <template v-else>
      <button :disabled="!readable" @click="emit('file', 'preview')"><Eye />{{ t('预览') }}</button>
      <button
        v-if="!item.stale"
        :disabled="!readable"
        @click="emit('file', item.pinned ? 'unpin' : 'pin')"
      >
        <component :is="item.pinned ? PinOff : Pin" />{{ item.pinned ? t('取消固定') : t('固定到本机') }}
      </button>
      <button :disabled="!readable" @click="emit('file', 'save')">
        <Download />{{ t('另存副本') }}
      </button>
      <button v-if="item.cached && (!item.pinned || item.stale)" @click="emit('file', 'evict')">
        <ArchiveX />{{ t('移除本地副本') }}
      </button>
    </template>
    <hr v-if="loc" />
    <template v-if="loc && loc.nested">
      <button @click="emit('open', loc.folder, directory, 'files')">
        <HardDrive />{{ item.dir ? t('在文件管理器中打开') : t('打开所在文件夹') }}
      </button>
      <button @click="emit('open', loc.folder, directory, 'terminal')">
        <Terminal />{{ t('在终端中打开') }}
      </button>
    </template>
    <button v-if="loc" @click="emit('copy', loc.local)"><Copy />{{ t('复制本地路径') }}</button>
  </template>
  <button @click="emit('copy', item.path)"><Link2 />{{ t('复制远端路径') }}</button>
  <template v-if="editable && !ownRoot && !inBin">
    <hr />
    <button @click="emit('change', 'rename')"><Pencil />{{ t('重命名') }}</button>
    <button class="danger" @click="emit('change', 'recycle')"><Trash2 />{{ t('移入回收区') }}</button>
  </template>
</template>
