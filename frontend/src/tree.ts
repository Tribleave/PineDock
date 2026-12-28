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
  return { rows, expand, collapse, toggle, clear };
}
