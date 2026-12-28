<script setup lang="ts">
import { ref, onMounted, computed } from 'vue';
import { LoaderCircle } from '@lucide/vue';
import { command, type Mapping, type State } from './drive';
import type { Panel, Outcome, Plan } from './transfers';
import TransferDialog from './TransferDialog.vue';
import { t } from './i18n';

const props = defineProps<{ rows: Mapping[]; state: State }>();
const emit = defineEmits<{ done: [] }>();
const queue = props.rows.flatMap((row, i) => (row.mode === 'sync' ? [i] : []));
const pendingMount = ref(props.rows.some((l) => l.mode === 'mount'));
const current = ref(0);
const title = computed(() =>
  pendingMount.value ? t('正在挂载') : t('准备同步 {0} / {1}', current.value + 1, queue.length),
);
const busy = ref(false),
  error = ref(''),
  panel = ref<Panel>();

async function prepare() {
  if (busy.value) return;
  busy.value = true;
  error.value = '';
  try {
    if (pendingMount.value) {
      await command('mount');
      pendingMount.value = false;
    }
    if (current.value >= queue.length) {
      emit('done');
      return;
    }
    const folder = queue[current.value];
    const plan = await command<Plan>('sync_plan', { folder });
    const row = props.rows[folder];
    if (
      plan.space !== row.space ||
      plan.local !== props.state.locations?.[folder]?.local ||
      plan.path !== row.path
    )
      throw new Error(t('同步任务已变化，请刷新后重新核对。'));
    panel.value = {
      kind: 'sync',
      spaceName: plan.spaceName,
      path: plan.path,
      local: plan.local,
      automatic: props.rows[folder].automatic,
      plan,
    };
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}

async function apply(auto: boolean, reviews: number[]) {
  const currentPanel = panel.value,
    plan = currentPanel?.plan;
  if (!plan || !currentPanel || busy.value) return;
  busy.value = true;
  // A failed apply may already have committed changes. Retire the plan in all cases.
  try {
    const result = await command<Outcome>('sync_apply', {
      id: plan.id,
      auto,
      ...(reviews.length ? { reviews } : {}),
    });
    panel.value = { ...currentPanel, plan: undefined, result };
  } catch (e) {
    panel.value = { ...currentPanel, plan: undefined, failure: String(e) };
  } finally {
    busy.value = false;
  }
}
async function next() {
  if (busy.value) return;
  if (pendingMount.value) pendingMount.value = false;
  else current.value++;
  panel.value = undefined;
  await prepare();
}
onMounted(prepare);
</script>
<template>
  <div class="backdrop folder-start">
    <div class="dialog" :class="{ 'transfer-dialog': !!panel }" role="dialog" aria-modal="true">
      <TransferDialog
        v-if="panel"
        :key="current"
        :panel="panel"
        :server="state.profile"
        :space="panel.spaceName"
        :background="state.background"
        :busy="busy"
        setup
        @apply="apply"
        @close="next"
      />
      <template v-else>
        <h2><LoaderCircle v-if="busy" class="rotating" />{{ title }}</h2>
        <p v-if="error" role="alert">{{ error }}</p>
        <div class="actions" v-if="error">
          <button type="button" class="btn" @click="next">{{ t('跳过') }}</button>
          <button type="button" class="btn primary" @click="prepare">{{ t('重试') }}</button>
        </div>
      </template>
    </div>
  </div>
</template>
<style scoped>
.folder-start {
  z-index: 10;
}
.folder-start h2 {
  display: flex;
  gap: 10px;
  align-items: center;
  flex-wrap: wrap;
}
.folder-start p {
  color: var(--warn);
}
</style>
