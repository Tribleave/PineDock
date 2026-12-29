// SPDX-License-Identifier: MIT
import { computed, ref } from 'vue';
import { command, type State, type FileItem, type useDrive } from './drive';
import { contains } from './folders';
import { t } from './i18n';

export type ItemChange = 'mkdir' | 'rename' | 'restore' | 'recycle';
export const originalName = (name: string) =>
  /^\.pinedock-recycle-\d{8}-\d{6}-[0-9a-f]{12}-(.+)$/.exec(name)?.[1];
export const parent = (path: string) => path.slice(0, path.lastIndexOf('/')) || '/';

// Resolve the most specific active mapping for this space. The service resolves
// it again when opening or changing an item, ignoring UI-supplied local paths.
export function locationFor(s: State, path: string) {
  return s.links
    .flatMap((link, folder) => {
      if (link.space !== s.space || !contains(link.path, path)) return [];
      const loc = s.locations?.[folder];
      const mounted = s.perFolder ? loc?.mounted : s.mounted;
      const root = s.perFolder ? loc?.local : s.mountpoint + '/' + link.name;
      if (!root || (!mounted && link.mode !== 'sync')) return [];
      const relative = path.slice(link.path === '/' ? 0 : link.path.length);
      return [
        {
          folder,
          base: link.path,
          local: root + (relative === '/' ? '' : relative),
          canEdit: !!(s.online && s.writable && s.perFolder && mounted && link.mode === 'lazy'),
          nested: !!s.perFolder,
        },
      ];
    })
    .sort((a, b) => b.base.length - a.base.length)[0];
}

export function useItems(drive: ReturnType<typeof useDrive>) {
  const { state, entries, place, dialog, run, notify, error, refreshAfterSync, update, directoryRev } =
    drive;
  const inBin = ref(false);
  const recycled = computed(() => entries.value.filter((f) => originalName(f.name)));
  const visible = computed(() =>
    place.value.section !== 'all'
      ? entries.value
      : inBin.value
        ? recycled.value.map((item) => ({ ...item, name: originalName(item.name)! }))
        : entries.value.filter((f) => !originalName(f.name)),
  );
  const current = computed(() => {
    const s = state.value;
    const { section, path } = place.value;
    if (!s || section !== 'all' || inBin.value) return;
    const loc = locationFor(s, path);
    if (!loc?.canEdit || (!directoryRev.value && path !== loc.base)) return;
    return { path, name: path, rev: directoryRev.value, dir: true };
  });
  const pending = ref<{
    op: ItemChange;
    item: Pick<FileItem, 'path' | 'name' | 'rev' | 'dir'>;
    space: string;
    folder: number;
  }>();
  function change(op: ItemChange, item: Pick<FileItem, 'path' | 'name' | 'rev' | 'dir'>) {
    const s = state.value;
    if (!s || place.value.section !== 'all') return;
    const loc = locationFor(s, item.path);
    if (!loc?.canEdit || (op !== 'mkdir' && item.path === loc.base)) return;
    pending.value = { op, item, folder: loc.folder, space: s.space };
    dialog('item');
  }
  async function commit(name: string) {
    const action = pending.value;
    if (!action || drive.modal.value !== 'item') return;
    const { op, folder, space, item } = action;
    await run(t('正在更新文件夹'), async () => {
      await command('item_change', {
        op,
        folder,
        space,
        path: item.path,
        rev: item.rev,
        ...(op === 'recycle' ? {} : { name }),
      });
      pending.value = undefined;
      dialog();
      notify(
        {
          mkdir: t('已新建文件夹'),
          rename: t('已重命名'),
          recycle: t('已移入回收区'),
          restore: t('已还原'),
        }[op],
      );
      await refreshAfterSync(true);
      if (inBin.value && !recycled.value.length) inBin.value = false;
      await update();
    });
  }
  async function open(folder: number, remote: string, app: 'files' | 'terminal') {
    try {
      await command('open_location', { folder, space: state.value?.space, remote, app });
    } catch (e) {
      error.value = String(e);
    }
  }
  async function copy(text: string) {
    try {
      await command('copy_text', { text });
      error.value = '';
      notify(t('已复制路径'));
    } catch (e) {
      error.value = String(e);
    }
  }
  return { inBin, recycled, visible, current, pending, change, commit, open, copy };
}
