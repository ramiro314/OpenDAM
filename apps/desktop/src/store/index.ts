import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type {
  Asset,
  DeleteAssetsError,
  Library,
  Collection,
  Tag,
  TagPatch,
  SearchQuery,
  FilterSpec,
  FolderRef,
  PackCard,
  SortField,
  SortOrder,
  AutotagLastUsed,
  AutotagProviderOption,
  AutotagTarget,
  AutotagUpdate,
  RunSummary,
} from '../types';
import { api } from '../api';
import { useFolderTreeStore } from './folderTree';
import { usePacksStore } from './packs';
import type { ImageScaling } from '../utils/imageScaling';
import { clickList, type ClickMode } from '../utils/selection';
import { PANEL_LIMITS, clampPanelWidth, type PanelSide } from '../utils/panelSize';
import {
  PAGE_SIZE,
  assetAt,
  emptyCache,
  findAnchor,
  findCached,
  insertPage,
  pageOf,
  patchAssets,
  refreshPages,
  retryDelay,
  touch,
  type PageCache,
} from './pageCache';

// ── UI State ──────────────────────────────────────────────────────────────
/** A result by id and the index it was at when last clicked or moved to */
export interface AssetMark {
  id: string;
  index: number;
}

interface UIState {
  viewMode: 'grid' | 'list';
  gridSize: 'sm' | 'md' | 'lg';
  /** How small images shown larger than their pixel size render */
  imageScaling: ImageScaling;
  sidebarOpen: boolean;
  detailPanelOpen: boolean;
  /** Panel widths in pixels, kept while a panel is collapsed */
  sidebarWidth: number;
  detailPanelWidth: number;
  selectedAssetIds: Set<string>;
  focusedAssetId: string | null;
  /**
   * The index `focusedAssetId` was at when it was focused, for when its page is no longer loaded;
   * null when it was focused without one
   */
  focusIndex: number | null;
  /** Where Shift ranges in the results run from: the last asset clicked or moved to without Shift */
  selectionAnchor: AssetMark | null;
  /**
   * Bumped by every write to the asset selection that a range or move still waiting for the
   * backend must not overwrite (`store/selection.ts` drops such an answer)
   */
  selectionSeq: number;
  activeLibraryId: string | null;
  activeCollectionId: string | null;
  /** Assets waiting for the delete confirmation, empty when none */
  assetsToDelete: string[];
  /** The detail panel's tab */
  detailTab: DetailTab;

  setViewMode: (mode: 'grid' | 'list') => void;
  setGridSize: (size: 'sm' | 'md' | 'lg') => void;
  setImageScaling: (scaling: ImageScaling) => void;
  toggleSidebar: () => void;
  toggleDetailPanel: () => void;
  setPanelWidth: (side: PanelSide, width: number) => void;
  /** Stores the width a handle drag ended on, or closes the panel when it collapsed it (null) */
  finishPanelDrag: (side: PanelSide, width: number | null) => void;
  /** Selects `id` alone, or toggles it with `multi`; no index is known, so nothing anchors */
  selectAsset: (id: string, multi?: boolean) => void;
  selectAll: (ids: string[]) => void;
  /** Clears the selection, the focus and the Shift anchor */
  clearSelection: () => void;
  /** Drops `ids` (deleted assets) from the selection, and from the focus and anchor they hold */
  dropFromSelection: (ids: string[]) => void;
  /** Forgets where the focus and anchor were, as a re-sort that moves every result needs */
  forgetSelectionMarks: () => void;
  focusAsset: (id: string | null) => void;
  selectedLibraryIds: string[];
  /** Where a Shift click in the Libraries list ranges from: the last library clicked without it */
  libraryAnchor: string | null;
  setSelectedLibraryIds: (ids: string[]) => void;
  /** A click on library `id` with the modifiers' `mode`, in the list's `order` */
  clickLibrary: (id: string, mode: ClickMode, order: string[]) => void;
  clearLibrarySelection: () => void;
  setActiveLibrary: (id: string | null) => void;
  setActiveCollection: (id: string | null) => void;
  /** Asks to delete `ids`, behind the confirmation dialog; [] dismisses it */
  requestDelete: (ids: string[]) => void;
  setDetailTab: (tab: DetailTab) => void;
}

export type DetailTab = 'info' | 'tags' | 'collections' | 'preview' | 'game';

/** The UI state kept across restarts */
export const persistedUI = (s: UIState) => ({
  viewMode: s.viewMode,
  gridSize: s.gridSize,
  imageScaling: s.imageScaling,
  sidebarOpen: s.sidebarOpen,
  detailPanelOpen: s.detailPanelOpen,
  sidebarWidth: s.sidebarWidth,
  detailPanelWidth: s.detailPanelWidth,
});

export const useUIStore = create<UIState>()(
  persist(
    (set, get) => ({
      viewMode: 'grid',
      gridSize: 'md',
      imageScaling: 'pixelated',
      sidebarOpen: true,
      detailPanelOpen: true,
      sidebarWidth: PANEL_LIMITS.sidebar.initial,
      detailPanelWidth: PANEL_LIMITS.detail.initial,
      selectedAssetIds: new Set(),
      focusedAssetId: null,
      focusIndex: null,
      selectionAnchor: null,
      selectionSeq: 0,
      activeLibraryId: null,
      selectedLibraryIds: [],
      libraryAnchor: null,
      activeCollectionId: null,
      assetsToDelete: [],
      detailTab: 'info',

      setViewMode: (viewMode) => set({ viewMode }),
      setGridSize: (gridSize) => set({ gridSize }),
      setImageScaling: (imageScaling) => set({ imageScaling }),
      toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),
      toggleDetailPanel: () => set((s) => ({ detailPanelOpen: !s.detailPanelOpen })),
      setPanelWidth: (side, width) =>
        set(
          side === 'sidebar'
            ? { sidebarWidth: clampPanelWidth(side, width) }
            : { detailPanelWidth: clampPanelWidth(side, width) }
        ),
      finishPanelDrag: (side, width) => {
        if (width !== null) get().setPanelWidth(side, width);
        else set(side === 'sidebar' ? { sidebarOpen: false } : { detailPanelOpen: false });
      },

      selectAsset: (id, multi = false) =>
        set((s) => {
          const marks = {
            focusIndex: null,
            selectionAnchor: null,
            selectionSeq: s.selectionSeq + 1,
          };
          if (multi) {
            const next = new Set(s.selectedAssetIds);
            if (next.has(id)) next.delete(id);
            else next.add(id);
            return { ...marks, selectedAssetIds: next, focusedAssetId: id };
          }
          return { ...marks, selectedAssetIds: new Set([id]), focusedAssetId: id };
        }),

      selectAll: (ids) =>
        set((s) => ({ selectedAssetIds: new Set(ids), selectionSeq: s.selectionSeq + 1 })),

      clearSelection: () =>
        set((s) => ({
          selectedAssetIds: new Set(),
          focusedAssetId: null,
          focusIndex: null,
          selectionAnchor: null,
          selectionSeq: s.selectionSeq + 1,
        })),

      dropFromSelection: (ids) =>
        set((s) => {
          const gone = new Set(ids);
          const focusGone = s.focusedAssetId !== null && gone.has(s.focusedAssetId);
          return {
            selectedAssetIds: new Set([...s.selectedAssetIds].filter((id) => !gone.has(id))),
            focusedAssetId: focusGone ? null : s.focusedAssetId,
            focusIndex: focusGone ? null : s.focusIndex,
            selectionAnchor:
              s.selectionAnchor && gone.has(s.selectionAnchor.id) ? null : s.selectionAnchor,
            selectionSeq: s.selectionSeq + 1,
          };
        }),

      forgetSelectionMarks: () =>
        set((s) => ({ focusIndex: null, selectionAnchor: null, selectionSeq: s.selectionSeq + 1 })),

      focusAsset: (id) =>
        set((s) => ({ focusedAssetId: id, focusIndex: null, selectionSeq: s.selectionSeq + 1 })),

      setDetailTab: (detailTab) => set({ detailTab }),

      setSelectedLibraryIds: (ids) =>
        set({ selectedLibraryIds: ids, activeLibraryId: ids[0] ?? null, activeCollectionId: null }),

      clickLibrary: (id, mode, order) =>
        set((s) => {
          const next = clickList(order, s.selectedLibraryIds, s.libraryAnchor, id, mode);
          return {
            selectedLibraryIds: next.selected,
            libraryAnchor: next.anchor,
            activeLibraryId: next.selected.length === 1 ? next.selected[0] : null,
            activeCollectionId: null,
          };
        }),

      clearLibrarySelection: () => set({ selectedLibraryIds: [], activeLibraryId: null }),

      setActiveLibrary: (id) =>
        set({ activeLibraryId: id, selectedLibraryIds: id ? [id] : [], activeCollectionId: null }),
      setActiveCollection: (id) =>
        set({ activeCollectionId: id, activeLibraryId: null, selectedLibraryIds: [] }),
      requestDelete: (assetsToDelete) => set({ assetsToDelete }),
    }),
    {
      name: 'opendam-ui',
      partialize: persistedUI,
    }
  )
);

// ── Library Store ─────────────────────────────────────────────────────────
interface LibraryStore {
  libraries: Library[];
  loading: boolean;
  fetchLibraries: () => Promise<void>;
  addLibrary: (name: string, rootPaths: string[]) => Promise<void>;
  removeLibrary: (id: string) => Promise<void>;
}

export const useLibraryStore = create<LibraryStore>()((set) => ({
  libraries: [],
  loading: false,

  fetchLibraries: async () => {
    set({ loading: true });
    try {
      const libraries = await api.listLibraries();
      set({ libraries });
    } finally {
      set({ loading: false });
    }
  },

  addLibrary: async (name, rootPaths) => {
    const lib = await api.addLibrary({ name, rootPaths });
    // Adding the folder of an offline library reopens that library: replace it, don't list it twice
    set((s) => ({
      libraries: s.libraries.some((l) => l.id === lib.id)
        ? s.libraries.map((l) => (l.id === lib.id ? lib : l))
        : [...s.libraries, lib],
    }));
  },

  removeLibrary: async (id) => {
    await api.removeLibrary(id);
    set((s) => ({ libraries: s.libraries.filter((l) => l.id !== id) }));
  },
}));

// ── Asset / Search Store ──────────────────────────────────────────────────
interface AssetStore extends PageCache {
  /** Result count for the current query, counted once per search or refresh */
  total: number;
  /** The files the results stand for, hidden support files included, counted with `total` */
  fileTotal: number;
  /** Copies of the selected and focused assets, kept when their pages are evicted (D3) */
  pinned: Map<string, Asset>;
  /**
   * Assets deleted since a search or refresh last replaced the cache: their tiles show as
   * placeholders and lookups skip them until a refresh lands without them
   */
  deleted: Set<string>;
  /** Pages in flight */
  pending: Set<number>;
  /** The pages the grid last asked for; never evicted */
  wanted: number[];
  /** Bumped by every search and refresh; page results from an older one are dropped */
  generation: number;
  /** Bumped each time a search or refresh replaces the cache, so the grid re-sends its pages */
  epoch: number;
  /**
   * Where the last refresh found the asset that was at the top of the view: `from` its old
   * index, `to` its new one. Null after a search, which starts at the top.
   */
  anchor: { from: number; to: number } | null;
  loading: boolean;
  /** Why the last search failed; the grid shows it instead of results */
  searchError: string | null;
  query: SearchQuery;
  /** The query the last search ran, which the next one compares its own with; null before any */
  searchedQuery: SearchQuery | null;
  /**
   * How many times each preview model (an absolute `<id>_preview.glb` path) was rerun since
   * the app started. `ThreeViewer` keys itself by it, so a rerun remounts open viewers.
   * Paths never rerun have no entry.
   */
  modelRevisions: Record<string, number>;

  setQuery: (q: Partial<SearchQuery>) => void;
  setFilter: (f: Partial<FilterSpec>) => void;
  /** Replaces the filter, keeping "Show hidden files" unless `f` sets it */
  replaceFilter: (f: FilterSpec, collectionId?: string) => void;
  /** Clears the collection and every filter but "Show hidden files" */
  resetFilter: () => void;
  clearFilter: (key: keyof FilterSpec) => void;
  setSort: (field: SortField, order?: SortOrder) => void;
  /** Runs the query: clears the cache and fetches page 0 with the total */
  search: () => Promise<void>;
  /** Fetches the wanted pages that aren't cached or in flight, then evicts beyond the limit */
  ensurePages: (indices: number[]) => void;
  /** The grid reports the first visible index, which a refresh keeps in place */
  setViewTop: (index: number) => void;
  /**
   * Refetches the total and the wanted pages, keeping the stale ones on screen until they
   * arrive, then re-anchors on the asset that was at the top (C5)
   */
  refresh: () => Promise<void>;
  assetAt: (index: number) => Asset | undefined;
  /** A pinned asset, or a cached one */
  getById: (id: string) => Asset | undefined;
  /** Replaces each of `ids` with `fn(asset)` in its page and its pinned copy */
  patchCached: (ids: string | string[], fn: (asset: Asset) => Asset) => void;
  /**
   * Moves on with every metadata write (tags, collections, rating, label, favorite) made outside
   * the selection panel's own edits, so the panel reads its selection's summary again
   */
  metadataRevision: number;
  noteMetadataChange: () => void;
  patchAsset: (id: string, patch: Partial<Asset>) => Promise<void>;
  deleteAsset: (id: string, deleteFile?: boolean) => Promise<void>;
  deleteAssets: (ids: string[], deleteFile?: boolean) => Promise<void>;
  renameAsset: (id: string, newName: string) => Promise<Asset>;
  /**
   * Applies a finished preview: `thumbnailPath` replaces the old one, and `null` clears it. A
   * cached model whose bundled preview or fallback render is this asset, as its own file
   * (`render.filePath`) or its thumbnail before the job (`render.previousThumbnailPath`), shows
   * the new thumbnail instead, or the file itself when the thumbnail was cleared.
   */
  updateAssetPreview: (
    id: string,
    thumbnailPath: string | null,
    previewModel?: string,
    render?: { filePath: string; previousThumbnailPath?: string }
  ) => void;
  setPreviewStatus: (id: string, status: Asset['previewStatus']) => void;
  /**
   * Marks a preview failed. With `reason`, why the file stays without one, its thumbnail goes too,
   * as `preview::refuse_job` deleted it. Any other failure leaves the row's thumbnail.
   */
  failPreview: (id: string, reason?: string | null) => void;
  /** Bumps `path`'s revision in `modelRevisions` */
  bumpModelRevision: (path: string) => void;
  /** Re-fetches the given assets that are cached or pinned; other ids are ignored */
  refreshAssets: (ids: string[]) => Promise<void>;
}

const defaultQuery: SearchQuery = {
  text: '',
  filter: {},
  sort: { field: 'date', order: 'desc' },
  includeSubcollections: true,
};

/**
 * `next` with `prev`'s "Show hidden files", unless `next` sets it: a view setting that outlasts
 * picking a collection, a tag or a smart filter, as it does turning it on while one is picked.
 */
function keepView(prev: FilterSpec, next: FilterSpec): FilterSpec {
  return prev.showHidden && next.showHidden === undefined ? { ...next, showHidden: true } : next;
}

/**
 * What a search for `next` after one for `prev` does to the asset selection. Another folder,
 * search text or filter shows other assets, so the selection clears and no action reaches assets
 * the results no longer show. A re-sort shows the same ones, so the selection stays, as file
 * managers keep it, but every result moved, so the focus and Shift anchor indices are forgotten.
 */
function afterQueryChange(prev: SearchQuery, next: SearchQuery) {
  const members = (q: SearchQuery) => JSON.stringify({ ...q, sort: undefined });
  const ui = useUIStore.getState();
  if (members(prev) !== members(next)) ui.clearSelection();
  else if (JSON.stringify(prev.sort) !== JSON.stringify(next.sort)) ui.forgetSelectionMarks();
}

/** Clears the grid so a failed search can't leave results from an earlier query on screen */
function failedSearch(e: unknown): Partial<AssetStore> {
  return {
    ...emptyCache(),
    total: 0,
    fileTotal: 0,
    wanted: [],
    deleted: new Set(),
    searchError: String(e),
  };
}

/** The cached asset `id`, if its page is cached. */
function cachedAsset(s: Pick<PageCache, 'pages' | 'indexById'>, id: string): Asset | undefined {
  return findCached(s, id)?.asset;
}

/** A pinned asset, or a cached one; for selectors, which `getById` can't serve. */
export function lookupAsset(
  s: Pick<AssetStore, 'pinned' | 'pages' | 'indexById' | 'deleted'>,
  id: string
): Asset | undefined {
  if (s.deleted.has(id)) return undefined;
  return s.pinned.get(id) ?? cachedAsset(s, id);
}

/** Every cached and pinned asset, for lookups by something other than id. */
export function cachedAssets(s: Pick<AssetStore, 'pinned' | 'pages' | 'deleted'>): Asset[] {
  return [...[...s.pages.values()].flat(), ...s.pinned.values()].filter(
    (a) => !s.deleted.has(a.id)
  );
}

/** `pinned` with the copies `assets` holds newer versions of. */
function repin(pinned: Map<string, Asset>, assets: Iterable<Asset>): Map<string, Asset> {
  let next: Map<string, Asset> | null = null;
  for (const a of assets) {
    if (pinned.has(a.id) && pinned.get(a.id) !== a) (next ??= new Map(pinned)).set(a.id, a);
  }
  return next ?? pinned;
}

// The first visible index the grid last reported. It changes on every row scrolled, and only
// `refresh` reads it, so it stays out of the state that components subscribe to.
let viewTop = 0;

// Consecutive failed refreshes, for their retry backoff; reset by a search or a refresh that lands.
let refreshFailures = 0;

/** Masks deleted assets until the refresh that follows a delete replaces the cache (C4). */
function hideDeleted(ids: string[]) {
  useAssetStore.setState((s) => ({ deleted: new Set([...s.deleted, ...ids]) }));
}

// Consecutive failures per page, for the retry backoff; reset by every search and refresh.
let pageFailures = { generation: -1, counts: new Map<number, number>() };

function failuresOf(generation: number) {
  if (pageFailures.generation !== generation) pageFailures = { generation, counts: new Map() };
  return pageFailures.counts;
}

export const useAssetStore = create<AssetStore>()((set, get) => ({
  ...emptyCache(),
  total: 0,
  fileTotal: 0,
  pinned: new Map(),
  deleted: new Set(),
  pending: new Set(),
  wanted: [],
  metadataRevision: 0,
  generation: 0,
  epoch: 0,
  anchor: null,
  loading: false,
  searchError: null,
  query: defaultQuery,
  searchedQuery: null,
  modelRevisions: {},

  setQuery: (q) => set((s) => ({ query: { ...s.query, ...q } })),

  setFilter: (f) => set((s) => ({ query: { ...s.query, filter: { ...s.query.filter, ...f } } })),

  replaceFilter: (f, collectionId) =>
    set((s) => ({ query: { ...s.query, collectionId, filter: keepView(s.query.filter, f) } })),

  resetFilter: () =>
    set((s) => ({
      query: { ...s.query, collectionId: undefined, filter: keepView(s.query.filter, {}) },
    })),

  clearFilter: (key) =>
    set((s) => {
      const filter = { ...s.query.filter };
      delete filter[key];
      return { query: { ...s.query, filter } };
    }),

  setSort: (field, order) =>
    set((s) => {
      const currentOrder = s.query.sort.order;
      return {
        query: {
          ...s.query,
          sort: {
            field,
            order:
              order ?? (field === s.query.sort.field && currentOrder === 'desc' ? 'asc' : 'desc'),
          },
        },
      };
    }),

  search: async () => {
    const { query, searchedQuery } = get();
    if (searchedQuery) afterQueryChange(searchedQuery, query);
    set({ searchedQuery: query });
    const generation = get().generation + 1;
    refreshFailures = 0;
    // The old results stay on screen until page 0 replaces them
    set({ generation, loading: true, pending: new Set() });
    try {
      const result = await api.searchAssets({
        query,
        page: 0,
        pageSize: PAGE_SIZE,
        includeTotal: true,
      });
      if (generation !== get().generation) return;
      viewTop = 0;
      const cache = insertPage(emptyCache(), 0, result.assets, [0]);
      set((s) => ({
        ...cache,
        total: result.total ?? result.assets.length,
        fileTotal: result.fileTotal ?? result.total ?? result.assets.length,
        wanted: [0],
        pinned: repin(s.pinned, result.assets),
        deleted: new Set(),
        epoch: s.epoch + 1,
        anchor: null,
        searchError: null,
      }));
    } catch (e) {
      if (generation === get().generation) set(failedSearch(e));
    } finally {
      if (generation === get().generation) set({ loading: false });
    }
  },

  ensurePages: (indices) => {
    const s = get();
    const lastPage = pageOf(Math.max(0, s.total - 1));
    const wanted = indices.filter((p) => p >= 0 && p <= lastPage);
    set({ wanted, lru: touch(s, wanted).lru });
    // A search in flight replaces the cache, and the grid asks again once it has
    if (s.loading || s.total === 0) return;
    const missing = wanted.filter((p) => !s.pages.has(p) && !s.pending.has(p));
    if (missing.length === 0) return;
    const { generation, query } = s;
    set({ pending: new Set([...s.pending, ...missing]) });
    for (const page of missing) {
      api
        .searchAssets({ query, page, pageSize: PAGE_SIZE, includeTotal: false })
        .then((result) => {
          if (generation !== get().generation) return;
          failuresOf(generation).delete(page);
          set((cur) => ({
            ...insertPage(cur, page, result.assets, cur.wanted),
            pinned: repin(cur.pinned, result.assets),
          }));
        })
        .catch((e) => {
          console.error(`Failed to load page ${page}:`, e);
          if (generation !== get().generation) return;
          // The grid asks again only when its wanted pages change, so a failed page it still
          // shows would stay placeholders: ask again, waiting longer after each failure
          const counts = failuresOf(generation);
          const failures = (counts.get(page) ?? 0) + 1;
          counts.set(page, failures);
          setTimeout(() => {
            const cur = get();
            if (cur.generation === generation && cur.wanted.includes(page)) {
              cur.ensurePages(cur.wanted);
            }
          }, retryDelay(failures));
        })
        .finally(() => {
          if (generation !== get().generation) return;
          set((cur) => {
            const pending = new Set(cur.pending);
            pending.delete(page);
            return { pending };
          });
        });
    }
  },

  setViewTop: (index) => {
    viewTop = index;
  },

  refresh: async () => {
    const s = get();
    // The search in flight may have read the library before it changed
    if (s.loading) return get().search();
    const generation = s.generation + 1;
    set({ generation, pending: new Set() });
    const from = viewTop;
    const anchorId = assetAt(s, from)?.id;
    const pages = refreshPages(s.wanted.length > 0 ? s.wanted : [pageOf(from)], from, s.total);
    try {
      const results = await Promise.all(
        pages.map((page, i) =>
          api.searchAssets({ query: s.query, page, pageSize: PAGE_SIZE, includeTotal: i === 0 })
        )
      );
      if (generation !== get().generation) return;
      const total = results[0].total ?? s.total;
      const fileTotal = results[0].fileTotal ?? s.fileTotal;
      let cache = emptyCache();
      results.forEach((r, i) => {
        if (r.assets.length > 0) cache = insertPage(cache, pages[i], r.assets, pages);
      });
      const to = findAnchor(cache.pages, anchorId, from, total);
      viewTop = to;
      refreshFailures = 0;
      set((cur) => ({
        ...cache,
        total,
        fileTotal,
        pinned: repin(
          cur.pinned,
          results.flatMap((r) => r.assets)
        ),
        deleted: new Set(),
        epoch: cur.epoch + 1,
        anchor: { from, to },
        searchError: null,
      }));
    } catch (e) {
      // The cached results belong to this same query, so keep them, and ask for the wanted pages
      // that were in flight. Deleted assets stay masked and the rest stale until a refresh lands,
      // so try again, waiting longer after each failure, unless a newer search or refresh ran.
      console.error('Failed to refresh assets:', e);
      get().ensurePages(get().wanted);
      // A query whose search failed (an FTS syntax error) fails every refresh the same way and
      // has nothing cached to keep in place: only a new search or the next event tries again
      if (get().searchError) return;
      refreshFailures += 1;
      setTimeout(() => {
        if (get().generation === generation) void get().refresh();
      }, retryDelay(refreshFailures));
    }
  },

  assetAt: (index) => assetAt(get(), index),

  getById: (id) => lookupAsset(get(), id),

  patchCached: (ids, fn) => {
    const s = get();
    const patched = patchAssets(s, s.pinned, typeof ids === 'string' ? [ids] : ids, fn);
    if (patched) set(patched);
  },

  noteMetadataChange: () => set((s) => ({ metadataRevision: s.metadataRevision + 1 })),

  patchAsset: async (id, patch) => {
    const updated = await api.updateAsset(id, patch);
    get().patchCached(id, () => updated);
    get().noteMetadataChange();
  },

  // Deletes shift every later index, so they refetch the wanted pages rather than splice (C4)
  deleteAsset: async (id, deleteFile = true) => {
    await api.deleteAsset(id, deleteFile);
    useUIStore.getState().dropFromSelection([id]);
    hideDeleted([id]);
    await get().refresh();
  },

  deleteAssets: async (ids, deleteFile = true) => {
    try {
      await api.deleteAssets(ids, deleteFile);
    } catch (err) {
      // A partial failure names the assets that were not deleted; the rest are gone, so drop
      // them now rather than leave them selected for a second delete to send again.
      const failed = new Set((err as Partial<DeleteAssetsError> | null)?.failedIds ?? ids);
      const gone = ids.filter((id) => !failed.has(id));
      if (gone.length > 0) {
        useUIStore.getState().dropFromSelection(gone);
        hideDeleted(gone);
        await get().refresh();
      }
      throw err;
    }
    useUIStore.getState().dropFromSelection(ids);
    hideDeleted(ids);
    await get().refresh();
  },

  renameAsset: async (id, newName) => {
    const updated = await api.renameAsset(id, newName);
    get().patchCached(id, () => updated);
    return updated;
  },

  updateAssetPreview: (id, thumbnailPath, previewModel, render) => {
    usePacksStore.getState().applyPreview({ assetId: id, thumbnailPath, render });
    get().patchCached(id, (asset) => ({
      ...asset,
      thumbnailPath: thumbnailPath ?? undefined,
      previewStatus: 'done',
      previewReason: undefined,
      metadata: previewModel ? { ...asset.metadata, preview_model: previewModel } : asset.metadata,
    }));
    if (!render) return;
    const shown = new Set([render.filePath, render.previousThumbnailPath].filter(Boolean));
    const picture = thumbnailPath ?? render.filePath;
    for (const field of ['bundledPreview', 'fallbackRender'] as const) {
      const rendered = cachedAssets(get())
        .filter((a) => a[field] && shown.has(a[field]) && a[field] !== picture)
        .map((a) => a.id);
      if (rendered.length > 0) {
        get().patchCached(rendered, (asset) => ({ ...asset, [field]: picture }));
      }
    }
  },

  setPreviewStatus: (id, status) => {
    get().patchCached(id, (asset) => ({ ...asset, previewStatus: status }));
  },

  failPreview: (id, reason) => {
    get().patchCached(id, (asset) => ({
      ...asset,
      previewStatus: 'error',
      previewReason: reason ?? undefined,
      thumbnailPath: reason ? undefined : asset.thumbnailPath,
    }));
  },

  bumpModelRevision: (path) =>
    set((s) => ({
      modelRevisions: { ...s.modelRevisions, [path]: (s.modelRevisions[path] ?? 0) + 1 },
    })),

  refreshAssets: async (ids) => {
    const loaded = ids.filter((id) => lookupAsset(get(), id));
    const fetched = await Promise.all(
      loaded.map((id) =>
        api.getAsset(id).catch((e) => {
          console.error(`Failed to refresh asset ${id}:`, e);
          return null;
        })
      )
    );
    const updated = new Map(fetched.filter((a): a is Asset => a !== null).map((a) => [a.id, a]));
    if (updated.size === 0) return;
    get().patchCached([...updated.keys()], (a) => updated.get(a.id) ?? a);
  },
}));

// Pins copies of the selected and focused assets, so evicting their pages keeps them (D3)
useUIStore.subscribe((ui, prev) => {
  if (ui.selectedAssetIds === prev.selectedAssetIds && ui.focusedAssetId === prev.focusedAssetId) {
    return;
  }
  const s = useAssetStore.getState();
  const ids = new Set(ui.selectedAssetIds);
  if (ui.focusedAssetId) ids.add(ui.focusedAssetId);
  const pinned = new Map<string, Asset>();
  for (const id of ids) {
    const asset = cachedAsset(s, id) ?? s.pinned.get(id);
    if (asset) pinned.set(id, asset);
  }
  const same =
    pinned.size === s.pinned.size && [...pinned].every(([id, a]) => s.pinned.get(id) === a);
  if (!same) useAssetStore.setState({ pinned });
});

/**
 * Shows asset `id` in the detail panel's Game tab, as an Export view's problem links do. The
 * asset may be in no page the grid holds, so it is fetched and pinned before it is selected.
 */
export async function openGameTab(id: string) {
  const asset = await api.getAsset(id);
  useAssetStore.setState((s) => ({ pinned: new Map(s.pinned).set(asset.id, asset) }));
  const ui = useUIStore.getState();
  ui.selectAsset(asset.id);
  ui.setDetailTab('game');
  if (!ui.detailPanelOpen) ui.toggleDetailPanel();
}

// ── Export edits ──────────────────────────────────────────────────────────
interface ExportEditStore {
  /** The ids the last export edit wrote, with a count that tells two edits apart */
  last: { ids: string[]; seq: number } | null;
  /** Says an export edit wrote `ids`, so an open Export view holding one asks for a new Check */
  noteEdited: (ids: string[]) => void;
}

export const useExportEditStore = create<ExportEditStore>()((set) => ({
  last: null,
  noteEdited: (ids) => set((s) => ({ last: { ids, seq: (s.last?.seq ?? 0) + 1 } })),
}));

// ── Auto-tagging Store ────────────────────────────────────────────────────
interface AutotagStore {
  runs: RunSummary[];
  /** null until loaded */
  providers: AutotagProviderOption[] | null;
  /** What "Suggest tags" uses; null until loaded */
  lastUsed: AutotagLastUsed | null;
  runsPanelOpen: boolean;
  /** What the open run dialog would tag, or null when it is closed */
  dialogTarget: AutotagTarget | null;
  /** The run whose review modal is open */
  reviewRunId: string | null;
  fetchRuns: () => Promise<void>;
  fetchProviders: () => Promise<void>;
  /** Reads the last-used provider and mode, which every run start saves */
  fetchLastUsed: () => Promise<void>;
  /**
   * Takes an `autotag:updated` event: the runs, and re-fetches the loaded assets that changed,
   * and the tags when a run created some
   */
  applyUpdate: (update: AutotagUpdate) => void;
  setRunsPanelOpen: (open: boolean) => void;
  openAutotagDialog: (target: AutotagTarget | null) => void;
  /** Opens a run's review in place of the Runs panel, or closes it with null */
  openReview: (runId: string | null) => void;
}

export const useAutotagStore = create<AutotagStore>()((set) => ({
  runs: [],
  providers: null,
  lastUsed: null,
  runsPanelOpen: false,
  dialogTarget: null,
  reviewRunId: null,

  fetchRuns: async () => {
    set({ runs: await api.listAutotagRuns() });
  },

  fetchProviders: async () => {
    set({ providers: await api.listAutotagProviders() });
  },

  fetchLastUsed: async () => {
    set({ lastUsed: await api.getAutotagLastUsed() });
  },

  applyUpdate: ({ runs, changedAssetIds, tagsChanged }) => {
    set({ runs });
    if (tagsChanged) useTagStore.getState().fetchTags().catch(console.error);
    if (changedAssetIds.length > 0) {
      useAssetStore.getState().refreshAssets(changedAssetIds);
      useAssetStore.getState().noteMetadataChange();
    }
  },

  setRunsPanelOpen: (runsPanelOpen) => set({ runsPanelOpen }),
  openAutotagDialog: (dialogTarget) => set({ dialogTarget }),
  openReview: (reviewRunId) =>
    set(reviewRunId ? { reviewRunId, runsPanelOpen: false } : { reviewRunId }),
}));

// ── Tag Store ─────────────────────────────────────────────────────────────
interface TagStore {
  tags: Tag[];
  tagMap: Map<string, Tag>;
  fetchTags: () => Promise<void>;
  createTag: (name: string, parentId?: string) => Promise<void>;
  updateTag: (id: string, patch: TagPatch) => Promise<void>;
  deleteTag: (id: string) => Promise<void>;
}

export const useTagStore = create<TagStore>()((set) => ({
  tags: [],
  tagMap: new Map(),

  fetchTags: async () => {
    const tags = await api.listTags();
    set({ tags, tagMap: new Map(tags.map((t) => [t.id, t])) });
  },

  createTag: async (name, parentId) => {
    const tag = await api.createTag(name, parentId);
    set((s) => ({
      tags: [...s.tags, tag],
      tagMap: new Map(s.tagMap).set(tag.id, tag),
    }));
  },

  updateTag: async (id, patch) => {
    const tag = await api.updateTag(id, patch);
    set((s) => ({
      tags: s.tags.map((t) => (t.id === id ? tag : t)),
      tagMap: new Map(s.tagMap).set(id, tag),
    }));
  },

  deleteTag: async (id) => {
    await api.deleteTag(id);
    set((s) => {
      const tagMap = new Map(s.tagMap);
      tagMap.delete(id);
      return { tags: s.tags.filter((t) => t.id !== id), tagMap };
    });
  },
}));

// ── Collection Store ──────────────────────────────────────────────────────
interface CollectionStore {
  collections: Collection[];
  fetchCollections: () => Promise<void>;
  createCollection: (
    name: string,
    description?: string,
    parentId?: string,
    isSmart?: boolean,
    filterSpec?: string
  ) => Promise<void>;
  addToCollection: (collectionId: string, assetIds: string[]) => Promise<void>;
  removeFromCollection: (collectionId: string, assetIds: string[]) => Promise<void>;
  deleteCollection: (id: string) => Promise<void>;
}

let namedCollections: Collection[] | undefined;
let collectionNames = new Map<string, string>();

/**
 * Collection id to name, for `useCollectionStore`. It rebuilds the map only when the collection
 * list changes, so every grid card shares one map instead of building its own.
 */
export function selectCollectionNames(s: { collections: Collection[] }): Map<string, string> {
  if (s.collections !== namedCollections) {
    namedCollections = s.collections;
    collectionNames = new Map(s.collections.map((c) => [c.id, c.name]));
  }
  return collectionNames;
}

export const useCollectionStore = create<CollectionStore>()((set) => ({
  collections: [],

  fetchCollections: async () => {
    const collections = await api.listCollections();
    set({ collections });
  },

  createCollection: async (name, description, parentId, isSmart, filterSpec) => {
    const col = await api.createCollection(name, description, parentId, isSmart, filterSpec);
    set((s) => ({ collections: [...s.collections, col] }));
  },

  addToCollection: async (collectionId, assetIds) => {
    await api.addToCollection(collectionId, assetIds);
    set((s) => ({
      collections: s.collections.map((c) =>
        c.id === collectionId ? { ...c, assetIds: [...new Set([...c.assetIds, ...assetIds])] } : c
      ),
    }));
    useAssetStore.getState().patchCached(assetIds, (a) => ({
      ...a,
      collections: [...new Set([...(a.collections ?? []), collectionId])],
    }));
  },

  removeFromCollection: async (collectionId, assetIds) => {
    await api.removeFromCollection(collectionId, assetIds);
    set((s) => ({
      collections: s.collections.map((c) =>
        c.id === collectionId
          ? { ...c, assetIds: c.assetIds.filter((id) => !assetIds.includes(id)) }
          : c
      ),
    }));
    useAssetStore.getState().patchCached(assetIds, (a) => ({
      ...a,
      collections: (a.collections ?? []).filter((cid) => cid !== collectionId),
    }));
  },

  deleteCollection: async (id) => {
    await api.deleteCollection(id);
    set((s) => ({ collections: s.collections.filter((c) => c.id !== id) }));
  },
}));

export { useFolderTreeStore } from './folderTree';
export { useGroupDetailStore, shownMember } from './groupDetail';
export { extensionCount, kindCount, useLiveCountsStore } from './liveCounts';

export { usePacksStore, packKey, packRef } from './packs';
export { usePackDetailStore } from './packDetail';
export {
  useFolderActionStore,
  applyFolderAction,
  revealFolder,
  type FolderTarget,
} from './folderActions';

/**
 * Selects tree node `folder` and searches it. A folder names its own library, so it replaces the
 * library and collection selection. The sidebar also clears its smart filter.
 */
export function selectFolder(folder: FolderRef) {
  const ui = useUIStore.getState();
  ui.setActiveCollection(null);
  ui.clearLibrarySelection();
  const assets = useAssetStore.getState();
  assets.setQuery({
    libraryIds: undefined,
    libraryId: undefined,
    collectionId: undefined,
    folder,
  });
  void assets.search();
}

/**
 * A click on library `libraryId`'s row with the modifiers' `mode`, in the Libraries list's `order`,
 * and a search of the libraries it leaves selected (all of them when none is). It leaves any
 * collection, and `clickLibrary` does that in the same write as the selection, so a Ctrl or Shift
 * click adds to the libraries already selected (`setActiveCollection` would empty them first).
 */
export function clickLibraryRow(libraryId: string, mode: ClickMode, order: string[]) {
  useUIStore.getState().clickLibrary(libraryId, mode, order);
  const selected = useUIStore.getState().selectedLibraryIds;
  const assets = useAssetStore.getState();
  assets.setQuery({
    libraryIds: selected.length > 0 ? selected : undefined,
    libraryId: selected.length === 1 ? selected[0] : undefined,
    collectionId: undefined,
    folder: undefined,
  });
  void assets.search();
}

/** Selects library `libraryId`'s row alone and searches it. */
export function selectLibrary(libraryId: string) {
  useUIStore.getState().setActiveLibrary(libraryId);
  const assets = useAssetStore.getState();
  assets.setQuery({
    libraryIds: [libraryId],
    libraryId,
    collectionId: undefined,
    folder: undefined,
  });
  void assets.search();
}

/**
 * Opens a pack card (D19): selects the pack's node in the tree, expanding the folders above it,
 * so the main area shows the pack's assets. A library that is itself one pack is its row.
 */
export async function openPack(pack: Pick<PackCard, 'libraryId' | 'path'>) {
  if (pack.path === '') {
    selectLibrary(pack.libraryId);
    return;
  }
  selectFolder({ libraryId: pack.libraryId, path: pack.path });
  await useFolderTreeStore.getState().reveal(pack.libraryId, pack.path);
}
