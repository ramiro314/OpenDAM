import { describe, expect, test } from 'bun:test';
import { clickList, clickMode, navTarget, pageRows, rangeOf, revealScrollTop } from './selection';

const keys = (ctrl = false, shift = false, meta = false) => ({
  ctrlKey: ctrl,
  shiftKey: shift,
  metaKey: meta,
});

describe('clickMode', () => {
  test('reads the modifiers as file managers do', () => {
    expect(clickMode(keys())).toBe('replace');
    expect(clickMode(keys(true))).toBe('toggle');
    expect(clickMode(keys(false, false, true))).toBe('toggle');
    expect(clickMode(keys(false, true))).toBe('range');
    expect(clickMode(keys(true, true))).toBe('addRange');
  });
});

describe('rangeOf', () => {
  const order = ['a', 'b', 'c', 'd', 'e'];
  test('runs either way, both ends included, in list order', () => {
    expect(rangeOf(order, 'b', 'd')).toEqual(['b', 'c', 'd']);
    expect(rangeOf(order, 'd', 'b')).toEqual(['b', 'c', 'd']);
    expect(rangeOf(order, 'c', 'c')).toEqual(['c']);
  });
  test('is empty when an end is not in the list', () => {
    expect(rangeOf(order, 'x', 'b')).toEqual([]);
  });
});

describe('clickList', () => {
  const order = ['a', 'b', 'c', 'd', 'e'];

  test('a plain click selects one item and anchors there', () => {
    expect(clickList(order, ['a', 'c'], 'a', 'd', 'replace')).toEqual({
      selected: ['d'],
      anchor: 'd',
    });
  });

  test('a plain click on the only selected item clears the selection', () => {
    expect(clickList(order, ['b'], 'b', 'b', 'replace')).toEqual({ selected: [], anchor: 'b' });
  });

  test('Ctrl toggles one item and moves the anchor', () => {
    expect(clickList(order, ['a'], 'a', 'c', 'toggle')).toEqual({
      selected: ['a', 'c'],
      anchor: 'c',
    });
    expect(clickList(order, ['a', 'c'], 'c', 'a', 'toggle')).toEqual({
      selected: ['c'],
      anchor: 'a',
    });
  });

  test('Shift replaces the selection with the range and keeps the anchor', () => {
    expect(clickList(order, ['a', 'e'], 'b', 'd', 'range')).toEqual({
      selected: ['b', 'c', 'd'],
      anchor: 'b',
    });
    expect(clickList(order, ['d'], 'd', 'b', 'range')).toEqual({
      selected: ['b', 'c', 'd'],
      anchor: 'd',
    });
  });

  test('Ctrl+Shift adds the range to the selection', () => {
    expect(clickList(order, ['a'], 'c', 'e', 'addRange')).toEqual({
      selected: ['a', 'c', 'd', 'e'],
      anchor: 'c',
    });
  });

  test('Shift with no anchor, or one no longer listed, acts as a plain or Ctrl click', () => {
    expect(clickList(order, ['a'], null, 'c', 'range')).toEqual({ selected: ['c'], anchor: 'c' });
    expect(clickList(order, ['a'], 'gone', 'c', 'addRange')).toEqual({
      selected: ['a', 'c'],
      anchor: 'c',
    });
  });
});

describe('navTarget', () => {
  // 10 results, 4 to a row: rows [0-3], [4-7], [8-9]
  const go = (key: Parameters<typeof navTarget>[0], from: number, page = 1) =>
    navTarget(key, from, 10, 4, page);

  test('Left and Right step one item, stopping at the ends', () => {
    expect(go('ArrowRight', 3)).toBe(4);
    expect(go('ArrowRight', 9)).toBe(9);
    expect(go('ArrowLeft', 4)).toBe(3);
    expect(go('ArrowLeft', 0)).toBe(0);
  });

  test('Up and Down keep the column and stop at the first and last rows', () => {
    expect(go('ArrowDown', 1)).toBe(5);
    expect(go('ArrowUp', 5)).toBe(1);
    expect(go('ArrowUp', 2)).toBe(2);
    expect(go('ArrowDown', 9)).toBe(9);
  });

  test('Down from above a short last row goes to its last item', () => {
    expect(go('ArrowDown', 7)).toBe(9);
  });

  test('Home and End go to the first and last items', () => {
    expect(go('Home', 6)).toBe(0);
    expect(go('End', 2)).toBe(9);
  });

  test('Page Up and Page Down move a page of rows in the column, stopping at the ends', () => {
    expect(go('PageDown', 1)).toBe(5);
    expect(go('PageDown', 1, 2)).toBe(9);
    expect(go('PageDown', 6, 5)).toBe(9);
    expect(go('PageUp', 9)).toBe(5);
    expect(go('PageUp', 6, 5)).toBe(2);
  });

  test('a list moves by rows of one', () => {
    expect(navTarget('ArrowDown', 3, 10, 1, 4)).toBe(4);
    expect(navTarget('PageDown', 3, 10, 1, 4)).toBe(7);
    expect(navTarget('PageUp', 3, 10, 1, 4)).toBe(0);
  });
});

describe('pageRows', () => {
  test('is the whole rows showing less one, at least one', () => {
    expect(pageRows(1000, 100)).toBe(9);
    expect(pageRows(350, 100)).toBe(2);
    expect(pageRows(150, 100)).toBe(1);
  });
});

describe('revealScrollTop', () => {
  // Rows 100 px tall on a 110 px pitch, 16 px down, in a 300 px viewport
  const reveal = (index: number, scrollTop: number) =>
    revealScrollTop(index, 4, 110, 100, scrollTop, 300, 16);

  test('leaves a row that shows whole where it is', () => {
    expect(reveal(5, 0)).toBe(0);
  });

  test('scrolls up to a row above the viewport, to the very top for row 0', () => {
    expect(reveal(8, 400)).toBe(236);
    expect(reveal(1, 400)).toBe(0);
  });

  test('scrolls down until a row below the viewport shows its bottom', () => {
    // Row 3 spans 346..446
    expect(reveal(12, 0)).toBe(146);
  });
});
