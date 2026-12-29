// SPDX-License-Identifier: MIT
import { t } from './i18n';
import type { Link, Mapping, FolderMode, Space } from './drive';

export function modeTitle(mode: FolderMode) {
  return {
    mount: t('按需只读'),
    lazy: t('按需双向'),
    sync: t('全量双向'),
    browse: t('仅浏览'),
    upload: t('手动上传'),
  }[mode];
}

export function defaultName(space: Space, path = '/') {
  const name = path !== '/' ? path.split('/').pop()! : space.personal ? 'Personal' : space.name;
  if (!name || /^\.|[\/\u0000-\u001f]/.test(name) || name.trim() !== name) return 'Space-' + space.id;
  return name;
}
export function uniqueName(base: string, rows: Link[], skip?: Link) {
  let name = base,
    i = 2;
  while (rows.some((l) => l !== skip && !l.local && l.name.toLowerCase() === name.toLowerCase()))
    name = base + ' ' + i++;
  return name;
}

export function initialMappings(spaces: Space[], existing: Link[], mountable: boolean) {
  const rows: Mapping[] = [];
  for (const space of spaces) {
    const kept = existing.filter((l) => l.space === space.id);
    for (const row of kept.length
      ? kept
      : [{ space: space.id, path: '/', name: defaultName(space) } as Link]) {
      let mode: FolderMode = row.mode || 'mount';
      if (
        ((mode === 'mount' || mode === 'lazy') && !mountable) ||
        ((mode === 'sync' || mode === 'lazy' || mode === 'upload') && !space.writable)
      )
        mode = 'browse';
      rows.push({
        space: space.id,
        mode,
        path: row.path,
        name: row.local ? row.name : uniqueName(row.name, rows),
        ...(mode === 'sync' || mode === 'mount' || mode === 'lazy' ? { local: row.local } : {}),
        ...(mode === 'sync' ? { automatic: !!row.automatic } : {}),
      });
    }
  }
  return rows;
}

export const isMount = (l: Link) => l.mode === 'mount' || l.mode === 'lazy';
export const hasLocation = (l: Link) => isMount(l) || l.mode === 'sync';
export const writes = (l: Link) => l.mode === 'sync' || l.mode === 'lazy' || l.mode === 'upload';
export const contains = (folder: string, path: string) =>
  folder === '/' || path === folder || path.startsWith(folder + '/');

export function issue(rows: Mapping[], spaces: Space[], point: string) {
  const local: string[] = [];
  if (!rows.length || spaces.some((s) => !rows.some((l) => l.space === s.id)))
    return t('请为每个空间选择工作模式。');
  for (const [i, link] of rows.entries()) {
    if (writes(link) && !spaces.find((s) => s.id === link.space)?.writable)
      return t('当前文件夹为只读。');
    if (!hasLocation(link)) continue;
    if (
      !link.local &&
      (!link.name ||
        link.name.trim() !== link.name ||
        link.name.startsWith('.') ||
        link.name.includes('/'))
    )
      return t('请输入有效的目录名');
    const path = link.local || point + '/' + link.name;
    if (local.some((p) => contains(p, path) || contains(path, p)))
      return t('本地位置重复或重叠，请选择独立目录。');
    local.push(path);
    if (
      (link.mode === 'sync' || link.mode === 'lazy') &&
      rows
        .slice(0, i)
        .some(
          (r) =>
            (r.mode === 'sync' || r.mode === 'lazy') &&
            r.space === link.space &&
            (contains(r.path, link.path) || contains(link.path, r.path)),
        )
    )
      return t('双向同步的远端目录不能重叠。');
  }
  return '';
}
