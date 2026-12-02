import { useEffect, useState, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import { Sidebar } from './components/Sidebar/Sidebar';
import { Toolbar } from './components/Toolbar/Toolbar';
import { AssetGrid } from './components/AssetGrid/AssetGrid';
import { DetailPanel } from './components/DetailPanel/DetailPanel';
import { StatusBar } from './components/StatusBar/StatusBar';
import { QuickLookModal } from './components/QuickLook/QuickLookModal';
import { ConfirmDeleteDialog } from './components/ConfirmDeleteDialog';
import { RunsPanel } from './components/Autotag/RunsPanel';
import { AutotagDialog } from './components/Autotag/AutotagDialog';
import { ReviewModal } from './components/Autotag/ReviewModal';
import { FolderActionDialog } from './components/FolderActions';
import { ImportsPanel } from './components/Imports/ImportsPanel';
import { ImportDialog } from './components/Imports/ImportDialog';
import { DriftDialogs } from './components/Imports/DriftDialog';
import { RemoveDialogs } from './components/Imports/RemoveDialog';
import { IconCheck } from './components/Icons';
import { PanelResizer } from './components/PanelResizer/PanelResizer';
import { useUIStore } from './store';
import {
  useLibraryStore,
  useTagStore,
  useCollectionStore,
  useAssetStore,
  useAutotagStore,
  useFolderTreeStore,
  usePacksStore,
  usePackDetailStore,
  useLiveCountsStore,
  useFolderActionStore,
  lookupAsset,
} from './store';
import { useImportStore } from './store/imports';
import { usePreparationStore } from './store/preparation';
import type { AutotagUpdate, ImportProgress, ImportRun } from './types';
import { api } from './api';
import { startModelThumbnailer } from './preview/modelThumbnailer';
import { onPreviewDone, type PreviewDone } from './preview/previewDone';
import {
  actsOnSelection,
  isClearSelectionShortcut,
  isEditingText,
  isInControl,
  isSelectAllShortcut,
} from './utils/keyboard';
import { copyPaths, selectAllResults, targetIds, toggleFavorites } from './store/selection';
import { loadedFileCount } from './utils/format';
import { layoutVars } from './utils/panelSize';
import styles from './App.module.css';

export default function App() {
  const { sidebarOpen, detailPanelOpen, sidebarWidth, detailPanelWidth, focusedAssetId } =
    useUIStore();
  const focusedAsset = useAssetStore((s) =>
    focusedAssetId ? (lookupAsset(s, focusedAssetId) ?? null) : null
  );
  const fetchLibraries = useLibraryStore((s) => s.fetchLibraries);
  const fetchTags = useTagStore((s) => s.fetchTags);
  const fetchCollections = useCollectionStore((s) => s.fetchCollections);
  const search = useAssetStore((s) => s.search);
  const runsPanelOpen = useAutotagStore((s) => s.runsPanelOpen);
  const importsPanelOpen = useImportStore((s) => s.panelOpen);
  const autotagTarget = useAutotagStore((s) => s.dialogTarget);
  const openAutotagDialog = useAutotagStore((s) => s.openAutotagDialog);
  const folderFailure = useFolderActionStore((s) => s.failure);
  const setFolderFailure = useFolderActionStore((s) => s.setFailure);
  const reviewRunId = useAutotagStore((s) => s.reviewRunId);
  const assetsToDelete = useUIStore((s) => s.assetsToDelete);
  const requestDelete = useUIStore((s) => s.requestDelete);

  const [quickLookOpen, setQuickLookOpen] = useState(false);
  const [copyToast, setCopyToast] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const toastTimeoutRef = useRef<number | null>(null);

  useEffect(() => {
    // Bootstrap data on mount
    Promise.all([fetchLibraries(), fetchTags(), fetchCollections()]).then(() => {
      search();
      const libraryIds = useLibraryStore.getState().libraries.map((l) => l.id);
      useImportStore.getState().fetch(libraryIds).catch(console.error);
    });

    // Real-time preview updates from background engine
    const unlistenDone = listen<PreviewDone>('preview:done', (event) =>
      onPreviewDone(event.payload)
    );

    const unlistenError = listen<{ assetId: string; reason?: string | null }>(
      'preview:error',
      (event) => {
        useAssetStore.getState().failPreview(event.payload.assetId, event.payload.reason);
      }
    );

    // Render grid thumbnails for 3D models the preview engine converted to .glb
    const stopModelThumbnailer = startModelThumbnailer();

    // Auto-tagging runs: the first list, then the engine pushes every change
    useAutotagStore.getState().fetchRuns().catch(console.error);
    useAutotagStore.getState().fetchProviders().catch(console.error);
    useAutotagStore.getState().fetchLastUsed().catch(console.error);
    const unlistenAutotag = listen<AutotagUpdate>('autotag:updated', (event) => {
      useAutotagStore.getState().applyUpdate(event.payload);
    });

    // Import runs: each run's changes, and its build's progress
    const unlistenImport = listen<ImportRun>('import:updated', (event) =>
      useImportStore.getState().applyUpdate(event.payload)
    );
    const unlistenImportProgress = listen<ImportProgress>('import:progress', (event) =>
      useImportStore.getState().applyProgress(event.payload)
    );
    // A check or Locate original changed an original's state
    const unlistenImportOriginals = listen<string>('import:originals', (event) =>
      useImportStore.getState().fetchLibrary(event.payload)
    );

    // Live counts follow the results: once per search or refresh, like the total
    const stopLiveCounts = useAssetStore.subscribe((s, prev) => {
      if (s.epoch !== prev.epoch) useLiveCountsStore.getState().recount(s.query);
    });

    const unlistenLib = listen('library:updated', () => {
      useAssetStore.getState().refresh();
      useLibraryStore.getState().fetchLibraries();
      useFolderTreeStore.getState().refetch();
      usePacksStore.getState().refetch();
      usePackDetailStore.getState().refetch();
      // An in-app rename or delete in an imported pack records a step
      usePreparationStore.getState().refetch();
    });

    const toast = (text: string) => {
      setCopyToast(text);
      if (toastTimeoutRef.current) clearTimeout(toastTimeoutRef.current);
      toastTimeoutRef.current = window.setTimeout(() => setCopyToast(null), 2200);
    };

    // Keyboard shortcuts: F5, Space hold for QuickLook, Ctrl+C to copy paths, Ctrl+A to select all
    const handleKeyDown = (e: KeyboardEvent) => {
      // Refresh
      if (e.key === 'F5' || (e.ctrlKey && e.key.toLowerCase() === 'r')) {
        e.preventDefault();
        api
          .refreshAllLibraries()
          .then(() => {
            useAssetStore.getState().search();
            useLibraryStore.getState().fetchLibraries();
          })
          .catch(console.error);
        return;
      }

      // Select every result with Ctrl+A / Cmd+A while the results show; a text field keeps its own
      if (isSelectAllShortcut(e)) {
        e.preventDefault();
        selectAllResults().catch(console.error);
        return;
      }

      // Escape clears the selection, unless a dialog, menu or text field takes it
      if (isClearSelectionShortcut(e)) {
        const ui = useUIStore.getState();
        if (ui.selectedAssetIds.size > 0 || ui.focusedAssetId) ui.clearSelection();
      }

      // Copy the selected (or focused) assets' paths with Ctrl+C / Cmd+C
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'c' && actsOnSelection()) {
        const ids = targetIds();
        if (ids.length > 0) {
          e.preventDefault();
          copyPaths(ids)
            .then((n) =>
              toast(
                n === 1 ? 'Copied file path to clipboard' : `Copied ${n} file paths to clipboard`
              )
            )
            .catch((err) => {
              console.error('Failed to copy paths:', err);
              toast('Could not copy the file paths');
            });
        }
      }

      // Toggle favorite on the selected (or focused) assets with 'f' or 'F': all become favorites
      // unless all already are
      if (
        (e.key === 'f' || e.key === 'F') &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        actsOnSelection()
      ) {
        const ids = targetIds();
        if (ids.length > 0) {
          e.preventDefault();
          toggleFavorites(ids)
            .then((favorite) =>
              toast(
                ids.length === 1
                  ? favorite
                    ? 'Added to favorites'
                    : 'Removed from favorites'
                  : favorite
                    ? `Added ${ids.length} assets to favorites`
                    : `Removed ${ids.length} assets from favorites`
              )
            )
            .catch((err) => {
              console.error('Failed to toggle favorites:', err);
              toast('Could not change the favorites');
            });
        }
      }

      // Delete selected asset(s) with Delete or Backspace key
      if ((e.key === 'Delete' || e.key === 'Backspace') && actsOnSelection()) {
        const selectedIds = useUIStore.getState().selectedAssetIds;
        const focusedId = useUIStore.getState().focusedAssetId;
        const ids = selectedIds.size > 0 ? Array.from(selectedIds) : focusedId ? [focusedId] : [];
        if (ids.length > 0) {
          e.preventDefault();
          useUIStore.getState().requestDelete(ids);
          return;
        }
      }

      // F2 to trigger rename on focused asset
      if (e.key === 'F2' && actsOnSelection()) {
        const focusedId = useUIStore.getState().focusedAssetId;
        if (focusedId) {
          e.preventDefault();
          const renameBtn = document.getElementById('detail-rename');
          renameBtn?.click();
          return;
        }
      }

      // Hold Spacebar for Quick Look preview
      // A focused control, such as a card's favorite button, keeps Space for its own activation
      if (e.code === 'Space' && !isEditingText() && !isInControl(e.target)) {
        const focusedId = useUIStore.getState().focusedAssetId;
        if (focusedId) {
          e.preventDefault();
          if (!e.repeat) {
            setQuickLookOpen(true);
          }
        }
      }

      // Escape closes Quick Look
      if (e.key === 'Escape') {
        setQuickLookOpen(false);
      }
    };

    const handleKeyUp = (e: KeyboardEvent) => {
      if (e.code === 'Space') {
        setQuickLookOpen(false);
      }
    };

    const handleBlur = () => {
      setQuickLookOpen(false);
    };

    window.addEventListener('keydown', handleKeyDown);
    window.addEventListener('keyup', handleKeyUp);
    window.addEventListener('blur', handleBlur);

    return () => {
      unlistenDone.then((fn) => fn());
      unlistenError.then((fn) => fn());
      unlistenLib.then((fn) => fn());
      unlistenAutotag.then((fn) => fn());
      unlistenImport.then((fn) => fn());
      unlistenImportProgress.then((fn) => fn());
      unlistenImportOriginals.then((fn) => fn());
      stopModelThumbnailer();
      stopLiveCounts();
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('keyup', handleKeyUp);
      window.removeEventListener('blur', handleBlur);
      if (toastTimeoutRef.current) clearTimeout(toastTimeoutRef.current);
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  // A group's members and its renders go with it (plan C21). Counted from the loaded assets when
  // they hold them all, else by the backend, as a Ctrl+A or Shift range reaches unloaded rows.
  const loadedCount = loadedFileCount(assetsToDelete, (id) => useAssetStore.getState().getById(id));
  const [counted, setCounted] = useState<{ ids: string[]; count: number | null } | null>(null);
  useEffect(() => {
    const ids = assetsToDelete;
    if (
      ids.length === 0 ||
      loadedFileCount(ids, (id) => useAssetStore.getState().getById(id)) !== null
    ) {
      return;
    }
    let live = true;
    api
      .deleteFileCount(ids)
      .then((count) => live && setCounted({ ids, count }))
      .catch((err) => {
        console.error('Failed to count the files to delete:', err);
        if (live) setCounted({ ids, count: null });
      });
    return () => {
      live = false;
    };
  }, [assetsToDelete]);
  const backendCount = counted?.ids === assetsToDelete ? counted : null;
  const countingDelete = loadedCount === null && backendCount === null;
  const deleteFileCount = loadedCount ?? backendCount?.count ?? null;

  const handleConfirmAppDelete = async () => {
    const ids = assetsToDelete;
    if (ids.length === 0) return;
    const count = deleteFileCount;
    const items = ids.length;
    requestDelete([]);
    setDeleteError(null);
    try {
      await useAssetStore.getState().deleteAssets(ids, true);
      setCopyToast(
        count === null
          ? `Moved ${items} items to Recycle Bin`
          : count === 1
            ? 'Moved file to Recycle Bin'
            : `Moved ${count} files to Recycle Bin`
      );
      if (toastTimeoutRef.current) clearTimeout(toastTimeoutRef.current);
      toastTimeoutRef.current = window.setTimeout(() => setCopyToast(null), 2200);
    } catch (err: any) {
      setDeleteError(err?.message || String(err));
    }
  };

  return (
    <div className={styles.layout}>
      <Toolbar />
      <div
        className={styles.body}
        style={
          layoutVars({ sidebar: sidebarWidth, detail: detailPanelWidth }) as React.CSSProperties
        }
      >
        {sidebarOpen && <Sidebar />}
        {sidebarOpen && <PanelResizer side="sidebar" />}
        <main className={styles.main}>
          <AssetGrid />
        </main>
        {detailPanelOpen && <PanelResizer side="detail" />}
        {detailPanelOpen && <DetailPanel />}
      </div>
      <StatusBar />

      {/* Spacebar Quick Look Modal */}
      <QuickLookModal asset={focusedAsset} isOpen={quickLookOpen} />
      {runsPanelOpen && <RunsPanel />}
      {importsPanelOpen && <ImportsPanel />}
      <ImportDialog />
      <DriftDialogs />
      <RemoveDialogs />
      {reviewRunId && <ReviewModal key={reviewRunId} runId={reviewRunId} />}
      {autotagTarget && (
        <AutotagDialog target={autotagTarget} onClose={() => openAutotagDialog(null)} />
      )}
      <FolderActionDialog />

      {/* Delete Confirmation Dialog */}
      <ConfirmDeleteDialog
        isOpen={assetsToDelete.length > 0}
        itemType={assetsToDelete.length > 1 ? 'assets' : 'asset'}
        itemName={
          assetsToDelete.length === 1
            ? useAssetStore.getState().getById(assetsToDelete[0])?.fileName || '1 file'
            : `${assetsToDelete.length} ${deleteFileCount === assetsToDelete.length ? 'files' : 'items'}`
        }
        fileCount={deleteFileCount}
        counting={countingDelete}
        onConfirm={handleConfirmAppDelete}
        onCancel={() => requestDelete([])}
      />

      {/* Copy Path Feedback Toast */}
      {copyToast && (
        <div className={styles.copyToast}>
          <IconCheck size={14} className={styles.toastCheck} />
          <span>{copyToast}</span>
        </div>
      )}

      {folderFailure && (
        <div
          className={`${styles.copyToast} ${styles.errorToast}`}
          role="alert"
          data-folder-action-failure
        >
          <span>{folderFailure}</span>
          <button className={styles.toastDismiss} onClick={() => setFolderFailure(null)}>
            Dismiss
          </button>
        </div>
      )}

      {deleteError && (
        <div className={`${styles.copyToast} ${styles.errorToast}`} role="alert">
          <span>{deleteError}</span>
          <button className={styles.toastDismiss} onClick={() => setDeleteError(null)}>
            Dismiss
          </button>
        </div>
      )}
    </div>
  );
}
