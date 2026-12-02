import { afterEach, beforeEach, describe, expect, spyOn, test } from 'bun:test';
import { api } from '../api';
import { clickLibraryRow, useAssetStore, useUIStore } from '.';
import { PAGE_SIZE, emptyCache } from './pageCache';
import {
  clickAsset,
  copyPaths,
  focusedIndex,
  moveFocus,
  selectAllResults,
  toggleFavorites,
} from './selection';
import type { Asset, SearchQuery, SearchResult } from '../types';

const real = {
  searchAssets: api.searchAssets,
  searchAssetIds: api.searchAssetIds,
  assetPaths: api.assetPaths,
  toggleFavorite: api.toggleFavorite,
};

const asset = (i: number) =>
  ({ id: `a${i}`, fileName: `a${i}.png`, filePath: `/lib/a${i}.png` }) as unknown as Asset;
// 450 results: page 0 (0-199) loads with the search, pages 1 and 2 don't
const TOTAL = 450;
const all = Array.from({ length: TOTAL }, (_, i) => asset(i));
const ids = (from: number, to: number) => all.slice(from, to + 1).map((a) => a.id);

let idCalls: { query: SearchQuery; offset: number; limit: number }[];

beforeEach(async () => {
  idCalls = [];
  api.searchAssets = async (payload) => {
    const start = payload.page * payload.pageSize;
    const result: SearchResult = {
      assets: all.slice(start, start + payload.pageSize),
      page: payload.page,
      pageSize: payload.pageSize,
      total: TOTAL,
    };
    return result;
  };
  api.searchAssetIds = async (query, offset, limit) => {
    idCalls.push({ query, offset, limit });
    return all.slice(offset, offset + limit).map((a) => a.id);
  };
  useAssetStore.setState({
    ...emptyCache(),
    total: 0,
    pinned: new Map(),
    deleted: new Set(),
    pending: new Set(),
    wanted: [],
    loading: false,
  });
  useUIStore.getState().clearSelection();
  await useAssetStore.getState().search();
});

afterEach(() => {
  Object.assign(api, real);
  useUIStore.getState().clearSelection();
});

const selected = () => [...useUIStore.getState().selectedAssetIds].sort();
const sorted = (list: string[]) => [...list].sort();

/** Serves pages from `list()` and ids from `idList()`, read on every call. */
function serveFrom(list: () => Asset[], idList: () => Asset[] = list) {
  api.searchAssets = async (payload) => {
    const start = payload.page * payload.pageSize;
    const assets = list();
    return {
      assets: assets.slice(start, start + payload.pageSize),
      page: payload.page,
      pageSize: payload.pageSize,
      total: assets.length,
    };
  };
  api.searchAssetIds = async (query, offset, limit) => {
    idCalls.push({ query, offset, limit });
    return idList()
      .slice(offset, offset + limit)
      .map((a) => a.id);
  };
}

describe('clicking results', () => {
  test('a plain click selects one asset and a Ctrl click toggles another', async () => {
    await clickAsset('a5', 5, 'replace');
    await clickAsset('a8', 8, 'toggle');
    expect(selected()).toEqual(['a5', 'a8']);
    await clickAsset('a5', 5, 'toggle');
    expect(selected()).toEqual(['a8']);
    expect(useUIStore.getState().focusedAssetId).toBe('a5');
  });

  test('Shift selects the range from the anchor, read from the loaded pages', async () => {
    await clickAsset('a5', 5, 'replace');
    await clickAsset('a2', 2, 'range');
    expect(selected()).toEqual(sorted(ids(2, 5)));
    // The anchor stays: a second Shift click ranges from a5 again
    await clickAsset('a9', 9, 'range');
    expect(selected()).toEqual(sorted(ids(5, 9)));
    expect(useUIStore.getState().focusedAssetId).toBe('a9');
    expect(idCalls).toEqual([]);
  });

  test('a Shift range over pages that are not loaded asks for their ids', async () => {
    await clickAsset('a10', 10, 'replace');
    await clickAsset('a300', 300, 'range');
    expect(selected()).toEqual(sorted(ids(10, 300)));
    expect(idCalls.map(({ offset, limit }) => [offset, limit])).toEqual([[10, 292]]);
  });

  test('Ctrl+Shift adds the range to the selection', async () => {
    await clickAsset('a1', 1, 'replace');
    await clickAsset('a5', 5, 'toggle');
    await clickAsset('a7', 7, 'addRange');
    expect(selected()).toEqual(sorted(['a1', ...ids(5, 7)]));
  });

  test('Shift with no anchor selects the clicked asset alone', async () => {
    await clickAsset('a4', 4, 'range');
    expect(selected()).toEqual(['a4']);
  });

  test('clearing the selection forgets the anchor', async () => {
    await clickAsset('a5', 5, 'replace');
    useUIStore.getState().clearSelection();
    await clickAsset('a9', 9, 'range');
    expect(selected()).toEqual(['a9']);
  });
});

describe('the store owns the anchor, focus index and sequence', () => {
  const ui = () => useUIStore.getState();

  test('selecting by id alone, which knows no index, leaves no anchor to range from', async () => {
    await clickAsset('a5', 5, 'replace');
    ui().selectAsset('a9');
    expect(ui().selectionAnchor).toBeNull();
    await clickAsset('a2', 2, 'range');
    expect(selected()).toEqual(['a2']);
  });

  test('deleting the anchor drops it; deleting another selected asset keeps it', async () => {
    await clickAsset('a5', 5, 'replace');
    await clickAsset('a7', 7, 'toggle');
    ui().dropFromSelection(['a5']);
    expect(ui().selectionAnchor).toEqual({ id: 'a7', index: 7 });
    await clickAsset('a9', 9, 'range');
    expect(selected()).toEqual(sorted(ids(7, 9)));
    ui().dropFromSelection(['a7']);
    expect(ui().selectionAnchor).toBeNull();
    expect(selected()).toEqual(sorted(['a8', 'a9']));
  });

  test('focusing by id forgets the focus index, so a key move starts from the visible rows', async () => {
    await moveFocus(5, false);
    expect(focusedIndex()).toBe(5);
    // a300's page isn't loaded and it was focused with no index
    ui().focusAsset('a300');
    expect(focusedIndex()).toBeNull();
  });

  test('a store write drops a range still waiting for the backend', async () => {
    let answer: (list: string[]) => void = () => {};
    api.searchAssetIds = (_query, offset, limit) => {
      idCalls.push({ query: _query, offset, limit });
      return new Promise((resolve) => (answer = resolve));
    };
    await clickAsset('a10', 10, 'replace');
    const pending = clickAsset('a300', 300, 'range');
    ui().selectAsset('a1');
    answer(ids(10, 301));
    await pending;
    expect(selected()).toEqual(['a1']);
  });
});

describe('select all', () => {
  test('selects every result, loaded or not', async () => {
    await selectAllResults();
    expect(useUIStore.getState().selectedAssetIds.size).toBe(TOTAL);
    expect(idCalls.map(({ offset, limit }) => [offset, limit])).toEqual([[0, TOTAL + 1]]);
  });

  test('leaves out assets deleted since the last refresh', async () => {
    useAssetStore.setState({ deleted: new Set(['a3']) });
    await selectAllResults();
    expect(useUIStore.getState().selectedAssetIds.has('a3')).toBe(false);
    expect(useUIStore.getState().selectedAssetIds.size).toBe(TOTAL - 1);
  });

  test('an answer that comes after a new search is dropped', async () => {
    let answer: (ids: string[]) => void = () => {};
    api.searchAssetIds = () => new Promise((resolve) => (answer = resolve));
    const pending = selectAllResults();
    useAssetStore.getState().setQuery({ text: 'rock' });
    await useAssetStore.getState().search();
    answer(ids(0, TOTAL - 1));
    await pending;
    expect(selected()).toEqual([]);
  });
});

describe('moving the focus with the keyboard', () => {
  test('selects the asset moved to, fetching its id when its page is not loaded', async () => {
    await moveFocus(449, false);
    expect(selected()).toEqual(['a449']);
    expect(useUIStore.getState().focusedAssetId).toBe('a449');
    expect(focusedIndex()).toBe(449);
  });

  test('a loaded result is moved to at once, so the next key in the same task moves on from it', () => {
    void moveFocus(1, false);
    expect(focusedIndex()).toBe(1);
    void moveFocus(4, false);
    void moveFocus(9, true);
    expect(selected()).toEqual(sorted(ids(4, 9)));
    expect(focusedIndex()).toBe(9);
  });

  test('with Shift, selects the range from the anchor to it', async () => {
    await moveFocus(3, false);
    await moveFocus(6, true);
    expect(selected()).toEqual(sorted(ids(3, 6)));
    expect(useUIStore.getState().focusedAssetId).toBe('a6');
    // The anchor stays at a3
    await moveFocus(1, true);
    expect(selected()).toEqual(sorted(ids(1, 3)));
  });
});

describe('reads whose indices lag the backend', () => {
  // 1000 results, 5 pages: 0 and 4 load, the three between them don't, nor does a refresh from
  // the top reach past page 1
  const big = Array.from({ length: 1000 }, (_, i) => asset(i));
  const bigIds = (from: number, to: number) => big.slice(from, to + 1).map((a) => a.id);
  async function loadEnds() {
    await useAssetStore.getState().search();
    useAssetStore.getState().ensurePages([0, 4]);
    while (!useAssetStore.getState().pages.has(4)) await new Promise((r) => setTimeout(r, 5));
  }

  // A file added before every result, which the loaded pages don't know of yet
  const added = [asset(9999), ...big];

  test('refreshes and asks again when the answer does not begin and end with the two ends', async () => {
    let current = big;
    serveFrom(() => current);
    await loadEnds();
    await clickAsset('a10', 10, 'replace');
    current = added;
    await clickAsset('a900', 900, 'range');
    expect(selected()).toEqual(sorted(bigIds(10, 900)));
    expect(useUIStore.getState().focusedAssetId).toBe('a900');
    // The first answer was shifted by one; the second came after the refresh moved both ends
    expect(idCalls.map(({ offset, limit }) => [offset, limit])).toEqual([
      [10, 892],
      [11, 892],
    ]);
  });

  test('is dropped, not shifted, when the ends still do not line up', async () => {
    serveFrom(
      () => big,
      () => added
    );
    await loadEnds();
    await clickAsset('a10', 10, 'replace');
    const warn = spyOn(console, 'warn').mockImplementation(() => {});
    await clickAsset('a900', 900, 'range');
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
    expect(selected()).toEqual(['a10']);
    expect(useUIStore.getState().focusedAssetId).toBe('a900');
    expect(idCalls.map(({ offset, limit }) => [offset, limit])).toEqual([
      [10, 892],
      [10, 892],
    ]);
  });
});

describe('select all and keyboard moves whose indices lag the backend', () => {
  // A file added before every result, which the grid (450 results, page 0 loaded) doesn't know of
  const added = [asset(9999), ...all];

  test('select all refreshes when the backend holds another count, then takes what it shows', async () => {
    let current = all;
    serveFrom(() => current);
    await useAssetStore.getState().search();
    current = added;
    await selectAllResults();
    expect(selected()).toEqual(sorted(added.map((a) => a.id)));
    expect(useAssetStore.getState().total).toBe(TOTAL + 1);
    expect(idCalls.map(({ offset, limit }) => [offset, limit])).toEqual([
      [0, TOTAL + 1],
      [0, TOTAL + 2],
    ]);
  });

  test('select all selects nothing rather than a shifted set when a refresh does not settle it', async () => {
    serveFrom(
      () => all,
      () => added
    );
    await useAssetStore.getState().search();
    const warn = spyOn(console, 'warn').mockImplementation(() => {});
    await selectAllResults();
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
    expect(selected()).toEqual([]);
  });

  test('End to an unloaded row lands on the last result the backend holds', async () => {
    let current = all;
    serveFrom(() => current);
    await useAssetStore.getState().search();
    await moveFocus(10, false);
    current = added;
    await moveFocus(TOTAL - 1, false);
    expect(selected()).toEqual(['a449']);
    expect(focusedIndex()).toBe(TOTAL);
    // Read from the focused a10: first shifted, then after the refresh from its new index
    expect(idCalls.map(({ offset, limit }) => [offset, limit])).toEqual([
      [10, TOTAL - 10 + 1],
      [11, TOTAL - 10 + 1],
    ]);
  });

  test('Shift+End ranges to the last result, not the one before it', async () => {
    let current = all;
    serveFrom(() => current);
    await useAssetStore.getState().search();
    await moveFocus(10, false);
    current = added;
    await moveFocus(TOTAL - 1, true);
    expect(selected()).toEqual(sorted(ids(10, TOTAL - 1)));
    expect(useUIStore.getState().focusedAssetId).toBe('a449');
  });

  test('a move keeps its step from the focused asset when rows shift but the count does not', async () => {
    let current = all;
    serveFrom(() => current);
    await useAssetStore.getState().search();
    await moveFocus(10, false);
    // One file added at the front, the last one gone: the same count, every row one down
    current = [asset(9999), ...all.slice(0, TOTAL - 1)];
    await moveFocus(310, false);
    expect(selected()).toEqual(['a310']);
    expect(focusedIndex()).toBe(311);
  });

  test('a move whose read never agrees with the grid is dropped', async () => {
    serveFrom(
      () => all,
      () => added
    );
    await useAssetStore.getState().search();
    await moveFocus(10, false);
    const warn = spyOn(console, 'warn').mockImplementation(() => {});
    await moveFocus(TOTAL - 1, false);
    warn.mockRestore();
    expect(selected()).toEqual(['a10']);
    expect(useUIStore.getState().focusedAssetId).toBe('a10');
  });
});

describe('a new search', () => {
  test('clears the selection when the query changed', async () => {
    await clickAsset('a5', 5, 'replace');
    await useAssetStore.getState().search();
    expect(selected()).toEqual(['a5']);
    useAssetStore.getState().setFilter({ kinds: ['texture'] });
    await useAssetStore.getState().search();
    expect(selected()).toEqual([]);
    expect(useUIStore.getState().focusedAssetId).toBeNull();
  });

  test('keeps the selection when only the sort changed, and starts ranges over', async () => {
    await clickAsset('a5', 5, 'replace');
    await clickAsset('a7', 7, 'toggle');
    useAssetStore.getState().setSort('name', 'asc');
    await useAssetStore.getState().search();
    expect(selected()).toEqual(['a5', 'a7']);
    // The anchor's old index means nothing in the new order: Shift acts as a plain click
    await clickAsset('a9', 9, 'range');
    expect(selected()).toEqual(['a9']);
  });
});

describe('acting on the selection', () => {
  test('a favorite toggle shows its result on the loaded assets', async () => {
    let sent: string[] = [];
    api.toggleFavorite = async (list) => {
      sent = list;
      return true;
    };
    expect(await toggleFavorites(['a1', 'a300'])).toBe(true);
    expect(sent).toEqual(['a1', 'a300']);
    expect(useAssetStore.getState().getById('a1')?.isFavorite).toBe(true);
  });

  test('a toggle that unfavorites shows it on the loaded assets', async () => {
    useAssetStore.getState().patchCached(['a1', 'a2'], (a) => ({ ...a, isFavorite: true }));
    api.toggleFavorite = async () => false;
    expect(await toggleFavorites(['a1', 'a2'])).toBe(false);
    expect(useAssetStore.getState().getById('a1')?.isFavorite).toBe(false);
    expect(useAssetStore.getState().getById('a2')?.isFavorite).toBe(false);
  });

  test('a failed toggle rejects and leaves the loaded assets as they were', async () => {
    useAssetStore.getState().patchCached('a1', (a) => ({ ...a, isFavorite: true }));
    api.toggleFavorite = async () => {
      throw new Error('database is locked');
    };
    await expect(toggleFavorites(['a1', 'a2'])).rejects.toThrow('database is locked');
    expect(useAssetStore.getState().getById('a1')?.isFavorite).toBe(true);
    expect(useAssetStore.getState().getById('a2')?.isFavorite).toBeUndefined();
  });

  describe('copying paths', () => {
    let copied: string[];
    const realClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
    beforeEach(() => {
      copied = [];
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: async (text: string) => void copied.push(text) },
      });
    });
    afterEach(() => {
      if (realClipboard) Object.defineProperty(navigator, 'clipboard', realClipboard);
      else delete (navigator as { clipboard?: unknown }).clipboard;
    });

    test('copies loaded assets from the page cache', async () => {
      api.assetPaths = async () => {
        throw new Error('asked the backend');
      };
      expect(await copyPaths(['a1', 'a2'])).toBe(2);
      expect(copied).toEqual(['/lib/a1.png\n/lib/a2.png']);
    });

    test('asks the backend when any asset is not loaded', async () => {
      api.assetPaths = async (list) => list.map((id) => `/lib/${id}.png`);
      expect(await copyPaths(['a1', `a${PAGE_SIZE + 50}`])).toBe(2);
      expect(copied).toEqual([`/lib/a1.png\n/lib/a${PAGE_SIZE + 50}.png`]);
    });

    describe('where the clipboard takes a ClipboardItem', () => {
      const realItem = (globalThis as { ClipboardItem?: unknown }).ClipboardItem;
      let written: Record<string, Promise<Blob>>[];
      beforeEach(() => {
        written = [];
        (globalThis as { ClipboardItem?: unknown }).ClipboardItem = class {
          constructor(readonly items: Record<string, Promise<Blob>>) {}
        };
        Object.defineProperty(navigator, 'clipboard', {
          configurable: true,
          value: {
            writeText: async (text: string) => void copied.push(text),
            write: async (items: { items: Record<string, Promise<Blob>> }[]) =>
              void written.push(...items.map((i) => i.items)),
          },
        });
      });
      afterEach(() => {
        (globalThis as { ClipboardItem?: unknown }).ClipboardItem = realItem;
      });

      test('hands it the backend paths before they arrive, as plain text joined by lines', async () => {
        let answer: (paths: string[]) => void = () => {};
        api.assetPaths = () => new Promise((resolve) => (answer = resolve));
        const copy = copyPaths(['a1', `a${PAGE_SIZE + 50}`]);
        // The clipboard gets the item while the key press is still the latest input
        await Promise.resolve();
        expect(written).toHaveLength(1);
        expect(Object.keys(written[0])).toEqual(['text/plain']);
        answer(['/lib/a1.png', `/lib/a${PAGE_SIZE + 50}.png`]);
        const blob = await written[0]['text/plain'];
        expect(blob.type).toStartWith('text/plain');
        expect(await blob.text()).toBe(`/lib/a1.png\n/lib/a${PAGE_SIZE + 50}.png`);
        expect(await copy).toBe(2);
        expect(copied).toEqual([]);
      });

      test('counts only the paths the backend found', async () => {
        api.assetPaths = async () => ['/lib/a1.png'];
        expect(await copyPaths(['a1', 'gone'])).toBe(1);
        expect(await (await written[0]['text/plain']).text()).toBe('/lib/a1.png');
      });
    });
  });
});

describe('the Libraries list', () => {
  const order = ['l1', 'l2', 'l3', 'l4'];

  test('a row click searches what it leaves selected, and Ctrl and Shift add to the selection', () => {
    const ui = () => useUIStore.getState();
    const query = () => useAssetStore.getState().query;
    ui().setActiveCollection('c1');
    clickLibraryRow('l1', 'replace', order);
    expect(ui().activeCollectionId).toBeNull();
    expect(query()).toMatchObject({ libraryIds: ['l1'], libraryId: 'l1' });
    clickLibraryRow('l3', 'range', order);
    expect(query()).toMatchObject({ libraryIds: ['l1', 'l2', 'l3'], libraryId: undefined });
    // Ctrl takes the middle one out, and keeps the others
    clickLibraryRow('l2', 'toggle', order);
    expect(ui().selectedLibraryIds).toEqual(['l1', 'l3']);
    expect(query().libraryIds).toEqual(['l1', 'l3']);
    clickLibraryRow('l4', 'toggle', order);
    expect(ui().selectedLibraryIds).toEqual(['l1', 'l3', 'l4']);
    // Toggling every one off searches all libraries
    for (const id of ['l1', 'l3', 'l4']) clickLibraryRow(id, 'toggle', order);
    expect(query().libraryIds).toBeUndefined();
  });

  test('Shift selects a range, Ctrl toggles, and the selection drives the active library', () => {
    const ui = () => useUIStore.getState();
    ui().clickLibrary('l1', 'replace', order);
    expect(ui().activeLibraryId).toBe('l1');
    ui().clickLibrary('l3', 'range', order);
    expect(ui().selectedLibraryIds).toEqual(['l1', 'l2', 'l3']);
    expect(ui().activeLibraryId).toBeNull();
    ui().clickLibrary('l2', 'toggle', order);
    expect(ui().selectedLibraryIds).toEqual(['l1', 'l3']);
    ui().clickLibrary('l4', 'addRange', order);
    expect(ui().selectedLibraryIds).toEqual(['l1', 'l2', 'l3', 'l4']);
  });
});
