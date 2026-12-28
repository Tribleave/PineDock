// SPDX-License-Identifier: MIT
import { computed, onScopeDispose, ref, watch } from 'vue';

const key = 'list-column-widths';
const minimum = [132, 32, 74, 85];
const defaults = [46, 91, 116];
const maximum = [Infinity, 180, 300, 360];

function read() {
  try {
    const saved = JSON.parse(localStorage.getItem(key) || 'null');
    if (
      Array.isArray(saved) &&
      saved.length === 3 &&
      saved.every((w, i) => Number.isFinite(w) && w >= minimum[i + 1] && w <= maximum[i + 1])
    )
      return saved as number[];
  } catch {
    /* A corrupt preference must not block launch. */
  }
  return defaults;
}

// The name takes the remaining space. Compacting a window does not overwrite
// the user's preferences, and the header and body share the same grid tracks.
function fit(width: number, preferred: number[]) {
  const cols = [...preferred];
  let extra = minimum[0] + cols.reduce((a, b) => a + b) - width;
  for (let i = 0; i < cols.length && extra > 0; ++i) {
    const delta = Math.min(extra, cols[i] - minimum[i + 1]);
    cols[i] -= delta;
    extra -= delta;
  }
  return [Math.max(0, width - cols.reduce((a, b) => a + b)), ...cols];
}

function move(prev: number[], i: number, dx: number) {
  const cols = [...prev];
  const sign = Math.sign(dx);
  if (!sign) return cols;
  const grow = sign > 0 ? i : i + 1;
  let remaining = Math.min(Math.abs(dx), maximum[grow] - cols[grow]);
  for (let j = grow + sign; j >= 0 && j < cols.length && remaining > 0; j += sign) {
    const change = Math.max(0, Math.min(remaining, cols[j] - minimum[j]));
    cols[j] -= change;
    cols[grow] += change;
    remaining -= change;
  }
  return cols;
}

export function useColumns() {
  const header = ref<HTMLElement>();
  const width = ref(800);
  const preferred = ref(read());
  const sizes = computed(() => fit(width.value, preferred.value));
  const style = computed(() => ({
    '--status-width': sizes.value[1] + 'px',
    '--size-width': sizes.value[2] + 'px',
    '--date-width': sizes.value[3] + 'px',
  }));
  const active = ref(-1);
  function measure() {
    const node = header.value;
    if (!node?.offsetWidth) return;
    const css = getComputedStyle(node);
    width.value = Math.floor(
      node.clientWidth -
        parseFloat(css.paddingLeft) -
        parseFloat(css.paddingRight) -
        4 * parseFloat(css.columnGap) -
        (node.lastElementChild as HTMLElement).offsetWidth,
    );
  }
  const observer = new ResizeObserver(measure);
  watch(
    header,
    (node) => {
      observer.disconnect();
      if (node) {
        observer.observe(node);
        measure();
      }
    },
    { flush: 'post' },
  );
  function save() {
    localStorage.setItem(key, JSON.stringify(preferred.value));
  }
  function reset() {
    preferred.value = defaults;
    localStorage.removeItem(key);
  }
  function keydown(e: KeyboardEvent, i: number) {
    if (e.key === 'Enter') return reset();
    if (!['ArrowLeft', 'ArrowRight'].includes(e.key)) return;
    e.preventDefault();
    preferred.value = move(
      sizes.value,
      i,
      (e.key === 'ArrowLeft' ? -1 : 1) * (e.shiftKey ? 1 : 8),
    ).slice(1);
    save();
  }
  let drag: { x: number; id: number; columns: number[]; original: number[] } | undefined;
  function start(e: PointerEvent, i: number) {
    if (e.button !== 0 || drag) return;
    measure();
    drag = { id: e.pointerId, x: e.clientX, columns: sizes.value, original: preferred.value };
    active.value = i;
    window.addEventListener('pointermove', resize);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', cancel);
    window.addEventListener('blur', cancel);
  }
  function resize(e: PointerEvent) {
    if (drag && e.pointerId === drag.id)
      preferred.value = move(drag.columns, active.value, Math.round(e.clientX - drag.x)).slice(1);
  }
  function cleanup() {
    drag = undefined;
    active.value = -1;
    window.removeEventListener('pointermove', resize);
    window.removeEventListener('pointerup', end);
    window.removeEventListener('pointercancel', cancel);
    window.removeEventListener('blur', cancel);
  }
  function end(e: PointerEvent) {
    if (drag?.id !== e.pointerId) return;
    resize(e);
    cleanup();
    save();
  }
  function cancel() {
    if (drag) preferred.value = drag.original;
    cleanup();
  }
  onScopeDispose(() => {
    observer.disconnect();
    cleanup();
  });
  return { header, sizes, active, style, start, keydown, reset };
}
