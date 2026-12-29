import { t } from './i18n';
import { contains, writes } from './folders';
// SPDX-License-Identifier: MIT
import { computed, onScopeDispose, ref, watch } from 'vue';
import { command, type SyncStatus, type useDrive } from './drive';

type Kind = 'upload' | 'sync';
type Pair = { space?: string; spaceName?: string; automatic?: boolean; local: string; path: string };
export type ReviewedMove = {
  path: string;
  to: string;
  action: 'rename_remote' | 'rename_local' | 'recycle_remote' | 'recycle_local';
  count: number;
  directory: boolean;
};
export type Plan = Pair & {
  task?: string;
  reviewCount?: number;
  reviews?: ReviewedMove[];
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
export type Outcome = {
  moved?: ReviewedMove[];
  savedBytes?: number;
  deltaUploads?: number;
  deltaDownloads?: number;
  uploaded: number;
  downloaded: number;
  conflicts: number;
  issues: string[];
  auto: boolean;
};
export type Panel = Pair & {
  folder?: number;
  kind: Kind;
  plan?: Plan;
  result?: Outcome;
  failure?: string;
};

export function useTransfers(drive: ReturnType<typeof useDrive>) {
  const { state, busy, modal, place, run, load, dialog, update, notify } = drive;
  function writableFor(path: string) {
    const s = state.value;
    return !!(
      s?.online &&
      s.writable &&
      (!s.perFolder || s.links.some((l) => l.space === s.space && writes(l) && contains(l.path, path)))
    );
  }
  const writable = computed(() => writableFor(place.value.path));
  const panel = ref<Panel>();
  const tasks = computed(() => state.value?.tasks ?? []);
  const active = computed(() => tasks.value.filter((task) => task.active).length);
  const attention = computed(() => tasks.value.filter((t) => t.error || t.conflicts).length);
  const stale = ref(false);

  // The engine schedules all transfers, even with no attached UI. Only fetch
  // status here. Ignore replies from a superseded session or foreground action.
  let timer: number | undefined;
  let polling = false;
  async function poll() {
    const s = state.value;
    if (!s || busy.value || polling || (modal.value && modal.value !== 'tasks')) return;
    polling = true;
    try {
      const result = await command<SyncStatus>('sync_status');
      if (busy.value || s !== state.value) return;
      stale.value = false;
      const previous = new Map(tasks.value.map((t) => [t.id, t]));
      const changed = result.tasks.filter((t) => {
        const old = previous.get(t.id);
        return !old || old.revision !== t.revision || old.error !== t.error;
      });
      const warnings = changed.filter((t) => {
        const old = previous.get(t.id);
        return (
          (t.error && t.error !== old?.error) ||
          (t.conflicts &&
            (old?.conflicts !== t.conflicts || t.issues.some((issue, i) => issue !== old.issues[i])))
        );
      });
      if (warnings.length && !modal.value && !drive.toast.value && !drive.error.value) {
        notify(t('同步任务需要检查 · ') + warnings[0].path);
      }
      s.tasks = result.tasks;
      s.background = result.background;
      if (
        changed.some(
          (t) =>
            t.uploaded || t.downloaded || t.error || previous.get(t.id)?.revision !== t.revision - 1,
        ) ||
        (changed.length && place.value.section === 'activity')
      ) {
        try {
          await drive.refreshAfterSync();
        } catch {
          if (s === state.value && !busy.value) notify(t('目录刷新失败，请手动刷新'));
        }
      }
    } catch {
      if (!busy.value && s === state.value) stale.value = true;
    } finally {
      polling = false;
    }
  }
  watch(
    () => !!state.value?.online && active.value > 0,
    (enabled) => {
      window.clearInterval(timer);
      stale.value = false;
      if (enabled) timer = window.setInterval(poll, 4000);
    },
  );
  onScopeDispose(() => window.clearInterval(timer));
  watch(modal, (m) => {
    if (m !== 'transfer') panel.value = undefined;
  });

  // Only an explicit full-copy request gets a scanner. Keep browsing and
  // cancellation available while the daemon works on an isolated snapshot.
  type Scan = { scan: string; localCount: number; remoteCount: number; compared: number };
  const scan = ref<Scan>();
  let scanTimer: number | undefined;
  let generation = 0;
  function cancelScan() {
    const ticket = scan.value?.scan;
    generation++;
    window.clearTimeout(scanTimer);
    scan.value = undefined;
    if (ticket) void command('sync_cancel', { scan: ticket }).catch(() => {});
  }
  onScopeDispose(cancelScan);
  watch(
    () => state.value?.online,
    (online) => {
      if (!online) cancelScan();
    },
  );
  function prepare(args: { folder: number } | { id: string }, expected: Pair) {
    if (scan.value) {
      dialog();
      return;
    }
    const epoch = ++generation;
    const task = 'id' in args;
    return run(t('正在准备同步'), async () => {
      const ticket = await command<{ scan: string }>(
        task ? 'sync_prepare_review' : 'sync_prepare',
        args,
      );
      if (generation !== epoch) {
        void command('sync_cancel', ticket).catch(() => {});
        return;
      }
      scan.value = { ...ticket, localCount: 0, remoteCount: 0, compared: 0 };
      dialog();
      async function pollScan() {
        if (epoch !== generation) return;
        try {
          const progress = await command<Scan & { plan?: Plan }>('sync_progress', ticket);
          if (epoch !== generation) return;
          if (progress.scan !== ticket.scan) throw new Error(t('同步任务已变化，请刷新后重新核对。'));
          const plan = progress.plan;
          if (!plan) {
            scan.value = progress;
            scanTimer = window.setTimeout(pollScan, 400);
            return;
          }
          if (
            plan.local !== expected.local ||
            plan.path !== expected.path ||
            (expected.space && expected.space !== plan.space) ||
            (task && plan.task !== args.id) ||
            (!task && plan.task)
          )
            throw new Error(t('同步任务已变化，请刷新后重新核对。'));
          const show = () => {
            if (epoch !== generation) return;
            // Never replace an unrelated dialog or interrupt navigation.
            if (modal.value || busy.value) {
              scanTimer = window.setTimeout(show, 250);
              return;
            }
            scan.value = undefined;
            panel.value = {
              ...expected,
              kind: 'sync',
              spaceName: plan.spaceName || expected.spaceName,
              plan,
              folder: task ? undefined : args.folder,
            };
            dialog('transfer');
          };
          show();
        } catch (e) {
          if (epoch === generation) {
            scan.value = undefined;
            drive.error.value = String(e);
          }
        }
      }
      window.setTimeout(pollScan, 0);
    });
  }

  function choose(kind: Kind, path = place.value.path) {
    if (scan.value || !writableFor(path) || place.value.section !== 'all' || busy.value) return;
    return run(kind === 'sync' ? t('选择本地文件夹') : t('选择上传文件'), async () => {
      const plan = await command<Plan | { cancelled: true }>(kind + '_plan', { path });
      if ('cancelled' in plan) return;
      panel.value = { kind, local: plan.local, path: plan.path, plan };
      dialog('transfer');
    });
  }

  function syncFolder(folder: number) {
    const s = state.value;
    const row = s?.links[folder];
    if (!s?.online || !s.perFolder || row?.mode !== 'sync' || busy.value) return;
    const existing = tasks.value.find(
      (t) => t.space === row.space && t.path === row.path && t.local === s.locations?.[folder].local,
    );
    if (existing) return review(existing.id);
    const local = s.locations?.[folder]?.local;
    if (!local) return;
    return prepare({ folder }, { local, path: row.path, space: row.space, automatic: row.automatic });
  }
  function review(id: string) {
    const task = tasks.value.find((t) => t.id === id);
    if (!task || busy.value || !state.value?.online) return;
    if (state.value.perFolder)
      return prepare(
        { id },
        { path: task.path, local: task.local, space: task.space, spaceName: task.spaceName },
      );
    return run(t('正在重新核对两端的变更'), async () => {
      const plan = await command<Plan>('sync_review', { id });
      if (plan.task !== id || plan.local !== task.local || plan.path !== task.path)
        throw new Error(t('同步任务已变化，请刷新后重新核对。'));
      panel.value = {
        kind: 'sync',
        spaceName: plan.spaceName || task.spaceName,
        local: plan.local,
        path: plan.path,
        plan,
      };
      dialog('transfer');
    });
  }

  function apply(auto: boolean, reviews: number[] = []) {
    const p = panel.value;
    if (
      !p?.plan ||
      (!p.plan.task && p.folder === undefined && !writableFor(p.path)) ||
      modal.value !== 'transfer' ||
      busy.value
    )
      return;
    const { kind, path, local, spaceName } = p;
    const id = p.plan.id;
    return run(kind === 'sync' ? t('正在双向同步') : t('正在上传并校验文件'), async () => {
      try {
        const result = await command<Outcome>('sync_apply', {
          id,
          auto: kind === 'sync' && auto,
          ...(reviews.length ? { reviews } : {}),
        });
        panel.value = { kind, path, local, spaceName, result };
      } catch (e) {
        // The write could already have succeeded. Never resubmit a consumed plan.
        panel.value = { kind, path, local, spaceName, failure: String(e) };
        await update();
        return;
      }
      try {
        await load(place.value, true);
      } catch (e) {
        await update();
        throw new Error(t('传输已结束，刷新目录失败。') + String(e));
      }
    });
  }

  function stop(id?: string) {
    if (busy.value || !tasks.value.length) return;
    const selected = tasks.value.find((task) => task.id === id);
    if (id !== undefined && !selected) return;
    return run(t('正在更新同步任务'), async () => {
      await command('sync_stop', selected ? { id: selected.id } : {});
      await update();
      if (!tasks.value.length) dialog();
      notify(selected && !selected.active ? t('已移除任务记录') : t('同步已停止'));
    });
  }

  return {
    scan,
    cancelScan,
    syncFolder,
    panel,
    writable,
    writableFor,
    tasks,
    activeCount: active,
    attention,
    stale,
    choose,
    review,
    apply,
    stop,
  };
}
