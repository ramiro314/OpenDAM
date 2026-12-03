import type { ColorLabel } from '../types';

/**
 * The selection panel's rules: what it shows for two or more selected assets, and what each
 * click sets on all of them.
 */

/**
 * Whether the detail panel shows the selection panel: for two or more selected assets, outside
 * the Packs view, whose panel shows its selected pack. One selected asset keeps its own panel.
 */
export function showsSelectionPanel(selected: number, view: string): boolean {
  return selected > 1 && view !== 'packs';
}

/** How many of the selection carry a tag or collection: every one, some, or none */
export type Share = 'all' | 'some' | 'none';

export function share(count: number | undefined, total: number): Share {
  if (!count) return 'none';
  return count >= total ? 'all' : 'some';
}

/**
 * A click on a tag or collection that only some or none of the selection carry adds it to the
 * rest; a click on one every asset carries removes it from all.
 */
export function membershipClick(shared: Share): 'add' | 'remove' {
  return shared === 'all' ? 'remove' : 'add';
}

/** Removing from more assets than this asks first: it loses which of them carried it. */
export const CONFIRM_REMOVAL_OVER = 50;

export function needsConfirm(action: 'add' | 'remove', total: number): boolean {
  return action === 'remove' && total > CONFIRM_REMOVAL_OVER;
}

/**
 * The rating a click on star `n` sets on every asset: `n`, or 0 when every asset already has `n`.
 * `shared` is the rating all of them share, null when they differ.
 */
export function ratingClick(shared: number | null, n: number): number {
  return shared === n ? 0 : n;
}

/** The label a click on swatch `label` sets on every asset, as `ratingClick` does */
export function labelClick(shared: ColorLabel | null, label: ColorLabel): ColorLabel {
  return shared === label ? 'none' : label;
}

/** A click on Favorite favorites every asset unless all already are, else unfavorites all. */
export function favoriteClick(favorites: number, total: number): boolean {
  return favorites < total;
}

export function favoriteLabel(favorites: number, total: number): string {
  if (favorites >= total) return 'In Favorites';
  if (favorites === 0) return 'Favorite all';
  return `Favorite all (${favorites} of ${total})`;
}
