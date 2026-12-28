// SPDX-License-Identifier: MIT
import { computed, onScopeDispose, ref, watch } from 'vue';
import { command, type useDrive } from './drive';

type Kind = 'upload' | 'sync';
type Pair = { local: string; path: string };
type Plan = Pair & {
  id: string;
  upload: number;
  download: number;
  unchanged: number;
  conflicts: number;
  items: {
    path: string;
    action: 'upload' | 'download' | 'mkdir_local' | 'mkdir_remote' | 'conflict';
    reason: string;
  }[];
};
type Outcome = {
  uploaded: number;
  downloaded: number;
  conflicts: number;
  issues: string[];
  auto: boolean;
};
export type Panel = Pair & {
  kind: Kind;
  plan?: Plan;
  result?: Outcome;
  failure?: string;
  task?: boolean;
};
const interval = 5 * 60_000;
const details = (r: Outcome) =>
  '上传 ' + r.uploaded + ' · 下载 ' + r.downloaded + ' · 冲突 ' + r.conflicts;

export function useTransfers(drive: ReturnType<typeof useDrive>) {
  const { state, busy, modal, place, run, load, dialog, update, notify } = drive;
  const writable = computed(() => state.value?.online && state.value.writable === true);
  const panel = ref<Panel>();
  const scheduled = computed(() => state.value?.sync);
  const lastCycle = ref<Outcome>();
  const next = ref('');
  let timer: number | undefined;

  // A task only lives in the current core session. The timer never stores
  // or transmits a local path, and does not restore a previous task on boot.
  function cancelTimer() {
    window.clearTimeout(timer);
    next.value = '';
  }
  function arm() {
    cancelTimer();
    if (!scheduled.value || !writable.value) return;
    next.value = new Date(Date.now() + interval).toLocaleTimeString('zh-CN', {
      hour: '2-digit',
      minute: '2-digit',
      hour12: false,
    });
    timer = window.setTimeout(tick, interval);
  }
  onScopeDispose(cancelTimer);
  const taskKey = computed(() => {
    const s = state.value;
    return s?.sync && writable.value
      ? JSON.stringify([s.profile, s.last.username, s.space, s.sync.local, s.sync.path])
      : '';
  });
  watch(taskKey, () => {
    lastCycle.value = undefined;
    arm();
  });
  watch(modal, (m) => {
    if (m !== 'transfer') panel.value = undefined;
  });

  function showTask() {
    if (!scheduled.value || busy.value) return;
    panel.value = { kind: 'sync', ...scheduled.value, task: true, result: lastCycle.value };
    dialog('transfer');
  }

  function choose(kind: Kind) {
    if (!writable.value || place.value.section !== 'all' || busy.value) return;
    if (kind === 'sync' && scheduled.value) return showTask();
    return run(kind === 'sync' ? '正在对比本机与远端目录' : '正在检查文件和目标目录', async () => {
      const plan = await command<Plan | { cancelled: true }>(kind + '_plan', { path: place.value.path });
      if ('cancelled' in plan) return;
      panel.value = { kind, local: plan.local, path: plan.path, plan };
      dialog('transfer');
    });
  }

  async function finish(pair: Pair, kind: Kind, execute: () => Promise<Outcome>, automatic: boolean) {
    let result: Outcome;
    try {
      result = await execute();
    } catch (e) {
      // Some writes may already have succeeded. Never submit the same plan twice.
      panel.value = { ...pair, kind, failure: String(e) };
      dialog('transfer');
      await update();
      return;
    }
    if (!automatic || !result.auto || panel.value?.kind === 'sync') {
      panel.value = { ...pair, kind, result, task: automatic && result.auto };
      dialog('transfer');
    } else {
      notify((result.issues.length ? '请查看同步任务 · ' : '自动同步完成 · ') + details(result));
    }
    try {
      await load(place.value, true);
    } catch (e) {
      // Do not turn a failed post-write refresh into a retry of the write.
      await update();
      throw new Error('传输已结束，刷新目录失败。' + String(e));
    } finally {
      if (kind === 'sync' && result.auto && scheduled.value) {
        lastCycle.value = result;
        arm();
      }
    }
  }

  function apply(auto: boolean) {
    const p = panel.value;
    if (!p?.plan || !writable.value || modal.value !== 'transfer' || busy.value) return;
    const { kind, path, local } = p;
    const id = p.plan.id;
    return run(kind === 'sync' ? '正在双向同步' : '正在上传并校验文件', () =>
      finish(
        { local, path },
        kind,
        () => command<Outcome>('sync_apply', { id, auto: kind === 'sync' && auto }),
        false,
      ),
    );
  }

  function tick() {
    if (!scheduled.value || !writable.value) return;
    // A result or task left open should not block subsequent runs. Preserve
    // outstanding confirmations and avoid interrupting other dialogs.
    const inspectingTask =
      modal.value === 'transfer' && panel.value?.kind === 'sync' && !panel.value.plan;
    if (busy.value || (modal.value && !inspectingTask)) {
      next.value = '待空闲';
      timer = window.setTimeout(tick, 10_000);
      return;
    }
    const pair = { ...scheduled.value };
    next.value = '';
    return run('正在自动同步', () => finish(pair, 'sync', () => command<Outcome>('sync_tick'), true));
  }

  function pause() {
    if (!scheduled.value || busy.value) return;
    return run('正在暂停自动同步', async () => {
      await command('sync_stop');
      cancelTimer();
      dialog();
      notify('已暂停自动同步，两端文件均已保留');
      await update();
    });
  }

  return { panel, writable, scheduled, next, choose, showTask, apply, pause };
}
