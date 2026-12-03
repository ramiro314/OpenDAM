import { afterEach, beforeEach, describe, expect, spyOn, test } from 'bun:test';
import { api } from '../api';
import { lookupAsset, useAssetStore, useCollectionStore } from '.';
import { emptyCache } from './pageCache';
import { setSelectionTag, toggleFavorites, updateSelection } from './selection';
import { summaryOf, useSelectionPanelStore, type Membership } from './selectionPanel';
import type { Asset, SelectionSummary } from '../types';

const real = {
  searchAssets: api.searchAssets,
  setAssetsTag: api.setAssetsTag,
  updateAssets: api.updateAssets,
  toggleFavorite: api.toggleFavorite,
  addToCollection: api.addToCollection,
  removeFromCollection: api.removeFromCollection,
  listCollections: api.listCollections,
  selectionSummary: api.selectionSummary,
  updateAsset: api.updateAsset,
};

const asset = (id: string, tags: string[]) =>
  ({
    id,
    fileName: `${id}.png`,
    filePath: `/lib/${id}.png`,
    tags,
    rating: 0,
    colorLabel: 'none',
    isFavorite: false,
  }) as unknown as Asset;

/** Every write the stubbed api received, by command */
let calls: { command: string; args: unknown[] }[];
const callsOf = (command: string) => calls.filter((c) => c.command === command);
const writes = () => calls.filter((c) => c.command !== 'selectionSummary');

/** What `selection_summary` answers for a selection, set by each test */
let serve: (ids: string[]) => Promise<SelectionSummary>;
const summary = (count: number, fields: Partial<SelectionSummary> = {}): SelectionSummary => ({
  count,
  favorites: 0,
  rating: 0,
  colorLabel: 'none',
  tags: {},
  collections: {},
  ...fields,
});

beforeEach(async () => {
  calls = [];
  const cached = [asset('a0', ['rock']), asset('a1', []), asset('a2', ['rock'])];
  api.searchAssets = async (payload) => ({
    assets: cached,
    page: payload.page,
    pageSize: payload.pageSize,
    total: cached.length,
  });
  const record =
    (command: string) =>
    async (...args: unknown[]) => {
      calls.push({ command, args });
    };
  api.setAssetsTag = record('setAssetsTag');
  api.updateAssets = record('updateAssets');
  api.addToCollection = record('addToCollection');
  api.removeFromCollection = record('removeFromCollection');
  api.toggleFavorite = async (...args) => {
    calls.push({ command: 'toggleFavorite', args });
    return true;
  };
  api.listCollections = async () => [];
  serve = async (ids) => summary(ids.length);
  api.selectionSummary = async (ids) => {
    calls.push({ command: 'selectionSummary', args: [ids] });
    return serve(ids);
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
  await useAssetStore.getState().search();
  useSelectionPanelStore.setState({
    summary: null,
    summaryFor: null,
    shown: null,
    pending: null,
    busy: false,
    error: null,
  });
});

afterEach(() => {
  Object.assign(api, real);
  useCollectionStore.setState({ collections: [] });
});

const cached = (id: string) => lookupAsset(useAssetStore.getState(), id);
const panel = () => useSelectionPanelStore.getState();

describe('the selection helpers patch only the cached assets they wrote', () => {
  test('a tag added once to each, then removed from each', async () => {
    await setSelectionTag(['a0', 'a1'], 'rock', true);
    expect(callsOf('setAssetsTag')).toEqual([
      { command: 'setAssetsTag', args: [['a0', 'a1'], 'rock', true] },
    ]);
    expect(cached('a0')?.tags).toEqual(['rock']);
    expect(cached('a1')?.tags).toEqual(['rock']);

    await setSelectionTag(['a0', 'a1'], 'rock', false);
    expect(cached('a0')?.tags).toEqual([]);
    expect(cached('a1')?.tags).toEqual([]);
    expect(cached('a2')?.tags).toEqual(['rock']);
  });

  test('a patch sets its fields on each and leaves the rest', async () => {
    await updateSelection(['a0', 'a1'], { rating: 4, colorLabel: 'red' });
    expect(callsOf('updateAssets')).toEqual([
      { command: 'updateAssets', args: [['a0', 'a1'], { rating: 4, colorLabel: 'red' }] },
    ]);
    for (const id of ['a0', 'a1']) {
      expect(cached(id)).toMatchObject({ rating: 4, colorLabel: 'red', isFavorite: false });
    }
    expect(cached('a2')).toMatchObject({ rating: 0, colorLabel: 'none' });
  });
});

const rock: Membership = { kind: 'tag', id: 'rock', name: 'Rock' };
const props: Membership = { kind: 'collection', id: 'props', name: 'Props' };
const many = (n: number) => Array.from({ length: n }, (_, i) => `a${i}`);

/** Loads `ids` with Rock on `carrying` of them, and Props on as many */
async function loaded(ids: string[], carrying: number, fields: Partial<SelectionSummary> = {}) {
  serve = async () =>
    summary(ids.length, { tags: { rock: carrying }, collections: { props: carrying }, ...fields });
  await panel().load(ids);
  calls = [];
}

describe('the selection panel', () => {
  test('waits for Remove before removing a tag from more than 50 assets', async () => {
    const ids = many(51);
    await loaded(ids, 51);
    await panel().click(ids, rock);
    expect(writes()).toEqual([]);
    expect(panel().pending).toEqual({ ...rock, ids });

    await panel().confirm();
    expect(writes()).toEqual([{ command: 'setAssetsTag', args: [ids, 'rock', false] }]);
    expect(panel().pending).toBeNull();
    expect(callsOf('selectionSummary')).toEqual([{ command: 'selectionSummary', args: [ids] }]);
    expect(panel().busy).toBe(false);
  });

  test('a cancelled removal writes nothing', async () => {
    const ids = many(51);
    await loaded(ids, 51);
    await panel().click(ids, rock);
    panel().cancel();
    await panel().confirm();
    expect(writes()).toEqual([]);
  });

  test('removes from 50 assets at once, and adds to a partial or missing tag at once', async () => {
    const fifty = many(50);
    await loaded(fifty, 50);
    await panel().click(fifty, rock);
    expect(panel().pending).toBeNull();
    expect(writes()).toEqual([{ command: 'setAssetsTag', args: [fifty, 'rock', false] }]);

    for (const carrying of [3, 0]) {
      const ids = many(500);
      await loaded(ids, carrying);
      await panel().click(ids, rock);
      expect(writes()).toEqual([{ command: 'setAssetsTag', args: [ids, 'rock', true] }]);
    }
  });

  test('waits for Remove before removing a collection from more than 50 assets', async () => {
    const five = many(5);
    await loaded(five, 0);
    await panel().click(five, props);
    expect(writes()).toEqual([{ command: 'addToCollection', args: ['props', five] }]);

    const ids = many(60);
    await loaded(ids, 60);
    await panel().click(ids, props);
    expect(writes()).toEqual([]);
    await panel().confirm();
    expect(writes()).toEqual([{ command: 'removeFromCollection', args: ['props', ids] }]);
  });

  test('edits nothing by an earlier selection while the new one loads', async () => {
    const six = many(6);
    await loaded(six, 6, { rating: 4, favorites: 6 });
    // The selection grows to 5000; its summary hasn't arrived
    const big = many(5000);
    let answer!: (s: SelectionSummary) => void;
    serve = () => new Promise((resolve) => (answer = resolve));
    const loading = panel().load(big);
    expect(summaryOf(panel(), big)).toBeNull();

    await panel().click(big, rock);
    await panel().rate(big, 4);
    await panel().label(big, 'red');
    await panel().favorite(big);
    expect(writes()).toEqual([]);
    expect(panel().pending).toBeNull();

    // Once it arrives, Rock on all 5000 asks first
    answer(summary(5000, { tags: { rock: 5000 } }));
    await loading;
    await panel().click(big, rock);
    expect(writes()).toEqual([]);
    expect(panel().pending?.ids).toBe(big);
  });

  test('an edit that ends after the selection changed reads the new selection', async () => {
    const six = many(6);
    await loaded(six, 6);
    let finish!: () => void;
    api.setAssetsTag = () => new Promise((resolve) => (finish = resolve));
    const removing = panel().click(six, rock);
    // The selection grows while the removal runs
    const big = many(70);
    serve = async (ids) => summary(ids.length, { tags: { rock: 0 } });
    await panel().load(big);
    finish();
    await removing;
    expect(panel().summaryFor).toBe(big);
    expect(summaryOf(panel(), big)?.count).toBe(70);
    expect(panel().busy).toBe(false);
  });

  test('a late answer for an earlier selection is dropped', async () => {
    const six = many(6);
    let answer!: (s: SelectionSummary) => void;
    serve = () => new Promise((resolve) => (answer = resolve));
    const first = panel().load(six);
    serve = async (ids) => summary(ids.length);
    const big = many(5000);
    await panel().load(big);
    answer(summary(6));
    await first;
    expect(panel().summaryFor).toBe(big);
    expect(panel().summary?.count).toBe(5000);
  });

  test('a rating or label click sets it on all, and clears the one all share', async () => {
    const ids = many(4);
    await loaded(ids, 0, { rating: 4, colorLabel: 'red' });
    await panel().rate(ids, 4);
    await panel().rate(ids, 3);
    await panel().label(ids, 'red');
    await panel().label(ids, 'blue');
    await panel().label(ids, 'none');
    expect(writes().map((c) => c.args[1])).toEqual([
      { rating: 0 },
      { rating: 3 },
      { colorLabel: 'none' },
      { colorLabel: 'blue' },
      { colorLabel: 'none' },
    ]);
  });

  test('Favorite goes through toggle_favorite', async () => {
    const ids = many(4);
    await loaded(ids, 0, { favorites: 1 });
    await panel().favorite(ids);
    expect(writes()).toEqual([{ command: 'toggleFavorite', args: [ids] }]);
  });

  test('a favorite toggled outside the panel reads the summary again', async () => {
    const ids = many(10);
    await loaded(ids, 0, { favorites: 3 });
    // F on the selection favorites all 10; the panel must not keep reading 3 of 10
    serve = async () => summary(10, { favorites: 10 });
    await toggleFavorites(ids);
    await Bun.sleep(0);
    expect(callsOf('selectionSummary')).toEqual([{ command: 'selectionSummary', args: [ids] }]);
    expect(summaryOf(panel(), ids)?.favorites).toBe(10);
  });

  test("a card's heart reads the summary again, and nothing does once the panel closed", async () => {
    const ids = many(10);
    await loaded(ids, 0);
    api.updateAsset = async (id) => ({ ...asset(id, []), isFavorite: true });
    await useAssetStore.getState().patchAsset('a0', { isFavorite: true });
    await Bun.sleep(0);
    expect(callsOf('selectionSummary')).toHaveLength(1);

    panel().close();
    await useAssetStore.getState().patchAsset('a0', { isFavorite: false });
    await toggleFavorites(ids);
    await Bun.sleep(0);
    expect(callsOf('selectionSummary')).toHaveLength(1);
  });

  test('a failed edit says so, and still reads the summary again', async () => {
    const ids = many(3);
    await loaded(ids, 0);
    api.setAssetsTag = async () => {
      throw new Error('disk full');
    };
    const logged = spyOn(console, 'error').mockImplementation(() => {});
    await panel().click(ids, rock);
    logged.mockRestore();
    expect(panel().error).toBe('Could not add the tag Rock: Error: disk full');
    expect(panel().busy).toBe(false);
    expect(callsOf('selectionSummary')).toHaveLength(1);
  });
});
