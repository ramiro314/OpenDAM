import { create } from 'zustand';
import { useCollectionStore } from '.';
import { setSelectionTag, updateSelection } from './selection';
import type { SelectionPatch } from '../types';
import { membershipClick, needsConfirm, type Share } from '../utils/selectionEdits';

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
 * The selection panel's edits: a click on a tag or collection, the confirmation a removal from
 * more than 50 assets waits on, and the busy flag, error and `revision` each edit leaves. The panel
 * reads the selection's summary again whenever `revision` moves.
 */
interface SelectionPanelState {
  pending: PendingRemoval | null;
  busy: boolean;
  error: string | null;
  revision: number;
  /** A click on `target`, which `shared` of the `total` selected assets carry */
  click: (ids: string[], target: Membership, shared: Share, total: number) => Promise<void>;
  /** Removes the pending tag or collection from its selection */
  confirm: () => Promise<void>;
  cancel: () => void;
  /** Sets `patch` on every asset of `ids`; `what` names it in an error */
  patch: (ids: string[], what: string, patch: SelectionPatch) => Promise<void>;
  /** Runs one other edit, such as regenerating previews */
  run: (what: string, write: () => Promise<unknown>) => Promise<void>;
  /** Drops the pending removal and the error, for a new selection */
  reset: () => void;
  setError: (error: string | null) => void;
}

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

export const useSelectionPanelStore = create<SelectionPanelState>()((set, get) => ({
  pending: null,
  busy: false,
  error: null,
  revision: 0,

  click: async (ids, target, shared, total) => {
    const action = membershipClick(shared);
    if (needsConfirm(action, total)) {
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

  patch: (ids, what, patch) => get().run(what, () => updateSelection(ids, patch)),

  run: async (what, write) => {
    set({ busy: true, error: null });
    try {
      await write();
    } catch (err) {
      console.error(`Failed to ${what}:`, err);
      set({ error: `Could not ${what}: ${String(err)}` });
    } finally {
      set((s) => ({ busy: false, revision: s.revision + 1 }));
    }
  },

  reset: () => set({ pending: null, error: null }),
  setError: (error) => set({ error }),
}));
