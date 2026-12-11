import { invoke } from '@tauri-apps/api/core';
import { isEjsonWrapper } from './bsonDisplay';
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

/** What `update_document` and `delete_document` return: how many documents
 *  changed, and the one the write replaced, in `readDocument`'s form. */
export interface DocumentWrite {
  count: number;
  before: string | null;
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

type Doc = Record<string, unknown>;
const isDocument = (v: unknown): v is Doc =>
  v !== null && typeof v === 'object' && !Array.isArray(v) && !isEjsonWrapper(v as Doc);

// The $type alias of each canonical number wrapper.
const NUMBER_TYPES: Record<string, string> = { $numberInt: 'int', $numberLong: 'long', $numberDouble: 'double', $numberDecimal: 'decimal' };

/**
 * The sub-documents `stored` has that `current` lacks, by path. The update
 * writes each whole, so each must still be missing: Undo's guard checks such
 * a parent field by field (a projection may have hidden the rest), which would
 * let a field put under it since be overwritten. `current` is the whole
 * document, so here the parent itself is checked.
 */
function missingParents(current: Doc, stored: Doc, prefix = ''): string[] {
  return Object.keys(stored).flatMap((key) =>
    !Object.hasOwn(current, key)
      ? isDocument(stored[key]) ? [prefix + key] : []
      : isDocument(current[key]) && isDocument(stored[key])
        ? missingParents(current[key] as Doc, stored[key] as Doc, `${prefix}${key}.`)
        : []
  );
}

/**
 * How to put `stored` back, given the document as it is now. The write is the
 * field-level update an edit makes, guarded as Undo's is: it applies only while
 * every value it changes still holds what `current` shows, so a change made
 * since the diff was shown leaves it matching nothing.
 */
export function planRestore(stored: string, current: string | null): RestorePlan {
  if (current === null) return { kind: 'insert', document: stored };
  // Both as `read_document` wrote them, which the backend parses back with
  // their types: through JavaScript numbers, a whole Double (2.0) would be
  // written as an Int32. Large Int64s already come as $numberLong.
  const original = current;
  const edited = stored;
  const condition = undoCondition(JSON.parse(original), JSON.parse(edited));
  if (condition === null) return { kind: 'unguarded' };
  for (const path of missingParents(JSON.parse(original), JSON.parse(edited))) {
    for (const key of Object.keys(condition)) if (key.startsWith(`${path}.`)) delete condition[key];
    condition[path] = { $exists: false };
  }
  // $eq finds 2 and 2.0 equal, so a number's guard also holds its type, which
  // the canonical JSON spells out. Numbers inside an array guarded whole are
  // compared by value only.
  for (const guard of Object.values(condition) as Doc[]) {
    const eq = guard.$eq;
    const wrapper = eq !== null && typeof eq === 'object' && !Array.isArray(eq) ? Object.keys(eq) : [];
    if (wrapper.length === 1 && NUMBER_TYPES[wrapper[0]]) guard.$type = NUMBER_TYPES[wrapper[0]];
  }
  // Nothing to guard is nothing that differs, whatever order the fields are in.
  return Object.keys(condition).length === 0 ? { kind: 'same' } : { kind: 'update', original, edited, condition };
}
