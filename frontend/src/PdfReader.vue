<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { ChevronLeft, ChevronRight, Search, Minus, Plus, Maximize, X, LoaderCircle } from '@lucide/vue';
import type { PDFDocumentProxy, PDFDocumentLoadingTask, RenderTask, TextLayer } from 'pdfjs-dist';
import { command } from './drive';
import { t } from './i18n';

const props = defineProps<{ documentId: string; length: number; chunk: number; data: string }>();
const viewport = ref<HTMLElement>();
const paper = ref<HTMLElement>();
const search = ref<HTMLInputElement>();
const current = ref(1),
  count = ref(0),
  zoom = ref(1),
  actual = ref(100);
const loading = ref(true),
  error = ref(''),
  searching = ref(false),
  query = ref('');
const looking = ref(false),
  noMatch = ref(false),
  pass = ref(''),
  passwordPrompt = ref('');
let supplyPassword: ((pwd: string) => void) | undefined;
let pdf: typeof import('pdfjs-dist'),
  doc: PDFDocumentProxy | undefined,
  task: PDFDocumentLoadingTask | undefined;
let render: RenderTask | undefined, textLayer: TextLayer | undefined;
let disposed = false,
  paintId = 0,
  searchId = 0;
let resizeTimer: number | undefined;
function decode(v: string) {
  const raw = atob(v);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  return bytes;
}

function fail() {
  if (disposed) return;
  error.value = t('无法显示此 PDF');
  loading.value = false;
  passwordPrompt.value = '';
}

async function open() {
  try {
    const base = new URL('./pdfjs/', document.baseURI).href;
    const module = base + 'pdf.js';
    pdf = await import(/* @vite-ignore */ module);
    if (disposed) return;
    pdf.GlobalWorkerOptions.workerSrc = base + 'worker.js';
    const initial = decode(props.data);
    class Ranges extends pdf.PDFDataRangeTransport {
      stopped = false;
      override requestDataRange(start: number, end: number) {
        const read = async () => {
          // PDF.js consumes exactly one response for each requested range.
          // A single page may span many bounded local IPC messages.
          if (start < 0 || end > props.length || end <= start) throw new RangeError();
          const range = new Uint8Array(end - start);
          for (let pos = start; pos < end && !this.stopped && !disposed; pos += props.chunk) {
            const bytes = await command<string>('pdf_read', {
              document: props.documentId,
              start: pos,
              end: Math.min(end, pos + props.chunk),
            });
            if (this.stopped || disposed) return;
            range.set(decode(bytes), pos - start);
          }
          if (!this.stopped && !disposed) this.onDataRange(start, range);
        };
        read().catch(() => {
          if (!this.stopped && !disposed) {
            fail();
            void task?.destroy().catch(() => {});
          }
        });
      }
      override abort() {
        this.stopped = true;
      }
    }
    const source =
      props.length === initial.length
        ? { data: initial }
        : {
            range: new Ranges(props.length, initial),
            length: props.length,
            rangeChunkSize: props.chunk,
            disableAutoFetch: true,
            disableStream: true,
          };
    task = pdf.getDocument({
      ...source,
      cMapUrl: base + 'cmaps/',
      cMapPacked: true,
      standardFontDataUrl: base + 'standard_fonts/',
      wasmUrl: base + 'wasm/',
      iccUrl: base + 'iccs/',
      useWasm: false,
      useWorkerFetch: false,
      disableWorkerRendering: true,
      maxImageSize: 33554432,
      canvasMaxAreaInBytes: 67108864,
    });
    task.onPassword = (provide: (password: string) => void, reason: number) => {
      if (disposed) return;
      supplyPassword = provide;
      passwordPrompt.value =
        reason === pdf.PasswordResponses.INCORRECT_PASSWORD ? t('密码不正确') : t('文档密码');
      loading.value = false;
    };
    const opened = await task.promise;
    if (disposed) return;
    doc = opened;
    count.value = doc.numPages;
    await draw();
  } catch {
    fail();
  }
}
function unlock() {
  if (!pass.value || !supplyPassword) return;
  const next = supplyPassword;
  supplyPassword = undefined;
  loading.value = true;
  passwordPrompt.value = '';
  next(pass.value);
  pass.value = '';
}
function mark() {
  const target = paper.value?.querySelector('.pdf-text');
  if (!target) return;
  const q = query.value.trim().toLocaleLowerCase();
  const spans = Array.from(target.querySelectorAll('span')).filter(
    (s) => s.childNodes.length === 1 && s.firstChild?.nodeType === Node.TEXT_NODE,
  );
  let joined = '';
  const runs = spans.map((s) => {
    s.classList.remove('match');
    const start = joined.length;
    joined += (s.textContent || '').toLocaleLowerCase();
    return { s, start, end: joined.length };
  });
  if (!searching.value || !q) return;
  let index = joined.indexOf(q),
    first: HTMLElement | undefined;
  for (const { s, start, end } of runs) {
    while (index !== -1 && index + q.length <= start) index = joined.indexOf(q, index + q.length);
    if (index !== -1 && index < end) {
      s.classList.add('match');
      first ||= s;
    }
  }
  first?.scrollIntoView({ block: 'center', inline: 'nearest' });
}
async function draw() {
  if (!doc || disposed || !viewport.value || !paper.value) return;
  const id = ++paintId;
  render?.cancel();
  textLayer?.cancel();
  loading.value = true;
  error.value = '';
  try {
    const page = await doc.getPage(current.value);
    if (disposed || id !== paintId || !viewport.value || !paper.value) return;
    const base = page.getViewport({ scale: 1 });
    const scale = Math.min(6, (zoom.value * Math.max(viewport.value.clientWidth - 32, 60)) / base.width);
    const view = page.getViewport({ scale });
    if (!(view.width > 0 && view.height > 0 && Number.isFinite(view.width + view.height))) throw Error();
    const ratio = Math.min(
      window.devicePixelRatio || 1,
      8192 / Math.max(view.width, view.height),
      Math.sqrt(12000000 / (view.width * view.height)),
    );
    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.floor(view.width * ratio));
    canvas.height = Math.max(1, Math.floor(view.height * ratio));
    canvas.style.width = view.width + 'px';
    canvas.style.height = view.height + 'px';
    const renderTask = page.render({ canvas, viewport: view, transform: [ratio, 0, 0, ratio, 0, 0] });
    render = renderTask;
    await renderTask.promise;
    if (disposed || id !== paintId) return;
    actual.value = Math.round(scale * 100);
    const layer = document.createElement('div');
    layer.className = 'pdf-text';
    layer.style.setProperty('--total-scale-factor', String(view.scale * view.userUnit));
    paper.value.replaceChildren(canvas, layer);
    viewport.value.scrollTo(0, 0);
    loading.value = false;
    textLayer = new pdf.TextLayer({
      textContentSource: page.streamTextContent(),
      container: layer,
      viewport: view,
    });
    try {
      await textLayer.render();
      if (!disposed && id === paintId) mark();
    } catch {
      /* A page with no extractable text is still readable. */
    }
    if (!disposed && id === paintId) page.cleanup();
  } catch {
    if (id === paintId) fail();
  }
}
function pageNumber(n: number) {
  if (!Number.isFinite(n) || !count.value) return;
  current.value = Math.max(1, Math.min(count.value, Math.round(n)));
}
function jump(event: Event) {
  const field = event.target as HTMLInputElement;
  pageNumber(Number(field.value));
  field.value = String(current.value);
}
function setZoom(delta: number) {
  zoom.value = delta === 0 ? 1 : Math.min(4, Math.max(0.4, zoom.value + delta));
}
async function toggleSearch() {
  searching.value = !searching.value;
  query.value = '';
  if (searching.value) {
    await nextTick();
    search.value?.focus();
  } else viewport.value?.focus();
}
async function find(direction: number, includeCurrent = false) {
  if (!doc || !query.value.trim()) return;
  const text = query.value.trim().toLocaleLowerCase();
  const id = ++searchId;
  looking.value = true;
  noMatch.value = false;
  try {
    for (let offset = 0; offset < count.value && !disposed && id === searchId; offset++) {
      const n =
        1 +
        ((current.value - 1 + count.value + direction * (offset + (includeCurrent ? 0 : 1))) %
          count.value);
      const page = await doc.getPage(n);
      const content = await page.getTextContent();
      if (n !== current.value) page.cleanup();
      if (disposed || id !== searchId) return;
      if (
        content.items
          .map((x) => ('str' in x ? x.str : ''))
          .join('')
          .toLocaleLowerCase()
          .includes(text)
      ) {
        if (n !== current.value) pageNumber(n);
        else mark();
        return;
      }
    }
    if (id === searchId) noMatch.value = true;
  } catch {
    if (id === searchId) noMatch.value = true;
  } finally {
    if (id === searchId) looking.value = false;
  }
}
function keys(e: KeyboardEvent) {
  if (e.ctrlKey && e.key.toLowerCase() === 'f' && doc) {
    e.preventDefault();
    e.stopPropagation();
    if (!searching.value) void toggleSearch();
    else search.value?.select();
    return;
  }
  if (e.key === 'Escape' && searching.value) {
    e.stopPropagation();
    void toggleSearch();
    return;
  }
  if (e.target instanceof HTMLInputElement) return;
  if (['ArrowLeft', 'PageUp', 'ArrowRight', 'PageDown'].includes(e.key)) {
    e.preventDefault();
    pageNumber(current.value + (['ArrowLeft', 'PageUp'].includes(e.key) ? -1 : 1));
  }
}
watch([current, zoom], () => {
  searchId++;
  looking.value = false;
  void draw();
});
watch(query, () => {
  searchId++;
  looking.value = false;
  noMatch.value = false;
  mark();
});
const observer = new ResizeObserver(() => {
  window.clearTimeout(resizeTimer);
  resizeTimer = window.setTimeout(() => {
    if (doc) void draw();
  }, 120);
});
onMounted(() => {
  if (viewport.value) observer.observe(viewport.value);
  document.addEventListener('keydown', keys, true);
  void open();
});
onBeforeUnmount(() => {
  disposed = true;
  ++paintId;
  ++searchId;
  observer.disconnect();
  window.clearTimeout(resizeTimer);
  document.removeEventListener('keydown', keys, true);
  render?.cancel();
  textLayer?.cancel();
  pass.value = '';
  supplyPassword = undefined;
  void task?.destroy().catch(() => {});
  void command('pdf_close', { document: props.documentId }).catch(() => {});
});
</script>

<template>
  <div class="reader">
    <div v-if="count" class="pdf-tools">
      <span>
        <button
          class="icon prev-page"
          :title="t('上一页')"
          :disabled="current === 1"
          @click="pageNumber(current - 1)"
        >
          <ChevronLeft />
        </button>
        <input
          :aria-label="t('页码')"
          type="number"
          min="1"
          :max="count"
          :value="current"
          @change="jump"
          @keydown.enter="jump"
        />
        <small>/ {{ count }}</small>
        <button
          class="icon next-page"
          :title="t('下一页')"
          :disabled="current === count"
          @click="pageNumber(current + 1)"
        >
          <ChevronRight />
        </button>
      </span>
      <span>
        <button class="icon" :title="t('缩小')" :disabled="zoom <= 0.4" @click="setZoom(-0.2)">
          <Minus />
        </button>
        <button class="fit-page" :title="t('适合宽度')" @click="setZoom(0)">
          <Maximize /> {{ actual }}%
        </button>
        <button class="icon zoom-in" :title="t('放大')" :disabled="zoom >= 4" @click="setZoom(0.2)">
          <Plus />
        </button>
      </span>
      <button class="icon pdf-find" :title="t('查找文档') + ' (Ctrl F)'" @click="toggleSearch">
        <Search />
      </button>
    </div>
    <form v-if="searching" class="pdf-tools pdf-search" @submit.prevent="find(1, true)">
      <input
        ref="search"
        v-model="query"
        type="search"
        :placeholder="t('查找文档')"
        :aria-label="t('查找文档')"
      />
      <small v-if="noMatch">{{ t('未找到') }}</small><LoaderCircle v-if="looking" class="spin" />
      <button type="button" class="icon" :title="t('上一处')" @click="find(-1)"><ChevronLeft /></button>
      <button type="button" class="icon" :title="t('下一处')" @click="find(1)"><ChevronRight /></button>
      <button type="button" class="icon" :title="t('关闭')" @click="toggleSearch"><X /></button>
    </form>
    <div class="reader-frame">
      <div class="pdf-viewport" ref="viewport" tabindex="0">
        <div class="paper" ref="paper"></div>
      </div>
      <div class="pdf-feedback" v-if="loading || error || passwordPrompt" role="status">
        <form v-if="passwordPrompt" @submit.prevent="unlock">
          <label>{{ passwordPrompt }}<input type="password" autocomplete="off" v-model="pass" /></label>
          <button class="btn primary" type="submit" :disabled="!pass">{{ t('打开') }}</button>
        </form>
        <span v-else-if="error">{{ error }}</span>
        <LoaderCircle v-else class="spin" />
      </div>
    </div>
  </div>
</template>
<style>
.dialog.wide.pdf-dialog {
  width: min(1090px, 96vw);
  padding: 18px 22px;
  max-height: 96vh;
  height: 96vh;
  display: flex;
  flex-direction: column;
}
.pdf-dialog .preview-title {
  margin: 0 38px 8px 0;
  min-width: 0;
}
.pdf-dialog > .actions {
  margin-top: 12px;
  flex-wrap: wrap;
}
.pdf-dialog .preview-title h2 {
  font-size: 15px;
}
.reader,
.reader-frame {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
}
.reader-frame {
  position: relative;
  background: var(--tint);
  border-radius: 11px;
  overflow: hidden;
}
.pdf-tools,
.pdf-tools > span {
  display: flex;
  align-items: center;
  gap: 4px;
  justify-content: center;
  flex-wrap: wrap;
}
.pdf-tools {
  gap: 4px 18px;
  color: var(--secondary);
  padding: 0 0 9px;
}
.pdf-tools .fit-page {
  display: flex;
  align-items: center;
  gap: 5px;
  font-size: 13px;
  min-width: 66px;
  justify-content: center;
}
.pdf-tools .fit-page svg {
  width: 14px;
}
.pdf-tools input[type='number'] {
  padding: 5px 3px;
  line-height: 1.1;
  width: 54px;
  margin: 0;
  text-align: center;
  appearance: textfield;
}
.pdf-tools input::-webkit-inner-spin-button,
.pdf-tools input::-webkit-outer-spin-button {
  display: none;
}
.pdf-tools input[type='search'] {
  max-width: 420px;
  flex: 1 1 110px;
  margin: 0;
  padding: 6px 11px;
}
.pdf-tools.pdf-search {
  gap: 4px;
}
.pdf-viewport {
  position: absolute;
  inset: 0;
  padding: 14px;
  overflow: auto;
  overscroll-behavior: contain;
  scrollbar-gutter: stable both-edges;
}
.paper {
  isolation: isolate;
  position: relative;
  width: max-content;
  margin: 0 auto;
  background: white;
  box-shadow: 0px 2px 8px #22335422;
}
.paper canvas {
  display: block;
}
.pdf-feedback {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  background: var(--tint);
  color: var(--secondary);
  font-size: 14px;
}
.pdf-feedback form {
  padding: 12px;
  display: grid;
  gap: 15px;
}
.pdf-text {
  position: absolute;
  inset: 0;
  line-height: 1;
  text-align: initial;
  user-select: text;
  overflow: clip;
  transform-origin: 0 0;
  letter-spacing: normal;
  --scale-round-x: 1px;
  --scale-round-y: 1px;
  --min-font-size: 1;
}
.pdf-text :is(span, br) {
  position: absolute;
  color: transparent;
  white-space: pre;
  cursor: text;
  transform-origin: 0 0;
}
.pdf-text .markedContent {
  display: contents;
}
.pdf-text span:not(.markedContent) {
  font-size: calc(var(--total-scale-factor) * var(--min-font-size) * var(--font-height));
  transform: rotate(var(--rotate, 0deg)) scaleX(var(--scale-x, 1)) scale(calc(1 / var(--min-font-size)));
}
.pdf-text[data-main-rotation='90'] {
  transform: rotate(90deg) translateY(-100%);
}
.pdf-text[data-main-rotation='180'] {
  transform: rotate(180deg) translate(-100%, -100%);
}
.pdf-text[data-main-rotation='270'] {
  transform: rotate(270deg) translateX(-100%);
}
.pdf-text .match {
  background: #f9c73c70;
}
.pdf-text ::selection {
  background: #717bfc60;
}
@media (max-width: 560px), (max-height: 510px) {
  .dialog.wide.pdf-dialog {
    width: 100%;
    height: 100%;
    max-height: 100%;
    padding: 12px 10px;
  }
  .pdf-dialog .preview-title .type,
  .pdf-dialog > .actions small {
    display: none;
  }
  .pdf-dialog .preview-title {
    min-height: 28px;
    margin-bottom: 4px;
  }
  .pdf-dialog .icon {
    width: 28px;
    height: 28px;
  }
  .pdf-dialog .close {
    top: 10px;
    right: 10px;
  }
  .pdf-dialog > .actions {
    gap: 5px;
    margin-top: 6px;
  }
  .pdf-tools {
    gap: 3px 7px;
    padding-bottom: 6px;
  }
  .pdf-tools > span {
    gap: 2px;
  }
}
</style>
