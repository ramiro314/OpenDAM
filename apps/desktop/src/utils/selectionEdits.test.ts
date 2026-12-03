import { describe, expect, it } from 'bun:test';
import {
  favoriteClick,
  favoriteLabel,
  labelClick,
  membershipClick,
  needsConfirm,
  ratingClick,
  share,
  showsSelectionPanel,
} from './selectionEdits';

describe('selection panel rules', () => {
  it('replaces the panel for two or more selected assets, outside the Packs view', () => {
    expect(showsSelectionPanel(0, 'assets')).toBe(false);
    expect(showsSelectionPanel(1, 'assets')).toBe(false);
    expect(showsSelectionPanel(2, 'assets')).toBe(true);
    expect(showsSelectionPanel(2, 'packs')).toBe(false);
  });

  it('reads a count as all, some or none of the selection', () => {
    expect(share(undefined, 10)).toBe('none');
    expect(share(0, 10)).toBe('none');
    expect(share(3, 10)).toBe('some');
    expect(share(10, 10)).toBe('all');
  });

  it('adds a partial or missing tag to the rest, and removes one every asset carries', () => {
    expect(membershipClick('none')).toBe('add');
    expect(membershipClick('some')).toBe('add');
    expect(membershipClick('all')).toBe('remove');
  });

  it('asks first only to remove from more than 50 assets', () => {
    expect(needsConfirm('remove', 50)).toBe(false);
    expect(needsConfirm('remove', 51)).toBe(true);
    expect(needsConfirm('add', 5000)).toBe(false);
  });

  it('sets a rating on all, and clears it when all already share it', () => {
    expect(ratingClick(null, 3)).toBe(3);
    expect(ratingClick(2, 3)).toBe(3);
    expect(ratingClick(3, 3)).toBe(0);
  });

  it('sets a label on all, and clears it when all already share it', () => {
    expect(labelClick(null, 'red')).toBe('red');
    expect(labelClick('blue', 'red')).toBe('red');
    expect(labelClick('red', 'red')).toBe('none');
  });

  it('favorites all unless all are, and says how many are', () => {
    expect(favoriteClick(0, 10)).toBe(true);
    expect(favoriteClick(3, 10)).toBe(true);
    expect(favoriteClick(10, 10)).toBe(false);
    expect(favoriteLabel(0, 10)).toBe('Favorite all');
    expect(favoriteLabel(3, 10)).toBe('Favorite all (3 of 10)');
    expect(favoriteLabel(10, 10)).toBe('In Favorites');
  });
});
