import { useEffect, useMemo, useRef, useState } from 'react';
import clsx from 'clsx';
import { convertFileSrc } from '@tauri-apps/api/core';
import { useShallow } from 'zustand/react/shallow';
import {
  lookupAsset,
  useAssetStore,
  useAutotagStore,
  useCollectionStore,
  useTagStore,
  useUIStore,
} from '../../store';
import { setSelectionTag, updateSelection } from '../../store/selection';
import { api } from '../../api';
import type { Asset, Collection, SelectionPatch, SelectionSummary, Tag } from '../../types';
import { imageOf } from '../../utils/media';
import { autotagAvailability } from '../../utils/autotag';
import {
  favoriteClick,
  favoriteLabel,
  labelClick,
  membershipClick,
  needsConfirm,
  ratingClick,
  share,
  type Share,
} from '../../utils/selectionEdits';
import {
  IconCheck,
  IconHeart,
  IconHeartFilled,
  IconRefresh,
  IconStar,
  IconTag,
  IconTrash,
  IconX,
} from '../Icons';
import { COLOR_LABELS } from './colorLabels';
import styles from './DetailPanel.module.css';

/** How many of the selected assets' pictures the panel stacks */
const STACKED = 4;

/** A removal waiting on its confirmation: from more than 50 assets it loses which had it */
interface PendingRemoval {
  kind: 'tag' | 'collection';
  id: string;
  name: string;
}

/**
 * The detail panel for two or more selected assets: the count and a stack of their pictures, the
 * action buttons, then tags and collections each on all, some or none of them, then favorite,
 * rating and color label. Every edit goes to all of them by id, loaded in the grid or not, and to
 * their groups, then the panel reads the selection's summary again (`selection_summary`).
 */
export function SelectionPanel({ ids }: { ids: string[] }) {
  const tags = useTagStore((s) => s.tags);
  const collections = useCollectionStore((s) => s.collections);
  const [summary, setSummary] = useState<SelectionSummary | null>(null);
  const [reload, setReload] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<PendingRemoval | null>(null);
  const request = useRef(0);

  useEffect(() => {
    setPending(null);
    setError(null);
  }, [ids]);

  // Read again when the selection, the catalog or an edit here changes it; a late answer for an
  // earlier read is dropped.
  useEffect(() => {
    const mine = ++request.current;
    api
      .selectionSummary(ids)
      .then((s) => {
        if (request.current === mine) setSummary(s);
      })
      .catch((err) => {
        if (request.current === mine) setError(`Could not read the selection: ${String(err)}`);
      });
  }, [ids, tags, collections, reload]);

  const shown = useAssetStore(
    useShallow((s) => {
      const out: Asset[] = [];
      for (const id of ids) {
        const asset = lookupAsset(s, id);
        if (asset) out.push(asset);
        if (out.length === STACKED) break;
      }
      return out;
    })
  );

  /** Runs one edit, then reads the summary again whether it worked or not */
  const edit = async (what: string, write: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await write();
    } catch (err) {
      console.error(`Failed to ${what}:`, err);
      setError(`Could not ${what}: ${String(err)}`);
    } finally {
      setBusy(false);
      setReload((n) => n + 1);
    }
  };

  const total = summary?.count ?? ids.length;

  const setTag = (tag: Tag, on: boolean) =>
    edit(`${on ? 'add' : 'remove'} the tag ${tag.name}`, () => setSelectionTag(ids, tag.id, on));
  const setCollection = (col: Collection, on: boolean) => {
    const store = useCollectionStore.getState();
    return edit(`${on ? 'add to' : 'remove from'} ${col.name}`, async () => {
      if (on) await store.addToCollection(col.id, ids);
      else await store.removeFromCollection(col.id, ids);
      await store.fetchCollections();
    });
  };

  const clickTag = (tag: Tag, shared: Share) => {
    const action = membershipClick(shared);
    if (needsConfirm(action, total)) setPending({ kind: 'tag', id: tag.id, name: tag.name });
    else void setTag(tag, action === 'add');
  };
  const clickCollection = (col: Collection, name: string, shared: Share) => {
    const action = membershipClick(shared);
    if (needsConfirm(action, total)) setPending({ kind: 'collection', id: col.id, name });
    else void setCollection(col, action === 'add');
  };
  const confirmRemoval = () => {
    if (!pending) return;
    setPending(null);
    if (pending.kind === 'tag') {
      const tag = tags.find((t) => t.id === pending.id);
      if (tag) void setTag(tag, false);
    } else {
      const col = collections.find((c) => c.id === pending.id);
      if (col) void setCollection(col, false);
    }
  };

  const providers = useAutotagStore((s) => s.providers);
  const fetchProviders = useAutotagStore((s) => s.fetchProviders);
  useEffect(() => {
    if (providers === null) void fetchProviders();
  }, [providers, fetchProviders]);
  const autotag = autotagAvailability(providers, ids.length);
  const regenerate = () =>
    edit('regenerate the previews', async () => {
      const assets = useAssetStore.getState();
      await api.requestPreview(ids);
      for (const id of ids) {
        if (lookupAsset(assets, id)) assets.setPreviewStatus(id, 'pending');
      }
    });

  return (
    <aside className={styles.panel} id="detail-panel" data-selection-count={ids.length}>
      <div className={clsx(styles.thumbArea, styles.selectionStack)}>
        {shown.map((asset, i) => (
          <StackedPicture key={asset.id} asset={asset} index={i} />
        ))}
      </div>

      <div className={styles.header}>
        <p id="detail-selection-count" className={clsx(styles.fileName, 'truncate')}>
          {total} assets selected
        </p>
        <div className={styles.headerActions}>
          <button
            id="detail-selection-preview"
            className={styles.actionBtn}
            title={`Regenerate previews of ${total} assets`}
            onClick={regenerate}
            disabled={busy}
          >
            <IconRefresh size={14} />
          </button>
          <button
            id="detail-selection-autotag"
            className={styles.actionBtn}
            title={autotag.reason ?? `Auto-tag ${total} assets`}
            aria-disabled={!autotag.enabled}
            onClick={() => {
              if (autotag.enabled) {
                useAutotagStore.getState().openAutotagDialog({ kind: 'assets', assetIds: ids });
              } else if (autotag.reason) {
                setError(autotag.reason);
              }
            }}
          >
            <IconTag size={14} />
          </button>
          <button
            id="detail-selection-delete"
            className={clsx(styles.actionBtn, styles.actionBtnDanger)}
            title={`Delete ${total} assets (Move to Recycle Bin)`}
            onClick={() => useUIStore.getState().requestDelete(ids)}
            disabled={busy}
          >
            <IconTrash size={14} />
          </button>
        </div>
      </div>

      {error && (
        <div className={styles.selectionError} role="alert">
          {error}
        </div>
      )}

      {pending && (
        <div className={styles.selectionConfirm} role="alertdialog" id="detail-selection-confirm">
          {pending.kind === 'tag' ? (
            <span>
              Remove the tag <strong>{pending.name}</strong> from all {total} assets?
            </span>
          ) : (
            <span>
              Remove all {total} assets from <strong>{pending.name}</strong>?
            </span>
          )}
          <div className={styles.selectionConfirmActions}>
            <button id="detail-selection-confirm-remove" onClick={confirmRemoval}>
              Remove
            </button>
            <button onClick={() => setPending(null)}>Cancel</button>
          </div>
        </div>
      )}

      <div className={clsx(styles.tabContent, styles.selectionSections)}>
        <section className={styles.tagsSection}>
          <p className={styles.selectionHeading}>Tags</p>
          <TagChoices
            tags={tags}
            counts={summary?.tags ?? {}}
            total={total}
            disabled={busy || !summary}
            onClick={clickTag}
          />
        </section>

        <section className={styles.tagsSection}>
          <p className={styles.selectionHeading}>Collections</p>
          <CollectionChoices
            collections={collections}
            counts={summary?.collections ?? {}}
            total={total}
            disabled={busy || !summary}
            onClick={clickCollection}
          />
        </section>

        {summary && (
          <section className={styles.infoGrid}>
            <SharedFields
              summary={summary}
              disabled={busy}
              onPatch={(what, patch) => edit(what, () => updateSelection(ids, patch))}
            />
          </section>
        )}
      </div>
    </aside>
  );
}

/** One picture of the stack, offset by its place in it */
function StackedPicture({ asset, index }: { asset: Asset; index: number }) {
  const [failed, setFailed] = useState(false);
  const src = asset.bundledPreview ?? imageOf(asset) ?? asset.fallbackRender;
  return (
    <div className={styles.stackCard} style={{ '--stack-index': index } as React.CSSProperties}>
      {src && !failed ? (
        <img src={convertFileSrc(src)} alt={asset.fileName} onError={() => setFailed(true)} />
      ) : (
        <span className={styles.thumbExt}>{asset.extension.toUpperCase()}</span>
      )}
    </div>
  );
}

function Pill({
  id,
  name,
  title,
  dot,
  shared,
  count,
  total,
  disabled,
  onClick,
}: {
  id: string;
  name: string;
  title?: string;
  dot: string;
  shared: Share;
  count: number;
  total: number;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <button
      id={id}
      data-share={shared}
      className={clsx(
        styles.tagPill,
        shared === 'all' && styles.tagActive,
        shared === 'some' && styles.tagPartial
      )}
      onClick={onClick}
      disabled={disabled}
      title={
        title ??
        (shared === 'all'
          ? `On all ${total}: click to remove from all`
          : shared === 'some'
            ? `On ${count} of ${total}: click to add to the rest`
            : `Click to add to all ${total}`)
      }
    >
      <span className={styles.tagDot} style={{ background: dot }} />
      <span className={styles.tagPillName}>{name}</span>
      {shared === 'some' && (
        <span className={styles.tagCount}>
          {count}/{total}
        </span>
      )}
      {shared === 'all' && <IconCheck size={11} className={styles.tagCheckIcon} />}
    </button>
  );
}

/** The tags in three groups: on all the selected assets, on some, and on none */
function TagChoices({
  tags,
  counts,
  total,
  disabled,
  onClick,
}: {
  tags: Tag[];
  counts: Record<string, number>;
  total: number;
  disabled: boolean;
  onClick: (tag: Tag, shared: Share) => void;
}) {
  if (tags.length === 0) {
    return <p className={styles.noTags}>No tags yet. Create tags in the sidebar.</p>;
  }
  const groups: [Share, string][] = [
    ['all', 'On all'],
    ['some', 'On some'],
    ['none', 'Available'],
  ];
  return (
    <>
      {groups.map(([group, label]) => {
        const inGroup = tags.filter((t) => share(counts[t.id], total) === group);
        if (inGroup.length === 0) return null;
        return (
          <div key={group} className={styles.tagsSection}>
            <p className={styles.tagsGroupLabel}>{label}</p>
            <div className={styles.tagsGrid}>
              {inGroup.map((tag) => (
                <Pill
                  key={tag.id}
                  id={`detail-selection-tag-${tag.id}`}
                  name={tag.name}
                  dot={tag.color ? `var(--swatch-${tag.color})` : 'var(--color-text-muted)'}
                  shared={group}
                  count={counts[tag.id] ?? 0}
                  total={total}
                  disabled={disabled}
                  onClick={() => onClick(tag, group)}
                />
              ))}
            </div>
          </div>
        );
      })}
    </>
  );
}

/** The regular collections by path, each on all, some or none of the selected assets */
function CollectionChoices({
  collections,
  counts,
  total,
  disabled,
  onClick,
}: {
  collections: Collection[];
  counts: Record<string, number>;
  total: number;
  disabled: boolean;
  onClick: (col: Collection, name: string, shared: Share) => void;
}) {
  const regular = useMemo(() => collections.filter((c) => !c.isSmart), [collections]);
  if (regular.length === 0) {
    return <p className={styles.noTags}>No collections yet. Create collections in the sidebar.</p>;
  }
  const pathOf = (col: Collection): string => {
    const parts = [col.name];
    let curr = col;
    while (curr.parentId) {
      const parent = regular.find((c) => c.id === curr.parentId);
      if (!parent) break;
      parts.unshift(parent.name);
      curr = parent;
    }
    return parts.join(' / ');
  };
  return (
    <div className={styles.tagsGrid}>
      {regular.map((col) => {
        const shared = share(counts[col.id], total);
        const name = pathOf(col);
        return (
          <Pill
            key={col.id}
            id={`detail-selection-col-${col.id}`}
            name={name}
            dot="var(--color-accent)"
            shared={shared}
            count={counts[col.id] ?? 0}
            total={total}
            disabled={disabled}
            onClick={() => onClick(col, name, shared)}
          />
        );
      })}
    </div>
  );
}

/** Favorite, rating and color label, each shown as all share it, or as mixed */
function SharedFields({
  summary,
  disabled,
  onPatch,
}: {
  summary: SelectionSummary;
  disabled: boolean;
  onPatch: (what: string, patch: SelectionPatch) => void;
}) {
  const [hoverRating, setHoverRating] = useState(0);
  const { count, favorites, rating, colorLabel } = summary;
  const allFavorites = favorites >= count;
  return (
    <>
      <label className={styles.infoLabel}>Favorite</label>
      <div className={styles.favoriteRow}>
        <button
          id="detail-selection-favorite"
          type="button"
          disabled={disabled}
          className={clsx(styles.infoFavoriteBtn, allFavorites && styles.infoFavoriteActive)}
          onClick={() => {
            const isFavorite = favoriteClick(favorites, count);
            onPatch(isFavorite ? 'favorite them' : 'unfavorite them', { isFavorite });
          }}
        >
          {allFavorites ? (
            <IconHeartFilled size={14} className={styles.favoriteHeartFilled} />
          ) : (
            <IconHeart size={14} />
          )}
          <span>{favoriteLabel(favorites, count)}</span>
        </button>
      </div>

      <label className={styles.infoLabel}>Rating</label>
      <div className={styles.starRow}>
        {Array.from({ length: 5 }).map((_, i) => {
          const n = i + 1;
          return (
            <button
              key={n}
              id={`detail-selection-star-${n}`}
              disabled={disabled}
              className={clsx(styles.starBtn, (hoverRating || rating || 0) >= n && styles.starOn)}
              onMouseEnter={() => setHoverRating(n)}
              onMouseLeave={() => setHoverRating(0)}
              onClick={() => onPatch('set the rating', { rating: ratingClick(rating, n) })}
            >
              <IconStar size={16} />
            </button>
          );
        })}
        {rating === null && <span className={styles.mixed}>Mixed</span>}
      </div>

      <label className={styles.infoLabel}>Label</label>
      <div className={styles.colorRow}>
        <button
          disabled={disabled}
          className={clsx(styles.colorNoneBtn, colorLabel === 'none' && styles.colorNoneActive)}
          onClick={() => onPatch('clear the label', { colorLabel: 'none' })}
          title="No label"
        >
          <IconX size={10} />
        </button>
        {COLOR_LABELS.map((label) => (
          <button
            key={label}
            id={`detail-selection-color-${label}`}
            disabled={disabled}
            className={clsx(styles.colorDot, colorLabel === label && styles.colorDotActive)}
            style={{ background: `var(--swatch-${label})` }}
            title={label}
            onClick={() => onPatch('set the label', { colorLabel: labelClick(colorLabel, label) })}
          />
        ))}
        {colorLabel === null && <span className={styles.mixed}>Mixed</span>}
      </div>
    </>
  );
}
