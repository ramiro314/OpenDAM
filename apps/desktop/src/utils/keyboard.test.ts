import { describe, expect, test } from 'bun:test';
import {
  actsOnSelection,
  isClearSelectionShortcut,
  isSelectAllShortcut,
  type ShortcutDocument,
} from './keyboard';

/**
 * A document holding elements with `attributes` (and `#asset-scroll` when `results`), with focus
 * on a `focused` tag. Its `querySelector` matches lists of `[name="value"]` selectors, which is
 * all the shortcut checks use.
 */
function page({
  results = true,
  focused = 'div',
  type = 'text',
  editable = false,
  elements = [] as Record<string, string>[],
} = {}): ShortcutDocument {
  const matches = (selector: string) =>
    selector.split(',').some((one) => {
      const m = one.trim().match(/^\[([\w-]+)="([^"]*)"\]$/);
      if (!m) throw new Error(`unsupported selector ${one}`);
      return elements.some((attrs) => attrs[m[1]] === m[2]);
    });
  return {
    activeElement: {
      tagName: focused.toUpperCase(),
      type,
      isContentEditable: editable,
    } as unknown as Element,
    querySelector: ((selector: string) => (matches(selector) ? ({} as Element) : null)) as never,
    getElementById: ((id: string) => (id === 'asset-scroll' && results ? {} : null)) as never,
  };
}

const ctrlA = { key: 'a', ctrlKey: true, metaKey: false, shiftKey: false, altKey: false };
const escape = { key: 'Escape', ctrlKey: false, metaKey: false, shiftKey: false, altKey: false };

describe('Ctrl+A selects all', () => {
  test('while the results show and nothing else takes the keys', () => {
    expect(isSelectAllShortcut(ctrlA, page())).toBe(true);
    expect(isSelectAllShortcut({ ...ctrlA, key: 'A' }, page())).toBe(true);
    expect(isSelectAllShortcut({ ...ctrlA, ctrlKey: false, metaKey: true }, page())).toBe(true);
  });

  test('not while a text field has focus, which keeps its own Ctrl+A', () => {
    expect(isSelectAllShortcut(ctrlA, page({ focused: 'input' }))).toBe(false);
    expect(isSelectAllShortcut(ctrlA, page({ focused: 'textarea' }))).toBe(false);
    expect(isSelectAllShortcut(ctrlA, page({ editable: true }))).toBe(false);
    expect(isSelectAllShortcut(ctrlA, page({ focused: 'input', type: 'search' }))).toBe(false);
  });

  test('while a checkbox, radio or button has focus, which takes no text', () => {
    for (const type of ['checkbox', 'radio', 'button', 'range']) {
      expect(isSelectAllShortcut(ctrlA, page({ focused: 'input', type }))).toBe(true);
    }
  });

  test('not while a modal dialog, QuickLook or a context menu is open', () => {
    expect(isSelectAllShortcut(ctrlA, page({ elements: [{ 'aria-modal': 'true' }] }))).toBe(false);
    expect(isSelectAllShortcut(ctrlA, page({ elements: [{ role: 'menu' }] }))).toBe(false);
    // A dialog that isn't modal, or a menu item alone, doesn't count
    expect(isSelectAllShortcut(ctrlA, page({ elements: [{ 'aria-modal': 'false' }] }))).toBe(true);
    expect(isSelectAllShortcut(ctrlA, page({ elements: [{ role: 'menuitem' }] }))).toBe(true);
  });

  test('not when no asset results show', () => {
    expect(isSelectAllShortcut(ctrlA, page({ results: false }))).toBe(false);
  });

  test('not for A without Ctrl, or with Shift or Alt', () => {
    expect(isSelectAllShortcut({ ...ctrlA, ctrlKey: false }, page())).toBe(false);
    expect(isSelectAllShortcut({ ...ctrlA, shiftKey: true }, page())).toBe(false);
    expect(isSelectAllShortcut({ ...ctrlA, altKey: true }, page())).toBe(false);
    expect(isSelectAllShortcut({ ...ctrlA, key: 'c' }, page())).toBe(false);
  });
});

describe('Escape clears the selection', () => {
  test('when nothing else takes it, results showing or not', () => {
    expect(isClearSelectionShortcut(escape, page())).toBe(true);
    expect(isClearSelectionShortcut(escape, page({ results: false }))).toBe(true);
  });

  test('while a checkbox has focus, such as a just-clicked Libraries checkbox', () => {
    expect(isClearSelectionShortcut(escape, page({ focused: 'input', type: 'checkbox' }))).toBe(
      true
    );
  });

  test('not while a text field has focus', () => {
    expect(isClearSelectionShortcut(escape, page({ focused: 'input' }))).toBe(false);
    expect(isClearSelectionShortcut(escape, page({ editable: true }))).toBe(false);
  });

  test('not while a modal dialog, QuickLook or a context menu is open', () => {
    expect(isClearSelectionShortcut(escape, page({ elements: [{ 'aria-modal': 'true' }] }))).toBe(
      false
    );
    expect(isClearSelectionShortcut(escape, page({ elements: [{ role: 'menu' }] }))).toBe(false);
  });

  test('not for another key', () => {
    expect(isClearSelectionShortcut({ ...escape, key: 'Enter' }, page())).toBe(false);
  });
});

describe('keys that act on the selection (F, Delete, Ctrl+C, F2)', () => {
  test('act when nothing else takes the keys, a focused checkbox included', () => {
    expect(actsOnSelection(page())).toBe(true);
    expect(actsOnSelection(page({ focused: 'input', type: 'checkbox' }))).toBe(true);
  });

  test('not while a text field has focus', () => {
    expect(actsOnSelection(page({ focused: 'input' }))).toBe(false);
    expect(actsOnSelection(page({ focused: 'textarea' }))).toBe(false);
  });

  test('not while a dialog or menu is open, even with one of its checkboxes focused', () => {
    const modal = [{ 'aria-modal': 'true' }];
    expect(actsOnSelection(page({ elements: modal }))).toBe(false);
    expect(actsOnSelection(page({ focused: 'input', type: 'checkbox', elements: modal }))).toBe(
      false
    );
    expect(actsOnSelection(page({ elements: [{ role: 'menu' }] }))).toBe(false);
  });
});
