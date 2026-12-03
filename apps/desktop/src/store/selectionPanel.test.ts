import { afterEach, beforeEach, describe, expect, spyOn, test } from 'bun:test';
import { api } from '../api';
import { lookupAsset, useAssetStore, useCollectionStore } from '.';
import { emptyCache } from './pageCache';
import { setSelectionTag, updateSelection } from './selection';
import { useSelectionPanelStore, type Membership } from './selectionPanel';
import type { Asset } from '../types';

const real = {
  searchAssets: api.searchAssets,
  setAssetsTag: api.setAssetsTag,
  updateAssets: api.updateAssets,
  addToCollection: api.addToCollection,
  removeFromCollection: api.removeFromCollection,
  listCollections: api.listCollections,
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

/** Every call the stubbed api received, by command */
let calls: { command: string; args: unknown[] }[];
const callsOf = (command: string) => calls.filter((c) => c.command === command);

beforeEach(async () => {
  calls = [];
  const cached = [asset('a0', ['rock']), asset('a1', []), asset('a2', ['rock'])];
  api.searchAssets = async (payload) => ({
    assets: cached,
    page: payload.page,
    pageSize: payload.pageSize,
    total: cached.length,
  });
  api.setAssetsTag = async (...args) => {
    calls.push({ command: 'setAssetsTag', args });
  };
  api.updateAssets = async (...args) => {
    calls.push({ command: 'updateAssets', args });
  };
  api.addToCollection = async (...args) => {
    calls.push({ command: 'addToCollection', args });
  };
  api.removeFromCollection = async (...args) => {
    calls.push({ command: 'removeFromCollection', args });
  };
  api.listCollections = async () => [];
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
  useSelectionPanelStore.setState({ pending: null, busy: false, error: null, revision: 0 });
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
const many = (n: number) => Array.from({ length: n }, (_, i) => `a${i}`);

describe('the selection panel', () => {
  test('waits for Remove before removing a tag from more than 50 assets', async () => {
    const ids = many(51);
    await panel().click(ids, rock, 'all', 51);
    expect(callsOf('setAssetsTag')).toEqual([]);
    expect(panel().pending).toEqual({ ...rock, ids });
    expect(panel().revision).toBe(0);

    await panel().confirm();
    expect(callsOf('setAssetsTag')).toEqual([
      { command: 'setAssetsTag', args: [ids, 'rock', false] },
    ]);
    expect(panel().pending).toBeNull();
    expect(panel().revision).toBe(1);
  });

  test('a cancelled removal writes nothing', async () => {
    await panel().click(many(51), rock, 'all', 51);
    panel().cancel();
    await panel().confirm();
    expect(panel().pending).toBeNull();
    expect(callsOf('setAssetsTag')).toEqual([]);
  });

  test('removes from 50 assets at once, and adds to any number at once', async () => {
    await panel().click(many(50), rock, 'all', 50);
    expect(panel().pending).toBeNull();
    expect(callsOf('setAssetsTag')).toEqual([
      { command: 'setAssetsTag', args: [many(50), 'rock', false] },
    ]);

    await panel().click(many(500), rock, 'some', 500);
    await panel().click(many(500), rock, 'none', 500);
    expect(panel().pending).toBeNull();
    expect(callsOf('setAssetsTag').map((c) => c.args[2])).toEqual([false, true, true]);
    expect(panel().revision).toBe(3);
  });

  test('waits for Remove before removing a collection from more than 50 assets', async () => {
    const props: Membership = { kind: 'collection', id: 'props', name: 'Props' };
    await panel().click(many(5), props, 'none', 5);
    expect(callsOf('addToCollection')).toEqual([
      { command: 'addToCollection', args: ['props', many(5)] },
    ]);

    await panel().click(many(60), props, 'all', 60);
    expect(callsOf('removeFromCollection')).toEqual([]);
    await panel().confirm();
    expect(callsOf('removeFromCollection')).toEqual([
      { command: 'removeFromCollection', args: ['props', many(60)] },
    ]);
  });

  test('a failed edit says so, and still asks for a new summary', async () => {
    api.setAssetsTag = async () => {
      throw new Error('disk full');
    };
    const logged = spyOn(console, 'error').mockImplementation(() => {});
    await panel().click(many(3), rock, 'none', 3);
    logged.mockRestore();
    expect(panel().error).toBe('Could not add the tag Rock: Error: disk full');
    expect(panel().busy).toBe(false);
    expect(panel().revision).toBe(1);
  });
});
