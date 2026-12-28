// SPDX-License-Identifier: MIT
import { computed, reactive, shallowReactive } from 'vue';
import { command, type FileItem } from './drive';

export const pageSize = 100;
type Branch = { pending: boolean; error: string; children: FileItem[]; limit: number };
type Row =
  | { kind: 'node'; item: FileItem; level: number; key: string; branch?: Branch }
  | {
      kind: 'loading' | 'error' | 'empty' | 'more';
      item: FileItem;
      level: number;
      key: string;
      branch: Branch;
    };

// No prefetch. Each disclosure reads one directory, never a file or its descendants.
export async function listFolder(path: string) {
  return (await command<{ entries: FileItem[] }>('list', { path, refresh: false })).entries;
}

export function useTree(
  roots: () => FileItem[],
  compare: (a: FileItem, b: FileItem) => number,
  load: (path: string) => Promise<FileItem[]> = listFolder,
) {
  const branches = shallowReactive(new Map<string, Branch>());
  function clear() {
    branches.clear();
  }
  function collapse(path: string) {
    for (const key of branches.keys())
      if (key === path || key.startsWith(path + '/')) branches.delete(key);
  }
  async function expand(path: string) {
    if (branches.has(path) && !branches.get(path)?.error) return;
    const branch = reactive<Branch>({ pending: true, error: '', children: [], limit: pageSize });
    branches.set(path, branch);
    try {
      const items = await load(path);
      // A collapse, refresh or account switch retires this request.
      if (branches.get(path) === branch) branch.children = items;
    } catch (e) {
      if (branches.get(path) === branch) branch.error = String(e);
    } finally {
      branch.pending = false;
    }
  }
  function prune(previous: FileItem[], current: FileItem[]) {
    if (!branches.size) return;
    const paths = new Set(current.filter((f) => f.dir).map((f) => f.path));
    for (const row of previous)
      if (row.dir && branches.has(row.path) && !paths.has(row.path)) collapse(row.path);
  }
  let cursor = 0;
  async function refreshExpanded(valid: () => boolean, all = false) {
    // Bound the work of a tick even when the user has many directories open.
    const open = [...branches].filter(([, branch]) => !branch.pending);
    const n = open.length;
    for (let j = 0; j < Math.min(n, all ? n : 3); j++) {
      if (!valid()) return;
      const [path, branch] = open[(cursor + j) % n];
      if (branches.get(path) !== branch) continue;
      try {
        const next = (await command<{ entries: FileItem[] }>('list', { path, refresh: true })).entries;
        if (!valid() || branches.get(path) !== branch) continue;
        prune(branch.children, next);
        if (!sameListing(branch.children, next)) branch.children = next;
        branch.error = '';
      } catch {
        // Keep the last known children if the network goes away.
      }
    }
    cursor = n ? (cursor + 3) % n : 0;
  }
  function toggle(path: string) {
    if (branches.has(path)) collapse(path);
    else void expand(path);
  }
  const rows = computed(() => {
    const result: Row[] = [];
    function visit(items: FileItem[], level: number) {
      for (const item of items) {
        const key = JSON.stringify([item.path, item.rev]);
        const branch = item.dir ? branches.get(item.path) : undefined;
        result.push({ kind: 'node', item, key, level, branch });
        if (!branch) continue;
        const children = [...branch.children].sort(compare);
        visit(children.slice(0, branch.limit), level + 1);
        const kind = branch.pending
          ? 'loading'
          : branch.error
            ? 'error'
            : !children.length
              ? 'empty'
              : children.length > branch.limit
                ? 'more'
                : undefined;
        if (kind) result.push({ kind, key: 'detail' + key, level: level + 1, branch, item });
      }
    }
    visit(roots(), 0);
    return result;
  });
  return { rows, expand, collapse, toggle, clear, prune, refreshExpanded };
}

export function sameListing(a: FileItem[], b: FileItem[]) {
  return (
    a.length === b.length &&
    a.every((item, i) => {
      const n = b[i];
      return (
        item.path === n.path &&
        item.rev === n.rev &&
        item.dir === n.dir &&
        item.mtime === n.mtime &&
        item.size === n.size &&
        item.pinned === n.pinned &&
        item.cached === n.cached &&
        item.stale === n.stale
      );
    })
  );
}
