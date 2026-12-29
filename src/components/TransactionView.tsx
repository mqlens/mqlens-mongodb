import React, { useEffect, useId, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { AlertCircle, CheckCircle2, Loader2, Plus, Trash2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { useDialogs } from './dialogs/DialogProvider';
import type { CollectionInfo } from './Sidebar';
import { parseShellJson, shellToEjson } from '../lib/shellDoc';
import { useTransactionDraft, type OpType, type QueuedOp, type TransactionResult } from '../lib/transactionDrafts';
import { confirmByTypedName } from '../lib/typedNameConfirm';

interface TransactionViewProps {
  tabId: string;
  connectionId: string;
  databaseName: string;
  connectionMode?: 'normal' | 'read_only' | 'confirm_destructive';
}

const TEXTS: Record<OpType, ('document' | 'filter' | 'update')[]> = {
  insert: ['document'],
  update: ['filter', 'update'],
  delete: ['filter'],
};
const PLACEHOLDERS = { document: '{ qty: 5 }', filter: '{ _id: ObjectId("…") }', update: '{ $set: { active: true } }' };
const LEADING_COMMENTS = /^(?:\s|\/\/.*|\/\*[\s\S]*?\*\/)*/;
const fieldClass =
  'rounded-md border border-input bg-background px-2 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring';

/**
 * Queue writes, then test or commit them as one transaction (#213). The whole
 * queue goes in one call that ends its transaction, so none is left open while
 * the user thinks.
 */
export const TransactionView: React.FC<TransactionViewProps> = ({ tabId, connectionId, databaseName, connectionMode }) => {
  const { t } = useTranslation('admin');
  const { confirm, prompt } = useDialogs();
  const listId = useId();
  const [collections, setCollections] = useState<string[]>([]);
  const [{ ops, running, result, error }, patch] = useTransactionDraft(tabId);

  useEffect(() => {
    let live = true;
    // Only suggestions: a name can be typed without them.
    invoke<CollectionInfo[]>('list_collections', { id: connectionId, db: databaseName }).then(
      (list) => live && setCollections(list.filter((c) => c.type === 'collection').map((c) => c.name)),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [connectionId, databaseName]);

  // An outcome describes the queue that ran, so any edit clears it.
  const change = (next: QueuedOp[]) => patch({ ops: next, result: undefined, error: undefined });
  const edit = (key: number, fields: Partial<QueuedOp>) => change(ops.map((op) => (op.key === key ? { ...op, ...fields } : op)));
  const add = () =>
    change([
      ...ops,
      { key: (ops.at(-1)?.key ?? 0) + 1, type: 'insert', database: databaseName, collection: ops.at(-1)?.collection ?? '', document: '', filter: '', update: '', many: false },
    ]);
  const ready = ops.length > 0 && ops.every((op) => op.database.trim() && op.collection.trim() && TEXTS[op.type].every((name) => op[name].trim()));

  /** Shell text as Extended JSON. It has to open with a brace: a comment or other text can read as `{}`, which matches everything. */
  const toEjson = (text: string, orPipeline: boolean) => {
    let value: unknown;
    let sent: string;
    try {
      // JSON goes as typed, so 1.0 stays a double and a long integer keeps its digits.
      sent = shellToEjson(text);
      value = JSON.parse(sent);
    } catch {
      value = parseShellJson(text);
      sent = JSON.stringify(value);
    }
    const start = text.replace(LEADING_COMMENTS, '')[0];
    if (!(start === '{' || start === '[') || typeof value !== 'object' || value === null || (Array.isArray(value) && !orPipeline)) {
      throw new Error(t('documents:editModal.errors.mustBeObject'));
    }
    return sent;
  };

  const run = async (commit: boolean) => {
    patch({ result: undefined, error: undefined });
    let sent: Record<string, unknown>[];
    try {
      sent = ops.map((op, i) => {
        try {
          return {
            type: op.type,
            database: op.database.trim(),
            collection: op.collection.trim(),
            ...Object.fromEntries(TEXTS[op.type].map((name) => [name, toEjson(op[name], name === 'update')])),
            ...(op.type !== 'insert' && { many: op.many }),
          };
        } catch (e) {
          throw new Error(t('transactionView.unreadable', { number: i + 1, message: e instanceof Error ? e.message : String(e) }));
        }
      });
    } catch (e) {
      patch({ error: (e as Error).message });
      return;
    }
    const many = ops.filter((op) => op.type !== 'insert' && op.many);
    let confirmed = false;
    if (commit && many.length > 0) {
      const title = t('transactionView.confirmTitle');
      const message = [t('transactionView.confirmMany', { count: many.length }), ...new Set(many.map((op) => `${op.database.trim()}.${op.collection.trim()}`))].join('\n');
      confirmed =
        connectionMode === 'confirm_destructive'
          ? await confirmByTypedName(
              prompt,
              { title, kind: 'database', expectedName: databaseName, message: `${message} ${t('common:typedNameConfirm.messageDatabase')}`, destructive: true, confirmLabel: t('transactionView.commit') },
              t,
            )
          : await confirm({ title, message, confirmLabel: t('transactionView.commit'), destructive: true });
      if (!confirmed) return;
    }
    patch({ running: true });
    try {
      const done = await invoke<TransactionResult>('run_transaction', { id: connectionId, ops: sent, commit, confirmed });
      patch({ running: false, result: done, ...(done.committed && { ops: [] }) });
    } catch (e) {
      patch({ running: false, error: String(e) });
    }
  };

  const failedAt = result?.failed?.index;
  const problem = error ?? (failedAt !== undefined ? t('transactionView.rolledBack', { number: failedAt + 1 }) : undefined);

  return (
    <div className="flex h-full flex-col" data-testid="transaction-view">
      <div className="flex items-center gap-2 border-b border-border px-4 py-2">
        <p className="min-w-0 flex-1 text-xs text-muted-foreground">{t('transactionView.hint')}</p>
        <Button variant="outline" size="sm" disabled={!ready || running} onClick={() => void run(false)} title={t('transactionView.testHint')}>
          {t('transactionView.test')}
        </Button>
        <Button size="sm" disabled={!ready || running} onClick={() => void run(true)}>
          {running && <Loader2 size={13} className="animate-spin" />}
          {t('transactionView.commit')}
        </Button>
      </div>
      <fieldset disabled={running} className="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-4">
        {problem && (
          <div role="alert" className="flex items-start gap-2 rounded-md border border-destructive/40 p-2 text-xs text-destructive">
            <AlertCircle size={13} className="mt-0.5 shrink-0" /> {problem}
          </div>
        )}
        {result && !result.failed && (
          <div role="status" className="flex items-start gap-2 rounded-md border border-border p-2 text-xs text-foreground">
            <CheckCircle2 size={13} className="mt-0.5 shrink-0 text-success" />
            {result.committed ? t('transactionView.committed', { count: result.results.length }) : t('transactionView.tested')}
          </div>
        )}
        <datalist id={listId}>
          {collections.map((name) => (
            <option key={name} value={name} />
          ))}
        </datalist>
        {ops.map((op, i) => (
          <div
            key={op.key}
            data-testid={`transaction-op-${i}`}
            className={`flex flex-col gap-2 rounded-md border p-3 ${failedAt === i ? 'border-destructive' : 'border-border'}`}
          >
            <div className="flex flex-wrap items-center gap-2">
              <span className="w-5 text-xs text-muted-foreground">{i + 1}</span>
              <select
                aria-label={t('transactionView.operation')}
                value={op.type}
                onChange={(e) => edit(op.key, { type: e.target.value as OpType })}
                className={`h-7 ${fieldClass}`}
              >
                <option value="insert">{t('transactionView.insert')}</option>
                <option value="update">{t('transactionView.update')}</option>
                <option value="delete">{t('transactionView.delete')}</option>
              </select>
              <input
                aria-label={t('transactionView.database')}
                value={op.database}
                onChange={(e) => edit(op.key, { database: e.target.value })}
                className={`h-7 w-36 font-mono ${fieldClass}`}
              />
              <input
                aria-label={t('transactionView.collection')}
                placeholder={t('transactionView.collection')}
                list={op.database === databaseName ? listId : undefined}
                value={op.collection}
                onChange={(e) => edit(op.key, { collection: e.target.value })}
                className={`h-7 w-44 font-mono ${fieldClass}`}
              />
              {op.type !== 'insert' && (
                <label className="flex items-center gap-1.5 text-xs">
                  <input type="checkbox" checked={op.many} onChange={(e) => edit(op.key, { many: e.target.checked })} />
                  {t('transactionView.many')}
                </label>
              )}
              <Button
                variant="ghost"
                size="icon"
                className="ml-auto h-7 w-7"
                aria-label={t('transactionView.remove')}
                onClick={() => change(ops.filter((other) => other.key !== op.key))}
              >
                <Trash2 size={13} />
              </Button>
            </div>
            {TEXTS[op.type].map((name) => (
              <label key={name} className="flex flex-col gap-1 text-[11px] text-muted-foreground">
                {t(`transactionView.${name}`)}
                <textarea
                  aria-label={t(`transactionView.${name}`)}
                  value={op[name]}
                  onChange={(e) => edit(op.key, { [name]: e.target.value })}
                  placeholder={PLACEHOLDERS[name]}
                  rows={name === 'document' ? 4 : 2}
                  spellCheck={false}
                  className={`w-full resize-y py-1.5 font-mono text-foreground ${fieldClass}`}
                />
              </label>
            ))}
            {result?.results[i] && <p className="text-xs text-muted-foreground">{t('transactionView.result', { ...result.results[i] })}</p>}
            {failedAt === i && <p className="text-xs text-destructive">{result?.failed?.error}</p>}
          </div>
        ))}
        <Button variant="outline" size="sm" className="self-start" onClick={add}>
          <Plus size={13} /> {t('transactionView.add')}
        </Button>
      </fieldset>
    </div>
  );
};
