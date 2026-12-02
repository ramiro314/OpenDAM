import { useState, useEffect, useRef } from 'react';
import clsx from 'clsx';
import { IconTrash, IconX } from './Icons';
import { formatTrashAction } from '../utils/format';
import styles from './ConfirmDeleteDialog.module.css';

interface ConfirmDeleteDialogProps {
  isOpen: boolean;
  itemType: 'tag' | 'collection' | 'library' | 'asset' | 'assets';
  itemName: string;
  /**
   * For assets, how many files go to the trash: a group's members and render count apart. Null
   * when it isn't known, and the dialog speaks of the selected items instead.
   */
  fileCount?: number | null;
  /** For assets, whether `fileCount` is still being counted; confirming waits for it */
  counting?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDeleteDialog({
  isOpen,
  itemType,
  itemName,
  fileCount = 1,
  counting = false,
  onConfirm,
  onCancel,
}: ConfirmDeleteDialogProps) {
  const [typedText, setTypedText] = useState('');
  const inputRef = useRef<HTMLInputElement>(null);
  const confirmBtnRef = useRef<HTMLButtonElement>(null);

  const isAsset = itemType === 'asset' || itemType === 'assets';
  const isLibrary = itemType === 'library';
  const actionWord = isLibrary ? 'remove' : 'delete';
  const actionWordCap = isLibrary ? 'Remove' : 'Delete';

  useEffect(() => {
    if (isOpen) {
      setTypedText('');
      setTimeout(() => {
        if (isAsset) {
          confirmBtnRef.current?.focus();
        } else {
          inputRef.current?.focus();
        }
      }, 50);
    }
  }, [isOpen, isAsset]);

  if (!isOpen) return null;

  const normalized = typedText.trim().toLowerCase();
  const isMatched =
    (isAsset && !counting) || normalized === 'confirm' || normalized === '(confirm)';

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (isMatched) {
      onConfirm();
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      onCancel();
    }
  };

  return (
    <div className={styles.overlay} onClick={onCancel} onKeyDown={handleKeyDown}>
      <div
        className={styles.dialog}
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
      >
        <div className={styles.header}>
          <div className={styles.titleArea}>
            <div className={styles.iconCircle}>
              <IconTrash size={18} />
            </div>
            <h3 className={styles.title}>
              {actionWordCap} {isAsset ? (itemType === 'assets' ? 'Files' : 'File') : itemType}
            </h3>
          </div>
          <button className={styles.closeBtn} onClick={onCancel} title="Close">
            <IconX size={14} />
          </button>
        </div>

        <div className={styles.content}>
          <p className={styles.warningText}>
            Are you sure you want to {actionWord}{' '}
            {isAsset
              ? itemType === 'assets'
                ? 'the selected files'
                : 'the file'
              : `the ${itemType}`}{' '}
            <strong className={styles.targetName}>"{itemName}"</strong>?
          </p>
          {isLibrary ? (
            <p className={styles.subText}>
              This will remove the library from OpenDAM.{' '}
              <strong style={{ color: 'var(--color-text-main, #ffffff)' }}>
                Your original files on disk will NOT be deleted.
              </strong>{' '}
              To verify, type <code className={styles.confirmWord}>confirm</code> below:
            </p>
          ) : isAsset ? (
            <p className={styles.subText}>
              This will move{' '}
              {counting
                ? 'the files of the selected items, which are being counted,'
                : fileCount === null
                  ? 'every file of the selected items'
                  : fileCount === 1
                    ? 'the file'
                    : `all ${fileCount} files`}{' '}
              to the{' '}
              <strong style={{ color: 'var(--color-text-main, #ffffff)' }}>Recycle Bin</strong> on
              your system and remove {fileCount === 1 ? 'it' : 'them'} from OpenDAM.
            </p>
          ) : (
            <p className={styles.subText}>
              This action cannot be undone. To verify, type{' '}
              <code className={styles.confirmWord}>confirm</code> below:
            </p>
          )}

          <form onSubmit={handleSubmit} className={styles.form}>
            {!isAsset && (
              <input
                ref={inputRef}
                type="text"
                className={styles.input}
                placeholder='Type "confirm" to verify'
                value={typedText}
                onChange={(e) => setTypedText(e.target.value)}
                autoComplete="off"
                spellCheck={false}
              />
            )}

            <div className={styles.actions}>
              <button
                type="button"
                className={clsx(styles.btn, styles.cancelBtn)}
                onClick={onCancel}
              >
                Cancel
              </button>
              <button
                ref={confirmBtnRef}
                type="submit"
                disabled={!isMatched}
                className={clsx(styles.btn, styles.deleteBtn, isMatched && styles.deleteBtnActive)}
              >
                {!isAsset
                  ? `${actionWordCap} ${itemType}`
                  : counting
                    ? 'Counting files…'
                    : fileCount === null
                      ? 'Move to the trash'
                      : formatTrashAction(fileCount)}
              </button>
            </div>
          </form>
        </div>
      </div>
    </div>
  );
}
