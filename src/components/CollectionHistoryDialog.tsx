import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { History, RotateCcw, X } from 'lucide-react';
import { Dialog, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { DraggableDialogContent } from '@/components/ui/draggable-dialog-content';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { DocumentDiffView } from './DocumentDiffModal';
import { docToShell } from '../lib/shellDoc';
import {
  loadWriteHistory,
  planRestore,
  readDocument,
  type Namespace,
  type RestorePlan,
  type WriteHistoryEntry,
} from '../lib/writeHistory';

export interface HistoryTarget extends Namespace {
  /** The key history is kept under: the connection's name (see connectionQueryKeyFor). */
  connectionName: string;
}

interface Props {
  target: HistoryTarget;
  onClose: () => void;
  /** Confirms and writes; resolves once the write is done or refused. */
  onRestore: (entry: WriteHistoryEntry, plan: RestorePlan) => Promise<void>;
}

const keyOf = (e: WriteHistoryEntry) => `${e.at}\u0000${e.op}\u0000${e.id}`;
const parse = (doc: string | null): Record<string, unknown> => (doc ? JSON.parse(doc) : {});

/** A collection's writes from MQLens, newest first, each with a diff against the document now and a Restore. */
export const CollectionHistoryDialog: React.FC<Props> = ({ target, onClose, onRestore }) => {
  const { t } = useTranslation('documents');
  const [entries, setEntries] = useState<WriteHistoryEntry[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  // Which entry a read that lands now is for: one for an entry no longer
  // selected is dropped, so it cannot replace the selected entry's.
  const selectedRef = useRef<string | null>(null);
  // The document as it is now, read when an entry is picked and after each restore.
  const [current, setCurrent] = useState<{ key: string; doc: string | null; error?: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const entry = entries?.find((e) => keyOf(e) === selected) ?? null;
  const opLabels: Record<WriteHistoryEntry['op'], string> = {
    edit: t('history.ops.edit'),
    undo: t('history.ops.undo'),
    restore: t('history.ops.restore'),
    delete: t('history.ops.delete'),
    updateMany: t('history.ops.updateMany'),
    deleteMany: t('history.ops.deleteMany'),
  };

  // Not read is not missing: a failed read must not offer to insert the document again.
  const readCurrent = useCallback(
    (e: WriteHistoryEntry) =>
      readDocument(target, JSON.parse(e.id))
        .then(
          (doc) => ({ key: keyOf(e), doc }),
          (err) => ({ key: keyOf(e), doc: null, error: String(err) })
        )
        .then((read) => {
          if (read.key === selectedRef.current) setCurrent(read);
        }),
    [target]
  );

  const reload = useCallback(
    async (pick: WriteHistoryEntry | null) => {
      try {
        setEntries(await loadWriteHistory(target.connectionName, target.db, target.collection));
        setLoadError(null);
      } catch (err) {
        setLoadError(String(err));
      }
      if (pick?.doc) await readCurrent(pick);
    },
    [target, readCurrent]
  );

  useEffect(() => {
    void reload(null);
  }, [reload]);

  const pick = (e: WriteHistoryEntry) => {
    setSelected(keyOf(e));
    selectedRef.current = keyOf(e);
    setCurrent(null);
    if (e.doc) void readCurrent(e);
  };

  const shown = entry && current?.key === keyOf(entry) ? current : null;
  const plan = useMemo(
    () => (entry?.doc && shown && shown.error === undefined ? planRestore(entry.doc, shown.doc) : null),
    [entry, shown]
  );

  const note = !entry
    ? null
    : !entry.doc
      ? entry.op === 'restore'
        ? t('history.notes.wasMissing')
        : t('history.notes.notRecorded')
      : shown?.error !== undefined
        ? t('history.notes.readFailed', { detail: shown.error })
        : plan?.kind === 'same'
        ? t('history.notes.same')
        : plan?.kind === 'unguarded'
          ? t('history.notes.unguarded')
          : null;

  const restore = async () => {
    if (!entry || !plan) return;
    setBusy(true);
    try {
      await onRestore(entry, plan);
      await reload(entry);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DraggableDialogContent
        resetKey={`${target.connectionId}/${target.db}/${target.collection}`}
        defaultWidth={1100}
        defaultHeight={640}
        minWidth={720}
        minHeight={360}
        hideClose
        className="flex min-h-0 flex-col gap-0 p-0"
        data-testid="collection-history"
      >
        <DialogHeader
          data-dialog-drag-handle
          className="flex cursor-grab flex-row items-center justify-between border-b border-border px-4 py-3 active:cursor-grabbing"
        >
          <DialogTitle className="flex items-center gap-2 text-sm">
            <History size={14} className="text-primary" />
            {t('history.title', { collection: target.collection })}
          </DialogTitle>
          <Button type="button" variant="ghost" size="icon" className="h-7 w-7" onClick={onClose} aria-label={t('history.close')}>
            <X size={13} />
          </Button>
        </DialogHeader>

        <div className="flex min-h-0 flex-1">
          <div className="flex w-80 shrink-0 flex-col overflow-auto border-r border-border">
            {loadError && <div className="p-4 text-sm text-destructive">{t('history.loadFailed', { detail: loadError })}</div>}
            {entries?.length === 0 && <div className="p-4 text-sm text-muted-foreground">{t('history.empty')}</div>}
            {entries?.map((e) => (
              <button
                key={keyOf(e)}
                type="button"
                data-testid="history-entry"
                onClick={() => pick(e)}
                className={cn(
                  'flex flex-col items-start gap-0.5 border-b border-border/50 px-3 py-2 text-left text-xs hover:bg-accent',
                  keyOf(e) === selected && 'bg-accent'
                )}
              >
                <span className="flex w-full justify-between gap-2">
                  <span className="font-semibold">{opLabels[e.op]}</span>
                  <span className="text-muted-foreground">{new Date(e.at).toLocaleString()}</span>
                </span>
                <span className="w-full truncate font-mono text-muted-foreground">
                  {e.filter !== undefined ? e.filter : docToShell(JSON.parse(e.id))}
                </span>
              </button>
            ))}
          </div>

          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
            {entry?.doc && shown && shown.error === undefined && (
              <DocumentDiffView
                left={parse(shown.doc)}
                right={parse(entry.doc)}
                leftLabel={shown.doc === null ? t('history.labels.currentMissing') : t('history.labels.current')}
                rightLabel={t('history.labels.version')}
              />
            )}
            {entry && (
              <div className="flex items-center justify-end gap-3 border-t border-border px-4 py-2">
                {note && (
                  <span className="mr-auto text-xs text-muted-foreground" data-testid="history-restore-note">
                    {note}
                  </span>
                )}
                {entry.doc && (
                  <Button
                    type="button"
                    size="sm"
                    data-testid="history-restore"
                    disabled={busy || !plan || plan.kind === 'same' || plan.kind === 'unguarded'}
                    onClick={() => void restore()}
                  >
                    <RotateCcw size={13} />
                    {t('history.restore')}
                  </Button>
                )}
              </div>
            )}
          </div>
        </div>

        <div className="border-t border-border px-4 py-2 text-xs text-muted-foreground">{t('history.footer')}</div>
      </DraggableDialogContent>
    </Dialog>
  );
};
