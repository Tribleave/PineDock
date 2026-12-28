// SPDX-License-Identifier: MIT
import {
  File,
  FileArchive,
  FileCode2,
  FileImage,
  FileMusic,
  FilePlay,
  FileSpreadsheet,
  FileText,
} from '@lucide/vue';
import type { FileItem } from './drive';

export const categories = {
  all: '全部',
  documents: '文档',
  images: '图片',
  code: '代码',
  media: '影音',
  archives: '压缩包',
  other: '其他',
} as const;
export type Category = keyof typeof categories;

// Presentation only. The renderer never probes file contents for categories
// or thumbnails, including when a remote file appears under a known suffix.
export function kind(file: FileItem) {
  const name = file.name.toLowerCase();
  const ext = name.includes('.') ? name.slice(name.lastIndexOf('.') + 1) : '';
  if (/^(png|jpe?g|svg|webp|gif|avif|bmp|heic|heif|tiff?|raw|dng)$/.test(ext))
    return [FileImage, 'purple', 'images'] as const;
  if (/^(xlsx?|csv|tsv|ods|numbers)$/.test(ext)) return [FileSpreadsheet, 'green', 'documents'] as const;
  if (
    /^(py|rs|go|[cm]?[tj]sx?|vue|svelte|html?|css|scss|c|cpp|cc|cxx|hpp|h|java|kt|swift|rb|php|sql|ya?ml|json|toml|sh|bash|lua|pas|cs|dart|xml|cmake|ipynb|zig)$/.test(
      ext,
    ) ||
    /^(makefile|dockerfile|cmakelists\.txt)$/.test(name)
  )
    return [FileCode2, 'teal', 'code'] as const;
  if (/^(zip|rar|tar|gz|tgz|7z|xz|bz2|zst)$/.test(ext))
    return [FileArchive, 'amber', 'archives'] as const;
  if (/^(wav|mp3|flac|ogg|opus|aac|m4a|aiff)$/.test(ext)) return [FileMusic, 'purple', 'media'] as const;
  if (/^(mkv|mov|mp4|avi|webm|m4v|wmv|m2ts)$/.test(ext)) return [FilePlay, 'coral', 'media'] as const;
  if (/^(md|mdx|docx?|odt|rtf|pages|pptx?|odp|epub|tex)$/.test(ext))
    return [FileText, 'blue', 'documents'] as const;
  if (/^(txt|pdf|log)$/.test(ext))
    return [FileText, ext === 'pdf' ? 'coral' : 'amber', 'documents'] as const;
  return [File, 'grey', 'other'] as const;
}
