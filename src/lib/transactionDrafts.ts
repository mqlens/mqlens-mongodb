import { useSyncExternalStore } from 'react';

// A transaction tab's queue (#213), held outside its component: a tab out of
// sight is unmounted, and one moved to another pane is mounted anew. A run is
// held here too, so a commit that ends meanwhile still empties the queue.

export type OpType = 'insert' | 'update' | 'delete';
export interface QueuedOp {
  key: number;
  type: OpType;
  database: string;
  collection: string;
  document: string;
  filter: string;
  update: string;
  many: boolean;
}
export interface TransactionResult {
  committed: boolean;
  results: { matched: number; changed: number }[];
  failed: { index: number; error: string } | null;
}
interface Draft {
  ops: QueuedOp[];
  running: boolean;
  result?: TransactionResult;
  error?: string;
}

function createStore() {
  let draft: Draft = { ops: [], running: false };
  const listeners = new Set<() => void>();
  return {
    get: () => draft,
    patch: (next: Partial<Draft>) => {
      draft = { ...draft, ...next };
      listeners.forEach((listener) => listener());
    },
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
  };
}

const stores = new Map<string, ReturnType<typeof createStore>>();

export function useTransactionDraft(tabId: string): [Draft, (next: Partial<Draft>) => void] {
  let store = stores.get(tabId);
  if (!store) stores.set(tabId, (store = createStore()));
  return [useSyncExternalStore(store.subscribe, store.get), store.patch];
}

/** Follows a tab to its new id. */
export function renameTransactionDraft(oldId: string, newId: string): void {
  const store = stores.get(oldId);
  if (!store) return;
  stores.delete(oldId);
  stores.set(newId, store);
}

/** After a rename, what these tabs have queued for the old name goes to the new one: an insert would create the old one again. */
export function retargetQueues(tabIds: string[], from: { database: string; collection?: string }, to: string): void {
  const moved = (op: QueuedOp) => op.database.trim() === from.database && (from.collection === undefined || op.collection.trim() === from.collection);
  const field = from.collection === undefined ? 'database' : 'collection';
  for (const id of tabIds) {
    const store = stores.get(id);
    store?.patch({ ops: store.get().ops.map((op) => (moved(op) ? { ...op, [field]: to } : op)) });
  }
}

/** Whether a tab holds writes that are not committed. Another window would start with an empty queue. */
export const hasQueuedOps = (tabId: string): boolean => (stores.get(tabId)?.get().ops.length ?? 0) > 0;

/** Drops the drafts of tabs that are no longer open. */
export function keepTransactionDrafts(tabIds: string[]): void {
  const open = new Set(tabIds);
  for (const id of stores.keys()) if (!open.has(id)) stores.delete(id);
}
