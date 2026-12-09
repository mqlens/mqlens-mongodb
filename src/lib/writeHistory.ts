import { invoke } from '@tauri-apps/api/core';
import { docToShell, shellToEjson } from './shellDoc';
import { undoCondition } from './undoEdit';

/**
 * A document write MQLens made, newest first per collection, kept by the
 * backend in write_history/ (`queries.rs`), as shell history is.
 *
 * - `edit`, `undo`, `restore`, `delete`: `id` is the `_id` as JSON, and `doc`
 *   the whole document just before the write, as `read_document` returned
 *   it. A `restore` that re-inserted a document had none.
 * - `updateMany`, `deleteMany`: no before-images, which could be any number of
 *   documents. `filter` says what the write matched.
 */
export type WriteOp = 'edit' | 'undo' | 'restore' | 'delete' | 'updateMany' | 'deleteMany';

export interface WriteHistoryEntry {
  op: WriteOp;
  id: string;
  doc: string | null;
  filter?: string;
  at: string;
}

export interface Namespace {
  connectionId: string;
  db: string;
  collection: string;
}

export async function loadWriteHistory(connectionName: string, db: string, collection: string): Promise<WriteHistoryEntry[]> {
  return invoke<WriteHistoryEntry[]>('load_write_history', { connectionName, db, collection });
}

/**
 * Best effort: the write it describes has landed, and losing its entry must not
 * fail it. A connection with no name keeps nothing: the URI is the only other
 * key, and it can carry credentials.
 */
export async function recordWriteHistory(
  connectionName: string,
  db: string,
  collection: string,
  entry: Omit<WriteHistoryEntry, 'at'>
): Promise<void> {
  if (!connectionName) return;
  try {
    await invoke('record_write_history', { connectionName, db, collection, entry: { ...entry, at: new Date().toISOString() } });
  } catch {
    /* best effort */
  }
}

/** The whole document with this `_id`, whatever projection a tab shows; null when it is not there. */
export async function readDocument(ns: Namespace, id: unknown): Promise<string | null> {
  return invoke<string | null>('read_document', {
    id: ns.connectionId,
    database: ns.db,
    collection: ns.collection,
    filter: JSON.stringify({ _id: id }),
  });
}

export type RestorePlan =
  | { kind: 'insert'; document: string }
  | { kind: 'update'; original: string; edited: string; condition: Record<string, unknown> }
  | { kind: 'same' }
  | { kind: 'unguarded' };

// Both sides through the same conversion, so unchanged values read the same.
const ejson = (doc: string) => shellToEjson(docToShell(JSON.parse(doc)));

/**
 * How to put `stored` back, given the document as it is now. The write is the
 * field-level update an edit makes, guarded as Undo's is: it applies only while
 * every value it changes still holds what `current` shows, so a change made
 * since the diff was shown leaves it matching nothing.
 */
export function planRestore(stored: string, current: string | null): RestorePlan {
  if (current === null) return { kind: 'insert', document: stored };
  const original = ejson(current);
  const edited = ejson(stored);
  const condition = undoCondition(JSON.parse(original), JSON.parse(edited));
  if (condition === null) return { kind: 'unguarded' };
  // Nothing to guard is nothing that differs, whatever order the fields are in.
  return Object.keys(condition).length === 0 ? { kind: 'same' } : { kind: 'update', original, edited, condition };
}
