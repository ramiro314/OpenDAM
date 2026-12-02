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

/** The ids of results `from..to`, both included, when the loaded pages hold them all, else null. */
function loadedIds(from: number, to: number): string[] | null {
  const s = useAssetStore.getState();
  const [lo, hi] = bounds(from, to);
  const ids: string[] = [];
  for (let i = lo; i <= hi; i++) {
    const asset = assetAt(s, i);
    if (!asset) return null;
    ids.push(asset.id);
  }
  return present(ids);
}

/**
 * The ids of results `from..to`, both included: from the loaded pages when they hold them all,
 * else from the backend. Null when the query changed before the answer came.
 */
async function idsBetween(from: number, to: number): Promise<string[] | null> {
  const loaded = loadedIds(from, to);
  if (loaded) return loaded;
  const { query } = useAssetStore.getState();
  const [lo, hi] = bounds(from, to);
  const ids = await api.searchAssetIds(query, lo, hi - lo + 1);
  return useAssetStore.getState().query === query ? present(ids) : null;
}

/**
 * The ids of the range from `start` to `end`, both included, in result order, asked of the
 * backend by index. The grid's indices can lag the backend (a delete masked until its refresh
 * lands, a file the watcher added), so the answer counts only when it begins and ends with the two
 * ends' own ids. Otherwise the results are refreshed, which moves the ends' indices to where they
 * are now, and asked once more. Null when the query changed or the ends still don't line up: a
 * range is dropped rather than shifted onto assets the user never ranged over.
 */
async function rangeIds(start: Mark, end: Mark): Promise<string[] | null> {
  for (let attempt = 0; attempt < 2; attempt++) {
    if (attempt > 0) await useAssetStore.getState().refresh();
    const [from, to] = [indexOf(start)!, indexOf(end)!];
    const loaded = loadedIds(from, to);
    if (loaded) return loaded;
    const { query } = useAssetStore.getState();
    const [lo, hi] = bounds(from, to);
    const ids = await api.searchAssetIds(query, lo, hi - lo + 1);
    if (useAssetStore.getState().query !== query) return null;
    const [first, last] = from <= to ? [start.id, end.id] : [end.id, start.id];
    if (ids[0] === first && ids[ids.length - 1] === last) return present(ids);
  }
  console.warn('Dropped a Shift range: the results changed under it');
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
  if (loaded) return apply(loaded);
  useUIStore.setState({ focusedAssetId: focusId });
  return rangeIds(anchor, focus).then(apply);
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

/** Selects every result of the current query, loaded or not (Ctrl+A). */
export async function selectAllResults() {
  const mine = ++seq;
  const ids = await idsBetween(0, useAssetStore.getState().total - 1);
  if (ids === null || mine !== seq) return;
  useUIStore.setState({ selectedAssetIds: new Set(ids) });
}

/**
 * Moves the focus to result `index` with the keyboard: it alone is selected and anchors there,
 * or with `extend` (Shift), the range from the anchor to it is. A loaded result is moved to at
 * once; another waits for its id.
 */
export async function moveFocus(index: number, extend: boolean) {
  const loaded = useAssetStore.getState().assetAt(index)?.id;
  const mine = ++seq;
  const id = loaded ?? (await idsBetween(index, index))?.[0];
  if (id === undefined || mine !== seq) return;
  if (extend && anchor) await selectRange(index, id, false);
  else select(id, index);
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
