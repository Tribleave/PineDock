<script setup lang="ts">
import { ref, onMounted } from 'vue';
import {
  Archive,
  ArrowDownToLine,
  Files,
  RefreshCw,
  LoaderCircle,
  CheckCircle2,
  FileClock,
} from '@lucide/vue';
import { t } from './i18n';
import { bytes, command, stamp, spaceTitle, type State } from './drive';
import LocalFolder from './LocalFolder.vue';

type Phase = 'unconfirmed' | 'conflict' | 'interrupted' | 'unknown';
type Result = 'same' | 'different' | 'replaced' | 'missing' | 'changed';
type Action = 'compare' | 'resolve' | 'keep' | 'export';
type Draft = {
  id: string;
  path?: string;
  space?: string;
  size: number;
  created: number;
  comparable: boolean;
  phase: Phase;
  result?: Result;
  message?: string;
  error?: string;
};
const props = defineProps<{ state: State }>();
const emit = defineEmits<{ refreshed: [state: State] }>();
const drafts = ref<Draft[]>([]);
const working = ref('');
const failure = ref('');
function space(item: Draft) {
  const root = props.state.spaces.find((s) => s.id === item.space);
  return root ? spaceTitle(root) : t('未知空间');
}
function status(item: Draft) {
  return {
    unconfirmed: t('保存结果待核对'),
    conflict: t('远端已更改'),
    interrupted: t('保存中断'),
    unknown: t('缺少文件信息'),
    same: t('内容一致'),
    different: t('内容不同'),
    replaced: t('远端文件已替换'),
    missing: t('未找到远端文件'),
    changed: t('远端已更改'),
  }[item.result || item.phase];
}
async function refresh() {
  if (working.value) return;
  working.value = 'load';
  failure.value = '';
  try {
    drafts.value = await command<Draft[]>('recovery_list');
    emit('refreshed', await command<State>('state'));
  } catch (e) {
    failure.value = String(e);
  } finally {
    working.value = '';
  }
}
async function act(item: Draft, action: Action) {
  if (working.value) return;
  working.value = item.id;
  item.message = item.error = '';
  try {
    const response = await command<{ result?: Result; cancelled?: boolean; resumed?: boolean }>(
      'recovery_' + action,
      { id: item.id, path: item.path || 'draft' },
    );
    if (response.cancelled) return;
    if (action === 'compare') {
      item.result = response.result;
    } else if (action === 'export') {
      item.message = t('已另存副本');
    } else {
      drafts.value = drafts.value.filter((d) => d.id !== item.id);
      const next = await command<State>('state');
      emit('refreshed', next);
    }
  } catch (e) {
    if (action === 'compare' || action === 'resolve') item.result = undefined;
    item.error = String(e);
  } finally {
    working.value = '';
  }
}
onMounted(refresh);
</script>

<template>
  <section class="drafts">
    <div class="draft-heading">
      <strong>{{ t('待恢复的改动 · {0}', state.pendingEdits || 0) }}</strong>
      <button
        class="icon"
        :disabled="!!working"
        :title="t('刷新')"
        :aria-label="t('刷新')"
        @click="refresh"
      >
        <RefreshCw :class="{ rotating: working === 'load' }" />
      </button>
    </div>
    <p v-if="failure" role="alert">{{ failure }}</p>
    <article v-for="item in drafts" :key="item.id" :aria-busy="working === item.id">
      <div class="draft-meta">
        <bdi>{{ space(item) }}</bdi>
        <span>{{ stamp(item.created, true) }} · {{ bytes(item.size) }}</span>
      </div>
      <bdi dir="ltr" class="draft-path">{{ item.path || t('未知路径') }}</bdi>
      <div class="draft-outcome" :class="{ same: item.result === 'same' }" role="status">
        <LoaderCircle v-if="working === item.id" class="rotating" />
        <CheckCircle2 v-else-if="item.result === 'same'" />
        <FileClock v-else />
        {{ status(item) }} <span v-if="item.message">· {{ item.message }}</span>
      </div>
      <p v-if="item.error" role="alert">{{ item.error }}</p>
      <div class="draft-tools">
        <button class="export-draft" :disabled="!!working" @click="act(item, 'export')">
          <ArrowDownToLine />{{ t('另存草稿') }}
        </button>
        <button
          v-if="item.comparable && item.result !== 'same'"
          class="compare-draft"
          :disabled="!!working"
          @click="act(item, 'compare')"
        >
          {{ t('核对远端') }}
        </button>
        <button
          v-if="item.result === 'same'"
          class="resolve-draft"
          :disabled="!!working"
          @click="act(item, 'resolve')"
        >
          <Archive />{{ t('归档草稿') }}
        </button>
        <button
          v-else-if="item.result || item.error || !item.comparable"
          class="keep-draft"
          :disabled="!!working"
          @click="act(item, 'keep')"
        >
          <Files />{{ item.result && item.result !== 'missing' ? t('保留两份') : t('另存并归档') }}
        </button>
      </div>
    </article>
    <details v-if="state.recoveryFolder">
      <summary>{{ t('草稿目录') }}</summary>
      <LocalFolder :path="state.recoveryFolder" area="pending" />
    </details>
  </section>
</template>

<style scoped>
.drafts {
  display: grid;
  gap: 8px;
  min-width: 0;
  grid-template-columns: minmax(0, 1fr);
  margin-bottom: 12px;
}
.draft-heading,
.draft-meta,
.draft-outcome,
.draft-tools,
.draft-tools button {
  display: flex;
  gap: 6px;
  align-items: center;
  flex-wrap: wrap;
}
.draft-heading,
.draft-meta {
  justify-content: space-between;
}
.draft-heading .icon {
  width: 30px;
  height: 30px;
}
article {
  padding: 12px 14px;
  border-radius: 12px;
  background: var(--bar);
  overflow-wrap: anywhere;
}
.draft-meta,
summary {
  font-size: 12px;
  color: var(--secondary);
}
summary {
  cursor: pointer;
  width: fit-content;
}
.draft-path {
  display: block;
  font-size: 14px;
  font-weight: 600;
  user-select: text;
  margin: 4px 0 6px;
}
.draft-outcome {
  color: var(--secondary);
  font-size: 12px;
}
.draft-outcome.same,
.draft-outcome span {
  color: var(--good);
}
svg {
  width: 15px;
  height: 15px;
}
.draft-tools {
  margin-top: 10px;
}
.draft-tools button {
  background: var(--base);
  border-radius: 7px;
  padding: 6px 9px;
  font-size: 13px;
  border: 1px solid var(--line);
}
.draft-tools .keep-draft,
.draft-tools .resolve-draft {
  color: var(--accent);
  font-weight: 600;
}
.draft-tools button:hover {
  border-color: var(--accent);
}
p {
  color: var(--warn);
  font-size: 13px;
  margin: 5px 0;
}
</style>
