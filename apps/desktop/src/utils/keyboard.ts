/** Controls that handle their own keys and clicks, such as a card's favorite button. */
const CONTROLS = 'a[href], button, input, select, textarea, [contenteditable]';

/** True when `target` is a control or inside one, so a shortcut leaves its keys alone. */
export function isInControl(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest(CONTROLS) !== null;
}

/** The parts of `document` the shortcut checks read, so tests can hand in their own. */
export type ShortcutDocument = Pick<Document, 'activeElement' | 'querySelector' | 'getElementById'>;

/** Input types that take no typed text, so a focused one leaves key shortcuts working. */
const NOT_TEXT_INPUTS = new Set([
  'button',
  'checkbox',
  'color',
  'file',
  'image',
  'radio',
  'range',
  'reset',
  'submit',
]);

/**
 * True while a text field has focus, so key shortcuts leave its keys alone. A checkbox, radio,
 * button or slider isn't one: a just-clicked Libraries checkbox keeps focus, and Ctrl+A and
 * Escape still work.
 */
export function isEditingText(doc: Pick<Document, 'activeElement'> = document): boolean {
  const active = doc.activeElement;
  if (!active) return false;
  const tag = active.tagName.toLowerCase();
  if (tag === 'input') return !NOT_TEXT_INPUTS.has((active as HTMLInputElement).type);
  return tag === 'textarea' || (active as HTMLElement).isContentEditable;
}

/** What a modal dialog, QuickLook and a context menu carry. */
export const DIALOG_SELECTOR = '[aria-modal="true"], [role="menu"]';

/**
 * True while a modal dialog, QuickLook or a context menu is open, so app-wide shortcuts such as
 * Ctrl+A and Escape leave their keys to it.
 */
export function isDialogOpen(doc: Pick<Document, 'querySelector'> = document): boolean {
  return doc.querySelector(DIALOG_SELECTOR) !== null;
}

/**
 * True when a key may act on the asset selection (F, Delete, Ctrl+C, F2, Escape): no text field
 * has focus, which keeps its own keys, and no dialog or menu is open over the selection, whose
 * keys are its own even while one of its checkboxes or buttons has focus.
 */
export function actsOnSelection(doc: ShortcutDocument = document): boolean {
  return !isEditingText(doc) && !isDialogOpen(doc);
}

type ShortcutKey = Pick<KeyboardEvent, 'key' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'>;

/**
 * True when `e` is Ctrl+A (Cmd+A) for the asset results: they show (`#asset-scroll`), no dialog
 * or menu is open, and no text field has focus, which keeps its own Ctrl+A.
 */
export function isSelectAllShortcut(e: ShortcutKey, doc: ShortcutDocument = document): boolean {
  return (
    (e.ctrlKey || e.metaKey) &&
    !e.shiftKey &&
    !e.altKey &&
    e.key.toLowerCase() === 'a' &&
    !isEditingText(doc) &&
    !isDialogOpen(doc) &&
    doc.getElementById('asset-scroll') !== null
  );
}

/** True when `e` is an Escape that clears the selection: no dialog, menu or text field takes it. */
export function isClearSelectionShortcut(
  e: ShortcutKey,
  doc: ShortcutDocument = document
): boolean {
  return e.key === 'Escape' && actsOnSelection(doc);
}
