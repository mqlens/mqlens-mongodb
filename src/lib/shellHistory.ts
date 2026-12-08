import { invoke } from '@tauri-apps/api/core';

/**
 * What a mongosh shell tab has run, per connection, newest first. Kept by the
 * backend in shell_history.json (`queries.rs`), as query history is.
 */
export interface ShellHistoryEntry {
  text: string;
  db: string;
  ranAt: string;
}

// Anything that could carry a password, anywhere in the text: a createUser's
// pwd can sit lines below the call. mongosh leaves the same commands out of its
// own history, and every connect() or Mongo() call, which can take the
// credentials as separate arguments. A URI with an @ later on its line is
// skipped whatever its password holds: quotes, slashes or spaces. Over-matching
// only costs a history entry.
const SENSITIVE =
  /\b(auth|createUser|updateUser|changeUserPassword|passwordPrompt|pwd|password)\b|\b(connect|Mongo)\s*\(|:\/\/[^\n@]*@/i;

/**
 * Where Up/Down recall stands: `index` into the history (-1 = not recalling),
 * the text it put in the editor, and the editor's text before the first Up.
 */
export interface Recall {
  index: number;
  shown: string;
  draft: string;
}

export const NO_RECALL: Recall = { index: -1, shown: '', draft: '' };

/** One Up or Down. Null when there is nowhere to go, so the key moves the cursor as usual. */
export function recallStep(recall: Recall, key: 'up' | 'down', history: string[], current: string): Recall | null {
  // Text edited since it was recalled is a new draft.
  const from = recall.index >= 0 && current !== recall.shown ? NO_RECALL : recall;
  const draft = from.index < 0 ? current : from.draft;
  const index = from.index + (key === 'up' ? 1 : -1);
  if (index < -1 || index >= history.length) return null;
  return { index, shown: index < 0 ? draft : history[index], draft };
}

const lf = (text: string) => text.replace(/\r\n/g, '\n');

/**
 * Keep recalling from the same entry when the list is reloaded: another shell
 * may have recorded a run in front of it. The editor's text can have CRLF line
 * ends where the stored text has LF.
 */
export function remapRecall(recall: Recall, history: string[]): Recall {
  if (recall.index < 0) return recall;
  const index = history.findIndex((text) => lf(text) === lf(recall.shown));
  return index < 0 ? NO_RECALL : { ...recall, index };
}

export async function loadShellHistory(connectionName: string): Promise<ShellHistoryEntry[]> {
  return invoke<ShellHistoryEntry[]>('load_shell_history', { connectionName });
}

/**
 * Record a run, unless it might hold a secret. A connection with no name keeps
 * nothing: the URI is the only other key, and it can carry credentials.
 */
export async function recordShellHistory(connectionName: string, text: string, db: string): Promise<void> {
  if (!connectionName || SENSITIVE.test(text)) return;
  await invoke('record_shell_history', {
    connectionName,
    entry: { text, db, ranAt: new Date().toISOString() },
  });
}
