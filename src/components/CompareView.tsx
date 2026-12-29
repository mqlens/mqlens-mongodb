import React, { useEffect, useId, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Binary, deserialize } from 'bson';
import { AlertCircle, CheckCircle2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { useDialogs } from './dialogs/DialogProvider';
import { DocumentDiffModal } from './DocumentDiffModal';
import type { CollectionInfo } from './Sidebar';
import type { ExportTaskInfo } from './TaskManager';
import { docToShell, parseQueryObject } from '../lib/shellDoc';
import { confirmByTypedName } from '../lib/typedNameConfirm';

interface CompareViewProps {
  connectionId: string;
  database: string;
  collection: string;
  /** Connections that can take part, this one included. */
  connections: { id: string; name: string; mode?: 'normal' | 'read_only' | 'confirm_destructive' }[];
  tasks: ExportTaskInfo[];
  onTaskStarted: (task: ExportTaskInfo) => void;
  onCancel: (taskId: string) => void;
  /** Starts a sync, and counts it as a write to `target` until it ends. */
  trackSync: (target: { connectionId: string; db: string; collection: string }, start: () => Promise<ExportTaskInfo>) => Promise<ExportTaskInfo>;
}

type Kind = 'added' | 'changed' | 'removed';
interface Side {
  id: string;
  database: string;
  collection: string;
}
interface Row {
  key: string;
  sourceId: string | null;
  targetId: string | null;
}
interface Page {
  counts: Record<Kind | 'identical', number> & { truncated: boolean };
  rows: Row[];
}
type Doc = Record<string, unknown>;

const PAGE = 100;
const fieldClass =
  'h-7 rounded-md border border-input bg-background px-2 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring';

/**
 * Compares this collection with another and copies the differences over (#212).
 * The backend keeps the comparison and a sync names it, so what is written is
 * what was listed here.
 */
export const CompareView: React.FC<CompareViewProps> = ({ connectionId, database, collection, connections, tasks, onTaskStarted, onCancel, trackSync }) => {
  const { t } = useTranslation('transfer');
  const { confirm, prompt } = useDialogs();
  const listId = useId();
  const other = connections.find((c) => c.id !== connectionId);
  const [target, setTarget] = useState<Side>({ id: other?.id ?? connectionId, database, collection: other ? collection : '' });
  const [key, setKey] = useState('_id');
  const [filter, setFilter] = useState('');
  const [ignore, setIgnore] = useState('');
  const [databases, setDatabases] = useState<string[]>([]);
  const [collections, setCollections] = useState<string[]>([]);
  const [compareId, setCompareId] = useState<string>();
  const [syncId, setSyncId] = useState<string>();
  const [error, setError] = useState<string>();
  const [kind, setKind] = useState<Kind>('changed');
  const [page, setPage] = useState<Page>();
  const [choice, setChoice] = useState({ insert: true, update: true, delete: false });
  const [open, setOpen] = useState<{ left: Doc; right: Doc }>();

  // Only suggestions: a name can be typed without them.
  useEffect(() => {
    let live = true;
    invoke<string[]>('list_databases', { id: target.id }).then((names) => live && setDatabases(names), () => {});
    return () => {
      live = false;
    };
  }, [target.id]);
  useEffect(() => {
    let live = true;
    setCollections([]);
    invoke<CollectionInfo[]>('list_collections', { id: target.id, db: target.database }).then(
      (list) => live && setCollections(list.filter((c) => c.type === 'collection').map((c) => c.name)),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [target.id, target.database]);

  const task = tasks.find((one) => one.id === (syncId ?? compareId));
  const running = task?.status === 'running';
  const compared = !syncId && task?.status === 'completed' ? compareId : undefined;

  const load = async (taskId: string, of: Kind, skip: number) => invoke<Page>('get_comparison', { taskId, kind: of, skip, limit: PAGE });
  useEffect(() => {
    setPage(undefined);
    if (!compared) return;
    let live = true;
    load(compared, kind, 0).then((next) => live && setPage(next), (e) => live && setError(String(e)));
    return () => {
      live = false;
    };
  }, [compared, kind]);

  // A result describes the comparison that ran, so any edit drops it, also one still starting.
  const edits = useRef(0);
  const edited = () => {
    edits.current += 1;
    setCompareId(undefined);
    setSyncId(undefined);
    setError(undefined);
  };
  const aim = (patch: Partial<Side>) => {
    setTarget({ ...target, ...patch });
    edited();
  };

  const compare = async () => {
    edited();
    const asked = edits.current;
    try {
      const started = await invoke<ExportTaskInfo>('start_compare', {
        request: {
          source: { id: connectionId, database, collection },
          target: { id: target.id, database: target.database.trim(), collection: target.collection.trim() },
          key: key.trim(),
          filter: filter.trim() ? JSON.stringify(parseQueryObject(filter)) : null,
          ignore: ignore.split(',').map((path) => path.trim()).filter(Boolean),
        },
      });
      onTaskStarted(started);
      if (asked === edits.current) setCompareId(started.id);
    } catch (e) {
      if (asked === edits.current) setError(e instanceof Error ? e.message : String(e));
    }
  };

  const show = async (row: Row) => {
    const read = async (side: Side, id: string | null): Promise<Doc> => {
      if (!id) return {};
      const text = await invoke<string | null>('read_document', { ...side, filter: `{"_id":${id}}`, asBson: true });
      return text ? deserialize(Binary.createFromBase64(text).buffer, { promoteValues: false, bsonRegExp: true }) : {};
    };
    try {
      const [left, right] = await Promise.all([read({ id: connectionId, database, collection }, row.sourceId), read(target, row.targetId)]);
      setOpen({ left, right });
    } catch (e) {
      setError(String(e));
    }
  };

  const counts = page?.counts;
  const planned = counts && {
    insert: choice.insert ? counts.added : 0,
    update: choice.update ? counts.changed : 0,
    delete: choice.delete ? counts.removed : 0,
  };
  const sync = async () => {
    if (!compared || !planned) return;
    const to = connections.find((c) => c.id === target.id);
    const title = t('compareView.confirmTitle');
    const message = [
      t('compareView.confirm', { ...planned, collection: `${target.database}.${target.collection}`, connection: to?.name ?? '' }),
      ...(planned.insert > 0 && ignore.trim() ? [t('compareView.insertWhole', { fields: ignore.trim() })] : []),
    ].join(' ');
    const typed = planned.delete > 0 || (planned.update > 0 && to?.mode === 'confirm_destructive');
    const agreed = typed
      ? await confirmByTypedName(
          prompt,
          { title, kind: 'collection', expectedName: target.collection, message: `${message} ${t('common:typedNameConfirm.messageCollection')}`, destructive: true, confirmLabel: t('compareView.sync') },
          t,
        )
      : await confirm({ title, message, confirmLabel: t('compareView.sync') });
    if (!agreed) return;
    try {
      const started = await trackSync({ connectionId: target.id, db: target.database.trim(), collection: target.collection.trim() }, () =>
        invoke<ExportTaskInfo>('start_sync', { taskId: compared, choice, confirmed: typed }),
      );
      onTaskStarted(started);
      setSyncId(started.id);
    } catch (e) {
      setError(String(e));
    }
  };

  const problem = error ?? (task?.status === 'failed' ? task.error : undefined);
  const kinds: { kind: Kind; label: string }[] = counts
    ? [
        { kind: 'added', label: t('compareView.added', { count: counts.added }) },
        { kind: 'changed', label: t('compareView.changed', { count: counts.changed }) },
        { kind: 'removed', label: t('compareView.removed', { count: counts.removed }) },
      ]
    : [];
  const choices = [
    { field: 'insert' as const, label: t('compareView.insert') },
    { field: 'update' as const, label: t('compareView.update') },
    { field: 'delete' as const, label: t('compareView.delete') },
  ];

  return (
    <div className="flex h-full flex-col gap-3 overflow-auto p-4 text-xs" data-testid="compare-view">
      <p className="text-muted-foreground">{t('compareView.hint', { source: `${database}.${collection}` })}</p>
      <fieldset disabled={running} className="flex flex-wrap items-end gap-3">
        <label className="flex flex-col gap-1">
          {t('compareView.connection')}
          <select value={target.id} onChange={(e) => aim({ id: e.target.value })} className={`${fieldClass} w-44`}>
            {connections.map((c) => (
              <option key={c.id} value={c.id}>{c.name}</option>
            ))}
          </select>
        </label>
        <label className="flex flex-col gap-1">
          {t('compareView.database')}
          <input list={`${listId}-db`} value={target.database} onChange={(e) => aim({ database: e.target.value })} className={`${fieldClass} w-40 font-mono`} />
        </label>
        <label className="flex flex-col gap-1">
          {t('compareView.collection')}
          <input list={`${listId}-coll`} value={target.collection} onChange={(e) => aim({ collection: e.target.value })} className={`${fieldClass} w-40 font-mono`} />
        </label>
        <label className="flex flex-col gap-1">
          {t('compareView.key')}
          <input value={key} onChange={(e) => { setKey(e.target.value); edited(); }} className={`${fieldClass} w-28 font-mono`} />
        </label>
        <label className="flex flex-col gap-1">
          {t('compareView.filter')}
          <input value={filter} onChange={(e) => { setFilter(e.target.value); edited(); }} className={`${fieldClass} w-56 font-mono`} />
        </label>
        <label className="flex flex-col gap-1">
          {t('compareView.ignore')}
          <input value={ignore} onChange={(e) => { setIgnore(e.target.value); edited(); }} className={`${fieldClass} w-44 font-mono`} />
        </label>
        <Button size="sm" onClick={() => void compare()} disabled={!target.database.trim() || !target.collection.trim() || !key.trim()}>
          {t('compareView.compare')}
        </Button>
        <datalist id={`${listId}-db`}>{databases.map((name) => <option key={name} value={name} />)}</datalist>
        <datalist id={`${listId}-coll`}>{collections.map((name) => <option key={name} value={name} />)}</datalist>
      </fieldset>

      {problem && (
        <div role="alert" className="flex items-start gap-2 rounded-md border border-destructive/40 p-2 text-destructive">
          <AlertCircle size={13} className="mt-0.5 shrink-0" /> {problem}
        </div>
      )}
      {running && (
        <div className="flex items-center gap-3">
          <progress className="w-64" value={task.total ? task.processed : undefined} max={task.total || undefined} />
          <span className="text-muted-foreground">{task.message}</span>
          <Button variant="outline" size="sm" onClick={() => onCancel(task.id)}>{t('compareView.cancel')}</Button>
        </div>
      )}
      {syncId && task && (task.status === 'completed' || task.status === 'cancelled') && (
        <div role="status" className="flex items-start gap-2 rounded-md border border-border p-2">
          <CheckCircle2 size={13} className="mt-0.5 shrink-0 text-success" />
          <div>
            <p>{task.message}</p>
            <p className="text-muted-foreground">{t('compareView.skippedHint')}</p>
            {task.summary?.failed.map((one) => (
              <p key={one.collection} className="font-mono text-destructive">{one.collection}: {one.error}</p>
            ))}
          </div>
        </div>
      )}

      {counts && page && (
        <>
          <div className="flex flex-wrap items-center gap-3 border-b border-border pb-2">
            <div role="tablist" className="flex gap-1">
              {kinds.map((one) => (
                <Button key={one.kind} role="tab" aria-selected={kind === one.kind} size="sm" variant={kind === one.kind ? 'secondary' : 'ghost'} onClick={() => setKind(one.kind)}>
                  {one.label}
                </Button>
              ))}
            </div>
            <span className="text-muted-foreground">{t('compareView.identical', { count: counts.identical })}</span>
            <div className="ml-auto flex items-center gap-3">
              {choices.map(({ field, label }) => (
                <label key={field} className="flex items-center gap-1.5">
                  <input type="checkbox" checked={choice[field]} onChange={(e) => setChoice({ ...choice, [field]: e.target.checked })} />
                  {label}
                </label>
              ))}
              <Button size="sm" onClick={() => void sync()} disabled={!planned || planned.insert + planned.update + planned.delete === 0}>
                {t('compareView.syncButton')}
              </Button>
            </div>
          </div>
          {counts.truncated && <p className="text-warning">{t('compareView.truncated')}</p>}
          <ul className="flex flex-col">
            {page.rows.map((row) => (
              <li key={row.key}>
                <button type="button" onClick={() => void show(row)} className="w-full truncate rounded px-2 py-1 text-left font-mono hover:bg-muted">
                  {docToShell(JSON.parse(row.key))}
                </button>
              </li>
            ))}
          </ul>
          {page.rows.length === 0 && <p className="text-muted-foreground">{t('compareView.none')}</p>}
          {page.rows.length < counts[kind] && page.rows.length % PAGE === 0 && (
            <Button
              variant="outline"
              size="sm"
              className="self-start"
              onClick={() => void load(compared!, kind, page.rows.length).then((next) => setPage((now) => (now === page ? { ...next, rows: [...page.rows, ...next.rows] } : now)), (e) => setError(String(e)))}
            >
              {t('compareView.more')}
            </Button>
          )}
        </>
      )}
      {open && <DocumentDiffModal isOpen bson left={open.left} right={open.right} onClose={() => setOpen(undefined)} />}
    </div>
  );
};
