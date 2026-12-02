import { describe, expect, test } from 'bun:test';
import {
  formatGroupBadge,
  formatItemsAndFiles,
  formatSize,
  formatTrashAction,
  formatSelectedCount,
  formatVisibleRange,
  itemFileCount,
  loadedFileCount,
} from './format';

describe('formatSize', () => {
  test('shows bytes below 1 KB', () => {
    expect(formatSize(0)).toBe('0B');
    expect(formatSize(1023)).toBe('1023B');
  });

  test('switches unit at each power of 1024', () => {
    expect(formatSize(1024)).toBe('1.0KB');
    expect(formatSize(1024 * 1024)).toBe('1.0MB');
    expect(formatSize(1024 * 1024 * 1024)).toBe('1.00GB');
  });

  test('rounds to one decimal for KB and MB, two for GB', () => {
    expect(formatSize(1536)).toBe('1.5KB');
    expect(formatSize(2.25 * 1024 * 1024)).toBe('2.3MB');
    expect(formatSize(3.456 * 1024 * 1024 * 1024)).toBe('3.46GB');
  });
});

describe('formatSelectedCount', () => {
  test('counts the selection, and says nothing with none', () => {
    expect(formatSelectedCount(0)).toBe('');
    expect(formatSelectedCount(1)).toBe('1 selected');
    expect(formatSelectedCount(12_345)).toBe('12,345 selected');
  });
});

describe('formatVisibleRange', () => {
  test('shows the visible range of every result, 1-based', () => {
    expect(formatVisibleRange({ first: 41_200, last: 41_235 }, 82_292)).toBe(
      '41,201-41,236 of 82,292 items'
    );
    expect(formatVisibleRange({ first: 0, last: 0 }, 1)).toBe('1-1 of 1 item');
  });

  test('shows only the total when no row is visible', () => {
    expect(formatVisibleRange(null, 0)).toBe('0 items');
  });
});

describe('formatItemsAndFiles', () => {
  test('shows the items, then the files they stand for', () => {
    expect(formatItemsAndFiles(82_292, 83_095)).toBe('82,292 items (83,095 files)');
    expect(formatItemsAndFiles(1, 1)).toBe('1 item (1 file)');
    expect(formatItemsAndFiles(0, 3)).toBe('0 items (3 files)');
  });
});

describe('formatGroupBadge', () => {
  test("names a model group's main format and counts the other files", () => {
    expect(formatGroupBadge({ kind: '3d_model', groupFormats: ['glb', 'fbx', 'obj'] })).toEqual({
      label: 'GLB +2',
      title: '3 files: GLB, FBX, OBJ',
    });
  });

  test("counts a 2D stack's files, listing a format the copies share once", () => {
    expect(formatGroupBadge({ kind: 'texture', groupFormats: ['png', 'png', 'svg'] })).toEqual({
      label: 'x3',
      title: '3 files: PNG, SVG',
    });
    expect(formatGroupBadge({ kind: 'image', groupFormats: ['svg', 'svg'] })).toEqual({
      label: 'x2',
      title: '2 files: SVG',
    });
  });

  test('gives a file on its own no badge', () => {
    expect(formatGroupBadge({ kind: '3d_model', groupFormats: undefined })).toBeNull();
    expect(formatGroupBadge({ kind: 'texture', groupFormats: ['png'] })).toBeNull();
  });
});

describe('loadedFileCount', () => {
  const loaded: Record<string, { groupFormats?: string[]; bundledPreview?: string }> = {
    a: {},
    b: { groupFormats: ['glb', 'fbx'], bundledPreview: '/kit/Previews/b.png' },
  };
  test('sums the loaded items files', () => {
    expect(loadedFileCount(['a', 'b'], (id) => loaded[id])).toBe(4);
    expect(loadedFileCount([], (id) => loaded[id])).toBe(0);
  });
  test('is null when any item is not loaded, for the backend to count', () => {
    expect(loadedFileCount(['a', 'unloaded'], (id) => loaded[id])).toBeNull();
  });
});

describe('itemFileCount', () => {
  test('counts a file on its own as one', () => {
    expect(itemFileCount({})).toBe(1);
  });

  test("counts a group's members and its bundled preview", () => {
    expect(
      itemFileCount({ groupFormats: ['glb', 'fbx', 'obj'], bundledPreview: '/kit/Previews/a.png' })
    ).toBe(4);
    expect(itemFileCount({ groupFormats: ['glb', 'fbx'] })).toBe(2);
    expect(itemFileCount({ bundledPreview: '/kit/Previews/a.png' })).toBe(2);
  });

  test('counts a render too small to fit a card too', () => {
    expect(
      itemFileCount({ groupFormats: ['glb', 'fbx', 'obj'], fallbackRender: '/kit/Previews/a.png' })
    ).toBe(4);
    expect(itemFileCount({ fallbackRender: '/kit/Previews/a.png' })).toBe(2);
  });
});

describe('formatTrashAction', () => {
  test('says how many files go to the trash', () => {
    expect(formatTrashAction(1)).toBe('Move 1 file to the trash');
    expect(formatTrashAction(4)).toBe('Move 4 files to the trash');
    expect(formatTrashAction(1200)).toBe('Move 1,200 files to the trash');
  });
});
