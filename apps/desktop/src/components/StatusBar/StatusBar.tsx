import { useEffect, useState } from 'react';
import { useAssetStore, useAutotagStore, useLibraryStore } from '../../store';
import { taggingSummary } from '../../utils/autotag';
import { formatItemsAndFiles } from '../../utils/format';
import autotagStyles from '../Autotag/Autotag.module.css';
import { api } from '../../api';
import { useAppVersion } from '../../hooks/useAppVersion';
import type { AppVersion, PreviewProgress } from '../../types';
import styles from './StatusBar.module.css';

const PROGRESS_POLL_MS = 3000;

/** Polls the preview queue; null once there's nothing left to generate. */
function usePreviewProgress(): PreviewProgress | null {
  const [progress, setProgress] = useState<PreviewProgress | null>(null);

  useEffect(() => {
    let cancelled = false;
    const poll = () =>
      api
        .getPreviewProgress()
        .then((p) => {
          if (cancelled) return;
          const busy = p.finished < p.total || p.modelsAwaitingRender > 0;
          setProgress(busy ? p : null);
        })
        .catch(() => {});
    poll();
    const interval = window.setInterval(poll, PROGRESS_POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(interval);
    };
  }, []);

  return progress;
}

/** "OpenDAM 2026.12.01.3", or just "OpenDAM" until the version is known */
export function VersionLabel({ appVersion }: { appVersion: AppVersion | null }) {
  return (
    <span className={styles.item} id="status-version">
      OpenDAM{appVersion && ` ${appVersion.version}`}
    </span>
  );
}

export function StatusBar() {
  const { total, fileTotal, loading, query } = useAssetStore();
  const previewProgress = usePreviewProgress();
  const appVersion = useAppVersion();
  const tagging = taggingSummary(useAutotagStore((s) => s.runs));
  const setRunsPanelOpen = useAutotagStore((s) => s.setRunsPanelOpen);
  const folderLibrary = useLibraryStore((s) =>
    s.libraries.find((l) => l.id === query.folder?.libraryId)
  );

  return (
    <footer className={styles.statusBar} id="status-bar">
      <div className={styles.left}>
        {loading ? (
          <span className={styles.item}>Indexing…</span>
        ) : (
          <span className={styles.item} id="status-count">
            {formatItemsAndFiles(total, fileTotal)}
          </span>
        )}
        {query.folder && (
          <span className={styles.item} id="status-folder" title={folderLibrary?.name}>
            · Folder: {query.folder.path || folderLibrary?.name || 'library root'}
          </span>
        )}
        {query.text && (
          <span className={styles.item}>
            · Searching: <em>"{query.text}"</em>
          </span>
        )}
      </div>
      <div className={styles.right}>
        {previewProgress && (
          <span className={styles.item}>
            {previewProgress.finished < previewProgress.total &&
              `Generating previews: ${previewProgress.finished.toLocaleString()} / ${previewProgress.total.toLocaleString()}`}
            {previewProgress.finished < previewProgress.total &&
              previewProgress.modelsAwaitingRender > 0 &&
              ' · '}
            {previewProgress.modelsAwaitingRender > 0 &&
              `${previewProgress.modelsAwaitingRender.toLocaleString()} model${previewProgress.modelsAwaitingRender !== 1 ? 's' : ''} to render`}
          </span>
        )}
        {tagging && (
          <button
            id="status-tagging"
            className={autotagStyles.summaryBtn}
            onClick={() => setRunsPanelOpen(true)}
            title="Show tagging runs"
          >
            {tagging}
          </button>
        )}
        <VersionLabel appVersion={appVersion} />
      </div>
    </footer>
  );
}
