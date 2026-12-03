import { create } from 'zustand';
import { api } from '../api';
import { useAssetStore, useCollectionStore } from '.';
import { setSelectionTag, toggleFavorites, updateSelection } from './selection';
import type { ColorLabel, SelectionPatch, SelectionSummary } from '../types';
import {
  labelClick,
  membershipClick,
  needsConfirm,
  ratingClick,
  share,
} from '../utils/selectionEdits';

/** A tag or a collection the selection panel adds or removes, named as the panel shows it */
export interface Membership {
  kind: 'tag' | 'collection';
  id: string;
  name: string;
}

/** A removal waiting on its confirmation, with the selection it was asked for */
export interface PendingRemoval extends Membership {
  ids: string[];
}

/**
 * The selection panel's state: the summary of the selection it was read for (`summaryFor`, the
 * very array the panel was given), the confirmation a removal from more than 50 assets waits on,
 * and the busy flag and error of its edits.
 *
 * Every edit takes the selection it acts on and works out what to write from the summary read
 * for that same selection, never from an earlier one: until that summary arrives, an edit does
 * nothing. So a selection that just grew from 6 to 5000 assets can't lose a tag without the
 * confirmation, or get a rating, label or favorite read off the 6.
 */
interface SelectionPanelState {
  summary: SelectionSummary | null;
  summaryFor: string[] | null;
  /** The selection the panel shows now: the last one it asked to `load` */
  shown: string[] | null;
  pending: PendingRemoval | null;
  busy: boolean;
  error: string | null;
  /** Reads the summary of `ids`; an answer for an earlier read is dropped */
  load: (ids: string[]) => Promise<void>;
  /** A click on a tag or collection: adds it to the rest, or removes it from all */
  click: (ids: string[], target: Membership) => Promise<void>;
  /** Removes the pending tag or collection from the selection it was asked for */
  confirm: () => Promise<void>;
  cancel: () => void;
  /** A click on star `n` */
  rate: (ids: string[], n: number) => Promise<void>;
  /** A click on swatch `label`, or `'none'` for the clear button */
  label: (ids: string[], label: ColorLabel) => Promise<void>;
  /** A click on Favorite: `toggle_favorite`'s rule, favorite all unless all are */
  favorite: (ids: string[]) => Promise<void>;
  /**
   * Runs one edit, then reads the summary of the selection shown by then, which may have
   * changed while the edit ran
   */
  run: (what: string, write: () => Promise<unknown>) => Promise<void>;
  /** Drops the pending removal and the error, for a new selection */
  reset: () => void;
  /** Forgets the shown selection once the panel closes, so nothing reads it again */
  close: () => void;
  setError: (error: string | null) => void;
}

/** The summary read for exactly `ids`, else null */
export const summaryOf = (
  s: Pick<SelectionPanelState, 'summary' | 'summaryFor'>,
  ids: string[]
): SelectionSummary | null => (s.summaryFor === ids ? s.summary : null);

/** Adds `target` to every asset of `ids` with `on`, else removes it from every one */
async function writeMembership(ids: string[], target: Membership, on: boolean): Promise<void> {
  if (target.kind === 'tag') {
    await setSelectionTag(ids, target.id, on);
    return;
  }
  const collections = useCollectionStore.getState();
  if (on) await collections.addToCollection(target.id, ids);
  else await collections.removeFromCollection(target.id, ids);
  await collections.fetchCollections();
}

const describe = (target: Membership, on: boolean) =>
  target.kind === 'tag'
    ? `${on ? 'add' : 'remove'} the tag ${target.name}`
    : `${on ? 'add to' : 'remove from'} ${target.name}`;

let loads = 0;

export const useSelectionPanelStore = create<SelectionPanelState>()((set, get) => {
  /** The summary of `ids` when an edit may act on it: read for them, and no edit running */
  const ready = (ids: string[]) => (get().busy ? null : summaryOf(get(), ids));
  const patch = (ids: string[], what: string, value: SelectionPatch) =>
    get().run(what, () => updateSelection(ids, value));

  return {
    summary: null,
    summaryFor: null,
    shown: null,
    pending: null,
    busy: false,
    error: null,

    load: async (ids) => {
      const mine = ++loads;
      set({ shown: ids });
      if (get().summaryFor !== ids) set({ summary: null, summaryFor: null });
      try {
        const summary = await api.selectionSummary(ids);
        if (mine === loads) set({ summary, summaryFor: ids });
      } catch (err) {
        if (mine === loads) set({ error: `Could not read the selection: ${String(err)}` });
      }
    },

    click: async (ids, target) => {
      const summary = ready(ids);
      if (!summary) return;
      const counts = target.kind === 'tag' ? summary.tags : summary.collections;
      const action = membershipClick(share(counts[target.id], summary.count));
      if (needsConfirm(action, summary.count)) {
        set({ pending: { ...target, ids } });
        return;
      }
      const on = action === 'add';
      await get().run(describe(target, on), () => writeMembership(ids, target, on));
    },

    confirm: async () => {
      const pending = get().pending;
      if (!pending) return;
      set({ pending: null });
      const { ids, ...target } = pending;
      await get().run(describe(target, false), () => writeMembership(ids, target, false));
    },

    cancel: () => set({ pending: null }),

    rate: async (ids, n) => {
      const summary = ready(ids);
      if (summary) await patch(ids, 'set the rating', { rating: ratingClick(summary.rating, n) });
    },

    label: async (ids, label) => {
      const summary = ready(ids);
      if (!summary) return;
      const colorLabel = label === 'none' ? 'none' : labelClick(summary.colorLabel, label);
      await patch(ids, 'set the label', { colorLabel });
    },

    favorite: async (ids) => {
      if (ready(ids)) await get().run('change the favorites', () => toggleFavorites(ids));
    },

    run: async (what, write) => {
      set({ busy: true, error: null });
      try {
        await write();
      } catch (err) {
        console.error(`Failed to ${what}:`, err);
        set({ error: `Could not ${what}: ${String(err)}` });
      }
      try {
        const shown = get().shown;
        if (shown) await get().load(shown);
      } finally {
        set({ busy: false });
      }
    },

    reset: () => set({ pending: null, error: null }),
    close: () => set({ shown: null, summary: null, summaryFor: null, pending: null }),
    setError: (error) => set({ error }),
  };
});

// A metadata write outside the panel (F, a card's heart, an auto-tag run) can change the shown
// selection's counts: read them again, so no button acts on stale ones. Favorite would otherwise
// read "Favorite all" while `toggle_favorite`, seeing every asset a favorite, unfavorites them.
useAssetStore.subscribe((s, prev) => {
  if (s.metadataRevision === prev.metadataRevision) return;
  const shown = useSelectionPanelStore.getState().shown;
  if (shown) void useSelectionPanelStore.getState().load(shown);
});
