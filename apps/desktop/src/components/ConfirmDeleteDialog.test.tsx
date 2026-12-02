import { describe, expect, test } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { ConfirmDeleteDialog } from './ConfirmDeleteDialog';

const text = (html: string) => html.replace(/<[^>]+>/g, '');
const dialog = (props: { fileCount?: number | null; counting?: boolean }) =>
  renderToStaticMarkup(
    <ConfirmDeleteDialog
      isOpen
      itemType="assets"
      itemName="660 items"
      onConfirm={() => {}}
      onCancel={() => {}}
      {...props}
    />
  );
const confirmButton = (html: string) =>
  html.match(/<button[^>]*type="submit"[^>]*>(.*?)<\/button>/);

describe('the delete dialog for a selection', () => {
  test('names the files it moves once they are counted', () => {
    const html = dialog({ fileCount: 1320 });
    expect(text(html)).toContain('This will move all 1320 files');
    expect(confirmButton(html)?.[1]).toBe('Move 1,320 files to the trash');
    expect(confirmButton(html)?.[0]).not.toContain('disabled');
  });

  test('waits for the count before it can confirm', () => {
    const html = dialog({ fileCount: null, counting: true });
    expect(confirmButton(html)?.[1]).toBe('Counting files…');
    expect(confirmButton(html)?.[0]).toContain('disabled');
    expect(text(html)).not.toMatch(/\d+ files/);
  });

  test('speaks of the selected items when the count is unknown', () => {
    const html = dialog({ fileCount: null });
    expect(text(html)).toContain('This will move every file of the selected items');
    expect(confirmButton(html)?.[1]).toBe('Move to the trash');
    expect(confirmButton(html)?.[0]).not.toContain('disabled');
  });
});
