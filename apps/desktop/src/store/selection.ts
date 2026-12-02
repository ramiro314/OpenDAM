import { api } from '../api';
import { useAssetStore, useUIStore } from '.';
import { assetAt, findCached } from './pageCache';
import type { ClickMode } from '../utils/selection';

/**
 * Selecting assets in the results, which are windowed: only some pages are loaded, so a Shift
 * range or Select all over rows that aren't loaded asks the backend for their ids
 * (`search_asset_ids`), in the order of the grid's pages.
 */

/** A result by id and the index it was at when last clicked or moved to. */
interface Mark {
  id: string;
  index: number;
}

// Where Shift ranges run from: the last asset clicked or moved to without Shift
let anchor: Mark | null = null;
// The focused asset's index when it was focused, for when its page is no longer loaded
let focus: Mark | null = null;
// Bumped by each selection change; a range answered after a newer one is dropped
let seq = 0;

// Clearing the selection (`clearSelection`, which a new search runs too) or the focus forgets the
// marks and drops any range or move still waiting for its ids
useUIStore.subscribe((ui, prev) => {
  const cleared = ui.selectedAssetIds.size === 0 && ui.selectedAssetIds !== prev.selectedAssetIds;
  if (ui.focusedAssetId === null && (prev.focusedAssetId !== null || cleared)) {
    anchor = null;
    focus = null;
    seq += 1;
  }
});

// A new sort moves every result, so the marks' indices mean nothing any more. The selection
// stays (a re-sort shows the same assets), but Shift ranges start over from the next click.
useAssetStore.subscribe((s, prev) => {
  if (s.query.sort !== prev.query.sort) {
    anchor = null;
    focus = null;
    seq += 1;
  }
});

/** `mark`'s index now: where the loaded pages hold it, else where it was. */
function indexOf(mark: Mark | null): number | null {
  if (!mark) return null;
  return findCached(useAssetStore.getState(), mark.id)?.index ?? mark.index;
}

/** The focused asset's index in the results, or null when none is focused. */
export function focusedIndex(): number | null {
  const id = useUIStore.getState().focusedAssetId;
  if (!id) return null;
  const cached = findCached(useAssetStore.getState(), id);
  if (cached) return cached.index;
  return focus?.id === id ? focus.index : null;
}

/** Results `from..to` in either order, both included, clamped to the results. */
function bounds(from: number, to: number): [number, number] {
  const total = useAssetStore.getState().total;
  return [Math.max(0, Math.min(from, to)), Math.min(total - 1, Math.max(from, to))];
}

/** Leaves out the assets deleted since the last refresh, which the grid shows as placeholders. */
function present(ids: string[]): string[] {
  const { deleted } = useAssetStore.getState();
  return deleted.size > 0 ? ids.filter((id) => !deleted.has(id)) : ids;
}

/**
 * The ids of results `from..to`, both included, when the loaded pages hold them all, else null.
 * Assets deleted since the last refresh are still in it, so its positions match the grid's.
 */
function loadedIds(from: number, to: number): string[] | null {
  const s = useAssetStore.getState();
  const [lo, hi] = bounds(from, to);
  const ids: string[] = [];
  for (let i = lo; i <= hi; i++) {
    const asset = assetAt(s, i);
    if (!asset) return null;
    ids.push(asset.id);
  }
  return ids;
}

/** Results to read, from `from` to `to` in either order, with the ids the grid knows at its ends. */
interface Span {
  from: number;
  to: number;
  fromId?: string;
  toId?: string;
}

/** What `checkedIds` read: the ids of results `lo..hi` in result order, from the span it read. */
interface Read {
  ids: string[];
  lo: number;
  hi: number;
  span: Span;
}

/**
 * The ids of the results `span()` names, in result order, with assets deleted since the last
 * refresh still in them: from the loaded pages when they hold them all, else from the backend by
 * index. The grid's indices can lag the backend (a delete masked until its refresh lands, a file
 * the watcher added), so a backend answer counts only when it agrees with the grid: it begins and
 * ends with the ids the span knows at its ends, and the results end where the grid's total says,
 * which one more result asked past the span tells. Otherwise the results are refreshed and
 * `span()` asked again for the indices it now gives, once. Null when the query changed or the
 * answer still disagrees: ids are dropped, never shifted onto assets the user didn't see.
 */
async function checkedIds(span: () => Span): Promise<Read | null> {
  for (let attempt = 0; attempt < 2; attempt++) {
    if (attempt > 0) await useAssetStore.getState().refresh();
    const sp = span();
    const [lo, hi] = bounds(sp.from, sp.to);
    if (hi < lo) return { ids: [], lo, hi, span: sp };
    const loaded = loadedIds(lo, hi);
    if (loaded) return { ids: loaded, lo, hi, span: sp };
    const { query, total } = useAssetStore.getState();
    const answer = await api.searchAssetIds(query, lo, hi - lo + 2);
    if (useAssetStore.getState().query !== query) return null;
    const ids = answer.slice(0, hi - lo + 1);
    const [loId, hiId] = sp.from <= sp.to ? [sp.fromId, sp.toId] : [sp.toId, sp.fromId];
    const endsAtTotal = answer.length === (hi === total - 1 ? 1 : 2) + hi - lo;
    if (
      endsAtTotal &&
      (loId === undefined || ids[0] === loId) &&
      (hiId === undefined || ids[ids.length - 1] === hiId)
    ) {
      return { ids, lo, hi, span: sp };
    }
  }
  console.warn('Dropped a selection: the results changed under it');
  return null;
}

/**
 * Selects with Shift: the range from the anchor to `index`, which `focusId` is at, instead of the
 * selection, or added to it with `add`. With no anchor, `focusId` alone is selected. The focus
 * moves at once, and so does the selection when the loaded pages hold the range, so a key press
 * that follows in the same task moves on from it.
 */
function selectRange(index: number, focusId: string, add: boolean): Promise<void> | void {
  const from = indexOf(anchor);
  if (anchor === null || from === null) return select(focusId, index);
  const mine = ++seq;
  focus = { id: focusId, index };
  const apply = (ids: string[] | null) => {
    if (ids === null || mine !== seq) return;
    const base = add ? useUIStore.getState().selectedAssetIds : [];
    useUIStore.setState({ selectedAssetIds: new Set([...base, ...ids]), focusedAssetId: focusId });
  };
  const loaded = loadedIds(from, index);
  if (loaded) return apply(present(loaded));
  useUIStore.setState({ focusedAssetId: focusId });
  const [start, end] = [anchor, focus];
  return checkedIds(() => ({
    from: indexOf(start)!,
    to: indexOf(end)!,
    fromId: start.id,
    toId: end.id,
  })).then((read) => apply(read && present(read.ids)));
}

/** Selects `id` alone, at `index`, and anchors there. */
function select(id: string, index: number) {
  seq += 1;
  anchor = focus = { id, index };
  useUIStore.setState({ selectedAssetIds: new Set([id]), focusedAssetId: id });
}

/** A click on result `id` at `index`, with the modifiers' `mode` (`clickMode`). */
export async function clickAsset(id: string, index: number, mode: ClickMode) {
  if (mode === 'range' || mode === 'addRange') {
    if (anchor) return selectRange(index, id, mode === 'addRange');
  }
  if (mode === 'toggle' || mode === 'addRange') {
    seq += 1;
    anchor = focus = { id, index };
    const next = new Set(useUIStore.getState().selectedAssetIds);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    useUIStore.setState({ selectedAssetIds: next, focusedAssetId: id });
    return;
  }
  select(id, index);
}

/**
 * Selects every result of the current query, loaded or not (Ctrl+A): as many as the grid shows,
 * or none when the backend holds a different count that a refresh doesn't settle.
 */
export async function selectAllResults() {
  const mine = ++seq;
  const read = await checkedIds(() => ({ from: 0, to: useAssetStore.getState().total - 1 }));
  if (read === null || mine !== seq) return;
  useUIStore.setState({ selectedAssetIds: new Set(present(read.ids)) });
}

/**
 * Moves the focus to result `index` with the keyboard: it alone is selected and anchors there,
 * or with `extend` (Shift), the range from the anchor to it is. A loaded result is moved to at
 * once. Another is read from the focused asset to it, so a grid that lags the backend shows up as
 * a wrong first id or a wrong end (`checkedIds`), and after a refresh the move keeps its step from
 * the focused asset, or stays on the last result for End.
 */
export async function moveFocus(index: number, extend: boolean) {
  const s = useAssetStore.getState();
  const loaded = s.assetAt(index)?.id;
  const mine = ++seq;
  let target: Mark | null = loaded === undefined ? null : { id: loaded, index };
  if (!target) {
    const { focusedAssetId } = useUIStore.getState();
    const start = focus && focus.id === focusedAssetId ? focus : null;
    const step = index - (indexOf(start) ?? index);
    const toLast = index === s.total - 1;
    const read = await checkedIds(() => {
      const at = indexOf(start);
      const to = toLast ? useAssetStore.getState().total - 1 : (at ?? index) + step;
      return start && at !== null ? { from: at, to, fromId: start.id } : { from: to, to };
    });
    if (read === null || read.ids.length === 0) return;
    const forward = read.span.to >= read.span.from;
    target = forward
      ? { id: read.ids[read.ids.length - 1], index: read.hi }
      : { id: read.ids[0], index: read.lo };
  }
  if (mine !== seq) return;
  if (extend && anchor) await selectRange(target.index, target.id, false);
  else select(target.id, target.index);
}

/** The selected assets, or the focused one when none is selected. */
export function targetIds(): string[] {
  const { selectedAssetIds, focusedAssetId } = useUIStore.getState();
  if (selectedAssetIds.size > 0) return [...selectedAssetIds];
  return focusedAssetId ? [focusedAssetId] : [];
}

/**
 * Copies the paths of `ids` to the clipboard, one per line, and returns how many it copied. Paths
 * the loaded pages hold are copied at once, inside the key press. Any other selection asks the
 * backend (`asset_paths`), handing the clipboard a promise where it takes one, so the copy still
 * belongs to the key press.
 */
export async function copyPaths(ids: string[]): Promise<number> {
  const s = useAssetStore.getState();
  const loaded = ids.map((id) => s.getById(id)?.filePath);
  if (loaded.every((p): p is string => Boolean(p))) {
    await navigator.clipboard.writeText(loaded.join('\n'));
    return loaded.length;
  }
  const paths = api.assetPaths(ids);
  if (typeof ClipboardItem !== 'undefined' && navigator.clipboard.write) {
    const text = paths.then((p) => new Blob([p.join('\n')], { type: 'text/plain' }));
    await navigator.clipboard.write([new ClipboardItem({ 'text/plain': text })]);
  } else {
    await navigator.clipboard.writeText((await paths).join('\n'));
  }
  return (await paths).length;
}

/**
 * Favorites `ids` unless all already are, else unfavorites them, then shows the change on the
 * loaded ones. Returns the state it set.
 */
export async function toggleFavorites(ids: string[]): Promise<boolean> {
  const favorite = await api.toggleFavorite(ids);
  useAssetStore.getState().patchCached(ids, (a) => ({ ...a, isFavorite: favorite }));
  return favorite;
}
