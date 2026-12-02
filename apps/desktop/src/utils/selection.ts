/**
 * The selection rules every multi-select list shares, as file managers have them: a plain click
 * selects one item, Ctrl (or Cmd) toggles one, Shift selects the range from the anchor to the
 * clicked item instead of the selection, and Ctrl+Shift adds that range to it. The anchor is the
 * last item clicked without Shift.
 */
export type ClickMode = 'replace' | 'toggle' | 'range' | 'addRange';

export function clickMode(e: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }): ClickMode {
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.shiftKey) return ctrl ? 'addRange' : 'range';
  return ctrl ? 'toggle' : 'replace';
}

/** The items of `order` from `a` to `b`, both included, in `order`'s order; [] if either is missing. */
export function rangeOf<T>(order: readonly T[], a: T, b: T): T[] {
  const i = order.indexOf(a);
  const j = order.indexOf(b);
  if (i < 0 || j < 0) return [];
  return order.slice(Math.min(i, j), Math.max(i, j) + 1);
}

/**
 * The selection and anchor after clicking `clicked` in `order` with `mode`. A plain click on the
 * only selected item clears the selection, as the Libraries list has always done. A Shift click
 * with no anchor in `order` acts as a plain one.
 */
export function clickList<T>(
  order: readonly T[],
  selected: readonly T[],
  anchor: T | null,
  clicked: T,
  mode: ClickMode
): { selected: T[]; anchor: T } {
  const from = anchor !== null && order.includes(anchor) ? anchor : null;
  if ((mode === 'range' || mode === 'addRange') && from !== null) {
    const range = rangeOf(order, from, clicked);
    const next = mode === 'range' ? range : [...selected, ...range];
    return { selected: order.filter((item) => next.includes(item)), anchor: from };
  }
  if (mode === 'toggle' || mode === 'addRange') {
    const next = selected.includes(clicked)
      ? selected.filter((item) => item !== clicked)
      : [...selected, clicked];
    return { selected: next, anchor: clicked };
  }
  const only = selected.length === 1 && selected[0] === clicked;
  return { selected: only ? [] : [clicked], anchor: clicked };
}

/** The keys that move the focused result. */
export type NavKey =
  | 'ArrowLeft'
  | 'ArrowRight'
  | 'ArrowUp'
  | 'ArrowDown'
  | 'Home'
  | 'End'
  | 'PageUp'
  | 'PageDown';

export const NAV_KEYS = new Set<string>([
  'ArrowLeft',
  'ArrowRight',
  'ArrowUp',
  'ArrowDown',
  'Home',
  'End',
  'PageUp',
  'PageDown',
] satisfies NavKey[]);

/**
 * The index `key` moves the focus to from `from`, among `total` results laid out `columns` to a
 * row, `pageRows` rows to a page. Up and Down keep the column, and stop at the first and last
 * rows, but Down from the row above a short last row goes to its last item. Page Up and Page Down
 * move a page of rows in the same column, stopping at the first and last items.
 */
export function navTarget(
  key: NavKey,
  from: number,
  total: number,
  columns: number,
  pageRows: number
): number {
  const last = total - 1;
  const lastRow = Math.floor(last / columns);
  const row = Math.floor(from / columns);
  switch (key) {
    case 'ArrowLeft':
      return Math.max(0, from - 1);
    case 'ArrowRight':
      return Math.min(last, from + 1);
    case 'ArrowUp':
      return from - columns >= 0 ? from - columns : from;
    case 'ArrowDown':
      return row < lastRow ? Math.min(last, from + columns) : from;
    case 'Home':
      return 0;
    case 'End':
      return last;
    case 'PageUp':
      return from - pageRows * columns >= 0 ? from - pageRows * columns : from % columns;
    case 'PageDown':
      return Math.min(last, from + pageRows * columns);
  }
}

/** The rows a Page Up or Page Down moves: the rows the viewport shows whole, less one, at least 1. */
export function pageRows(viewportHeight: number, rowPitch: number): number {
  return Math.max(1, Math.floor(viewportHeight / rowPitch) - 1);
}

/**
 * The `scrollTop` that brings the row holding `index` into view with as little scrolling as
 * possible: unchanged if it shows whole, else its top at the top (the very top for row 0) or its
 * bottom at the bottom. Row 0 starts `offset` px down.
 */
export function revealScrollTop(
  index: number,
  columns: number,
  rowPitch: number,
  rowHeight: number,
  scrollTop: number,
  viewportHeight: number,
  offset: number
): number {
  const row = Math.floor(index / columns);
  const top = offset + row * rowPitch;
  const bottom = top + rowHeight;
  if (top < scrollTop) return row === 0 ? 0 : top;
  if (bottom > scrollTop + viewportHeight) return bottom - viewportHeight;
  return scrollTop;
}
