import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import Editor, { type OnMount } from '@monaco-editor/react';
import { invoke } from '@tauri-apps/api/core';
import { open as openFileDialog, save as saveFileDialog } from '@tauri-apps/plugin-dialog';
import { readTextFile, writeTextFile } from '@tauri-apps/plugin-fs';
import { openUrl } from '@tauri-apps/plugin-opener';
import { AlertCircle, Braces, CornerDownLeft, Eraser, FolderOpen, History, Play, RotateCcw, Save, Sparkles, Square, Terminal } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import {
  loadShellHistory,
  NO_RECALL,
  recallStep,
  recordShellHistory,
  remapRecall,
  type ShellHistoryEntry,
} from '../lib/shellHistory';
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { AIChatPanel, type ChatMessage } from './AIChatPanel';
import { isOidcUri } from './ConnectionManager';
import type { IndexInfo } from './Sidebar';
import { buildRunnableCommand, guardScriptRun, type GeneratedQuery } from '../lib/mongoCommand';
import { DataGrid } from './DataGrid';
import { registerMongoCompletionProvider, setModelMeta, clearModelMeta } from '../lib/monacoMongo';
import { shellCollectionAt } from '../lib/mongoCompletions';
import { fetchSchema, type SchemaMap } from '../lib/useCollectionSchema';
import { useMonacoTheme, useMonacoFontSize } from '../lib/useMonacoTheme';
import { useMonacoValue } from '../lib/useMonacoValue';
import { echoValues, statementAt } from '../lib/shellStatement';
import { attachMonaco } from '../lib/monacoAppTheme';
import { formatShortcut, shortcutById } from '@/lib/shortcuts';
import { windowLabel } from '../workspace/workspaceStore';
import { cn } from '@/lib/utils';
import { ResultsFindBar } from './ResultsFindBar';
import {
  isTextEntryContext,
  registerResultsFindTarget,
  resultsPaneElementForEvent,
} from '../lib/resultsFindShortcut';
import { findMatches, isMatchAt, stepMatch, type FindCell } from '../lib/resultsFind';
import { useTabVisible } from '../workspace/tabVisibility';

type ShellTab = 'console' | 'viewer';

import {
  dropPendingShellStart,
  loadShellSession,
  readShellCommand,
  readShellSession,
  shareShellStart,
  shellSessionEpoch,
  watchShellSession,
  stopShellSessionProcess,
  writeShellCommand,
  writeShellSession,
  type ActiveShellCommand,
  type ShellEntry,
  type ShellSession,
} from '../lib/mongoshSession';

interface AppSettings {
  mongosh_path?: string;
}

interface MongoshSessionInfo {
  session_id: string;
  stdout: string[];
  stderr: string[];
}

interface MongoshCommandOutput {
  stdout: string[];
  stderr: string[];
}

interface MongoShellProps {
  connectionId: string;
  connectionName: string;
  /**
   * Identity for this connection's AI chat history, when it differs from the
   * display name — see AIChatPanel's own `scopeKey`. Without it a shell on an
   * unsaved connection lists and writes a saved profile's shell conversations
   * and treats them as local, so a command generated for that server can be run
   * here (#369 review).
   */
  scopeKey?: string;
  connectionUri: string;
  /** A connection made through an MQLens Server: its shell runs there, so it
   *  needs no URI here. */
  server?: boolean;
  databaseName: string;
  collectionName?: string;
  initialCommand?: string;
  density?: 'roomy' | 'cozy' | 'compact';
  onOpenSettings?: () => void;
  onInstallTools?: () => void;
  /** Bump this (e.g. after a tool install completes) to re-attempt the mongosh session. */
  reconnectSignal?: number;
  /** Identifies this shell across unmounts so its mongosh process and
   *  scrollback survive a tab switch (#240). Without it the shell falls back
   *  to the old behaviour: a session per mount. */
  sessionKey?: string;
}

interface ParsedCall {
  name: string;
  argText: string;
}

// Keys into shell:mongoShell.help — translated at the call site (`help` command
// handler below) rather than here, since this module-level constant can't call
// the useTranslation hook. A blank string renders as a blank line unchanged.
const HELP_LINE_KEYS = [
  'help.title',
  'help.showDbs',
  'help.showCollections',
  'help.useDb',
  '',
  'help.collectionMethodsHeader',
  'help.findSyntax',
  'help.findOneSyntax',
  'help.aggregateSyntax',
  'help.countDocumentsSyntax',
  'help.getIndexesSyntax',
  '',
  'help.jsHeader',
  'help.jsMultiline',
  'help.printjson',
  'help.load',
  '',
  'help.clsClear',
];

const splitCalls = (source: string): { calls: ParsedCall[]; rest: string } => {
  const calls: ParsedCall[] = [];
  let i = 0;
  while (i < source.length) {
    const match = source.slice(i).match(/^\.?([A-Za-z][A-Za-z0-9]*)\(/);
    if (!match) break;
    i += match[0].length;
    let depth = 1;
    let quote: string | null = null;
    const start = i;
    while (i < source.length && depth > 0) {
      const ch = source[i];
      if (quote) {
        if (ch === quote && source[i - 1] !== '\\') quote = null;
      } else if (ch === '"' || ch === "'" || ch === '`') {
        quote = ch;
      } else if (ch === '(' || ch === '[' || ch === '{') {
        depth++;
      } else if (ch === ')' || ch === ']' || ch === '}') {
        depth--;
        if (depth === 0) break;
      }
      i++;
    }
    calls.push({ name: match[1], argText: source.slice(start, i).trim() });
    i++;
  }
  return { calls, rest: source.slice(i) };
};

// Pure, module-scope helper — can't call the useTranslation hook. Every call
// site is inside the component, where the real `t` is in scope, so it's
// threaded through as a required parameter instead; the thrown message ends
// up in a shell `error` entry the user reads, so it must be translated like
// any other visible copy.
const parseLoose = (source: string, fallback: unknown, t: (key: string, opts?: any) => string) => {
  const trimmed = source.trim();
  if (!trimmed) return fallback;
  try {
    return JSON.parse(trimmed);
  } catch {
    try {
      const normalized = trimmed
        .replace(/([{,]\s*)(\$?[A-Za-z_][\w$]*)\s*:/g, '$1"$2":')
        .replace(/'/g, '"')
        .replace(/,(\s*[}\]])/g, '$1');
      return JSON.parse(normalized);
    } catch {
      throw new Error(t('shell:mongoShell.errors.invalidJsonLiteral', { value: trimmed }));
    }
  }
};

const splitArgs = (argText: string) => {
  let depth = 0;
  let quote: string | null = null;
  for (let i = 0; i < argText.length; i++) {
    const ch = argText[i];
    if (quote) {
      if (ch === quote && argText[i - 1] !== '\\') quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '{' || ch === '[' || ch === '(') {
      depth++;
    } else if (ch === '}' || ch === ']' || ch === ')') {
      depth--;
    } else if (ch === ',' && depth === 0) {
      return [argText.slice(0, i), argText.slice(i + 1)];
    }
  }
  return [argText];
};

// mongosh prints with util.inspect, which leaves identifier-like keys bare and
// quotes the rest: `{ 'profile.email': 1 }`, `{ '$**': 1 }`.
const shellKey = (key: string): string =>
  /^[a-zA-Z_][a-zA-Z_0-9]*$/.test(key) ? key : `'${key.replace(/\\/g, '\\\\').replace(/'/g, "\\'")}'`;

const stringifyShellValue = (value: unknown, indent = 0): string => {
  const pad = '  '.repeat(indent);
  const padNext = '  '.repeat(indent + 1);
  if (value === null) return 'null';
  if (value === undefined) return 'undefined';
  if (typeof value === 'string') return `'${value}'`;
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  if (Array.isArray(value)) {
    if (value.length === 0) return '[]';
    return `[\n${value.map((item) => `${padNext}${stringifyShellValue(item, indent + 1)}`).join(',\n')}\n${pad}]`;
  }
  if (typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>);
    if (entries.length === 0) return '{}';
    return `{\n${entries
      .map(([key, val]) => `${padNext}${shellKey(key)}: ${stringifyShellValue(val, indent + 1)}`)
      .join(',\n')}\n${pad}}`;
  }
  return String(value);
};

/**
 * `list_indexes` rows in the shape mongosh prints for `getIndexes()`: `key`
 * holds the parsed key pattern, and `unique`/`sparse` appear only when set.
 * The backend has no index version, so there is no `v`. A key pattern that
 * does not parse is shown as the raw string rather than hidden.
 */
export const toShellIndexes = (indexes: IndexInfo[]) =>
  indexes.map(({ name, keys, unique, sparse }) => {
    let key: unknown = keys;
    try {
      key = JSON.parse(keys);
    } catch {
      // Keep the raw string.
    }
    return { key, name, ...(unique && { unique }), ...(sparse && { sparse }) };
  });

/**
 * A transcript entry as plain text — what the user sees, and what find searches.
 *
 * Every entry kind renders as text, so one flattening covers all of them and
 * the console can reuse the results pane's find machinery rather than growing
 * its own (#357).
 */
export const shellEntryText = (entry: ShellEntry): string => {
  switch (entry.kind) {
    case 'input':
      // Exactly what the row renders: the prompt, a space, the command.
      return `${entry.db}> ${entry.text}`;
    case 'note':
      return entry.text;
    case 'error':
      return entry.message;
    case 'text':
      return entry.lines.join('\n');
    default:
      return stringifyShellValue(entry.value);
  }
};

/**
 * `text` with every occurrence of `query` marked.
 *
 * Occurrences rather than one per entry: `findMatches` counts an entry once,
 * because the entry is what stepping moves between, but a long line of output
 * with the term three times should show all three.
 */
/**
 * `haystack.indexOf(needle)`, case-insensitively, in the haystack's own offsets.
 *
 * Lowercasing the whole string first and reusing those offsets is wrong: for a
 * character whose lowercase form is longer — `İ`.toLowerCase() is two code
 * units — every offset after it is shifted, and the slice taken back out of the
 * original marks the wrong characters. Comparing equal-length slices of the
 * original keeps every offset valid in the string being sliced (#357 review).
 *
 * A run whose case folding changes length therefore does not match here, while
 * `findMatches` (which lowercases whole strings) still counts it. The row
 * highlight covers that gap: a counted match always shows on its row, even when
 * no individual run can be marked.
 */
function caseInsensitiveIndexOf(haystack: string, needle: string, from: number): number {
  const width = needle.length;
  const folded = needle.toLowerCase();
  for (let i = Math.max(0, from); i + width <= haystack.length; i++) {
    if (haystack.slice(i, i + width).toLowerCase() === folded) return i;
  }
  return -1;
}

const MarkedText: React.FC<{ text: string; query: string; active: boolean }> = ({
  text,
  query,
  active,
}) => {
  const needle = query.trim();
  if (needle === '') return <>{text}</>;
  const out: React.ReactNode[] = [];
  let from = 0;
  let key = 0;
  for (;;) {
    const at = caseInsensitiveIndexOf(text, needle, from);
    if (at < 0) break;
    if (at > from) out.push(text.slice(from, at));
    out.push(
      <mark
        key={key++}
        className={cn(
          'rounded-sm bg-transparent p-0 text-inherit',
          active ? 'bg-warning/40 ring-1 ring-inset ring-warning' : 'bg-warning/15'
        )}
      >
        {text.slice(at, at + needle.length)}
      </mark>
    );
    from = at + needle.length;
  }
  if (from < text.length) out.push(text.slice(from));
  return <>{out}</>;
};

const HighlightedValue: React.FC<{ value: unknown; query: string; active: boolean }> = ({
  value,
  query,
  active,
}) => (
  <pre className="m-0 whitespace-pre-wrap font-mono text-xs text-foreground">
    <MarkedText text={stringifyShellValue(value)} query={query} active={active} />
  </pre>
);

const createLogId = () => {
  const alphabet = '0123456789abcdef';
  return Array.from({ length: 24 }, () => alphabet[Math.floor(Math.random() * alphabet.length)]).join('');
};

const extractVersion = (value: unknown) => {
  const text = typeof value === 'string' ? value : '';
  return text.match(/\d+\.\d+\.\d+(?:[-\w.]*)?/)?.[0] || text || 'unavailable';
};

// Reproduces mongosh's own startup banner verbatim (same convention as
// HELP_LINE_KEYS' findSyntax/aggregateSyntax/etc. below: real mongosh output
// is English-only regardless of the host OS locale, so translating this
// would misrepresent what the actual CLI tool prints). Not UI copy — i18n
// out of scope by design, kept as an exempt literal.
const buildStartupLines = (
  logId: string,
  target: string,
  mongodbVersion = 'detecting...',
  mongoshVersion = 'detecting...'
) => [
  `Current Mongosh Log ID: ${logId}`,
  `Connecting to: ${target}`,
  `Using MongoDB: ${mongodbVersion}    Using Mongosh: ${mongoshVersion}`,
  '',
];

export const MongoShell: React.FC<MongoShellProps> = ({
  connectionId,
  connectionName,
  scopeKey,
  connectionUri,
  server = false,
  databaseName,
  collectionName,
  initialCommand,
  density = 'cozy',
  onOpenSettings,
  onInstallTools,
  reconnectSignal,
  sessionKey,
}) => {
  const { t } = useTranslation('shell');
  // Restored transcript/session for this tab, if it survived an unmount (#240).
  const storedSession = sessionKey ? readShellSession(sessionKey) : undefined;
  // Captured once, at mount. Every write below carries it, so if this tab is
  // closed or moved to another window while a command is still running, the
  // completion that lands afterwards is dropped instead of resurrecting a
  // discarded session or overwriting the destination window's newer state.
  const epochRef = useRef(sessionKey ? shellSessionEpoch(sessionKey) : 0);
  const persistSession = (patch: Partial<ShellSession>) => {
    if (sessionKey) writeShellSession(sessionKey, patch, epochRef.current);
  };
  const [currentDb, setCurrentDb] = useState(storedSession?.currentDb || databaseName);
  const startupLogId = useMemo(createLogId, []);
  // Display the connection name in the startup banner, never the URI — the URI
  // can contain credentials (e.g. user:password@host) that must not be logged.
  const connectionTarget = connectionName || connectionUri;
  const defaultCommand = useMemo(
    () => initialCommand || (collectionName ? `db.${collectionName}.find({}).limit(50)` : 'show collections'),
    [collectionName, initialCommand]
  );
  // The saved editor text, unless the shell now opens with another query:
  // App remounts it for that, under the same session.
  const openingCommand = initialCommand ?? '';
  const savedText = (session?: ShellSession) =>
    (session?.editorFor ?? '') === openingCommand ? session?.editorText : undefined;
  const [command, setCommand] = useState(savedText(storedSession) ?? defaultCommand);
  const commandEditor = useMonacoValue(command, setCommand);
  const editorRef = useRef<Parameters<OnMount>[0] | null>(null);

  // What this connection's shells have run (shell_history.json), newest first.
  // Read again after each run and when the list opens, so other tabs' runs show.
  const [history, setHistory] = useState<ShellHistoryEntry[]>([]);
  const historyRef = useRef(history);
  historyRef.current = history;
  const recallRef = useRef(NO_RECALL);
  const historyReads = useRef(0);
  // An unsaved connection can share a saved profile's name: scopeKey tells them apart.
  const historyKey = scopeKey ?? connectionName;
  const refreshHistory = useCallback(() => {
    // Only the latest read lands: an earlier one can resolve after it.
    const read = ++historyReads.current;
    loadShellHistory(historyKey).then(
      (entries) => {
        if (read !== historyReads.current) return;
        const list = entries ?? [];
        // Another shell may have recorded a run in front of the one recalled.
        recallRef.current = remapRecall(recallRef.current, list.map((entry) => entry.text));
        setHistory(list);
      },
      () => undefined,
    );
  }, [historyKey]);
  useEffect(refreshHistory, [refreshHistory]);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [historyFilter, setHistoryFilter] = useState('');
  const shownHistory = history.filter((entry) => entry.text.toLowerCase().includes(historyFilter.toLowerCase()));
  const insertFromHistory = (text: string) => {
    setHistoryOpen(false);
    const editor = editorRef.current;
    editor?.executeEdits('shell-history', [{ range: editor.getSelection()!, text, forceMoveMarkers: true }]);
    editor?.pushUndoStop();
    editor?.focus();
  };

  const monacoTheme = useMonacoTheme();
  const monacoFontSize = useMonacoFontSize(13);
  const [isAIOpen, setIsAIOpenState] = useState(storedSession?.aiOpen ?? false);
  const [aiMessages, setAiMessages] = useState<ChatMessage[]>(storedSession?.aiMessages ?? []);
  const setIsAIOpen = (open: boolean) => {
    setIsAIOpenState(open);
    persistSession({ aiOpen: open });
  };
  const handleAiMessagesChange = (messages: ChatMessage[]) => {
    setAiMessages(messages);
    persistSession({ aiMessages: messages });
  };
  // Which stored conversation this shell tab has open. The transcript lives in
  // the backend chat store; the tab only remembers which one it is looking at.
  // Held in state rather than read from `storedSession`, which is a mount-time
  // snapshot and is empty after a renderer refresh — the tab would then forget
  // which conversation it was on and adopt the collection's most recent.
  const [aiChatId, setAiChatId] = useState<string | undefined>(storedSession?.aiChatId);
  const handleAiChatIdChange = (id: string) => {
    setAiChatId(id);
    persistSession({ aiChatId: id });
  };
  const [pendingDestructive, setPendingDestructive] =
    useState<{ command: string; operation: string } | null>(null);
  // Restored transcript wins over a fresh banner: returning to this tab should
  // look like the session was never interrupted.
  const [entries, setEntries] = useState<ShellEntry[]>(
    // Presence of a stored session, NOT the length of its transcript: `clear`
    // legitimately leaves it empty, and treating that as "nothing stored"
    // resurrected the startup banner on the next tab switch.
    storedSession
      ? storedSession.entries
      : [{ kind: 'text', lines: buildStartupLines(startupLogId, connectionTarget) }]
  );
  const entriesRef = useRef(entries);
  entriesRef.current = entries;
  const [viewer, setViewer] = useState<{ docs: Record<string, any>[]; label: string; ms: number } | null>(null);
  const [tab, setTab] = useState<ShellTab>('console');
  // The command running in this tab's session, if any. Read from the retained
  // session rather than held here, because this component unmounts on a tab
  // switch while the backend carries on: a remounted shell that believed
  // itself idle enabled Run, and the next command queued behind the first on
  // the backend's command lock — with no Stop on screen to end either, and no
  // ceiling on the first, that is a wait with no end (#346 review).
  const [activeCommand, setActiveCommand] = useState<ActiveShellCommand | null>(
    storedSession?.activeCommand ?? null
  );
  const running = activeCommand !== null;
  // Whether the running command is inside mongosh right now. A recognised
  // `find`/`aggregate`/`count` runs through mongosh and then makes a driver
  // call to fill the viewer; Stop only restarts mongosh, so during that second
  // phase it would stop nothing and the result would still land. Stop is
  // offered only while this is true.
  const inMongosh = activeCommand?.phase === 'mongosh';
  const setActive = (next: ActiveShellCommand | null) => {
    setActiveCommand(next);
    persistSession({ activeCommand: next });
  };
  // Progress of the command that started at `since`: its move into the driver
  // phase, a Stop, its end. Written by command identity rather than by this
  // mount's epoch, because the tab may have been renamed underneath a running
  // command — that remounts the shell under a new key and closes this one's
  // epoch, and an epoch-checked completion would be dropped, leaving the
  // renamed shell busy for good.
  const updateCommand = (since: number, patch: Partial<ActiveShellCommand> | null) => {
    setActiveCommand((prev) =>
      prev && prev.since === since ? (patch === null ? null : { ...prev, ...patch }) : prev
    );
    if (sessionKey) writeShellCommand(sessionKey, since, patch);
  };
  // Set by the Stop button just before it restarts the session. The pending
  // `run_mongosh_command` then fails with "session closed", and this is how the
  // catch below tells a stop the user asked for from a session that died on its
  // own — the same rejection, two very different messages. Kept in the session
  // as well as here, because the instance that presses Stop may not be the one
  // that started the command.
  const cancelRequestedRef = useRef(false);
  // Seconds the current command has been running, so a long script reads as
  // "still going" rather than "hung". Measured from when it started rather than
  // from mount, so it survives a remount too.
  const [runningFor, setRunningFor] = useState(0);
  useEffect(() => {
    if (!activeCommand) {
      setRunningFor(0);
      return;
    }
    const since = activeCommand.since;
    const update = () => setRunningFor(Math.max(0, Math.floor((Date.now() - since) / 1000)));
    update();
    const tick = window.setInterval(update, 1000);
    return () => window.clearInterval(tick);
  }, [activeCommand]);
  const [topHeight, setTopHeight] = useState<number | null>(null);
  const [mongoshPath, setMongoshPath] = useState<string | null>(null);
  const [sessionId, setSessionId] = useState<string | null>(storedSession?.sessionId ?? null);
  const [sessionAttempted, setSessionAttempted] = useState(Boolean(storedSession?.sessionId));
  // Why the last start failed, shown for a server shell: no local mongosh
  // setup can fix what went wrong on the server.
  const [startError, setStartError] = useState<string | null>(null);
  // Which retry generation we are already attached for. Seeded to 0 when a
  // session was restored, so the start effect reattaches instead of respawning.
  const attachedNonce = useRef<number | null>(storedSession?.sessionId ? 0 : null);
  /** Counts start attempts, so a completion can tell whether a newer attempt
   *  has already replaced it. See the start effect. */
  const startRunRef = useRef(0);

  // After a hot reload or a window refresh the in-memory cache is empty, but the
  // backend still holds this tab's state and its mongosh child is still running.
  // Pull it back before the start effect can decide there is nothing to attach
  // to and spawn a duplicate.
  const [hydrated, setHydrated] = useState(Boolean(storedSession) || !sessionKey);
  useEffect(() => {
    if (hydrated || !sessionKey) return;
    let alive = true;
    void loadShellSession(sessionKey).then((restored) => {
      if (!alive) return;
      if (restored) {
        setEntries(restored.entries);
        if (restored.currentDb) setCurrentDb(restored.currentDb);
        setAiMessages(restored.aiMessages);
        setIsAIOpenState(restored.aiOpen);
        setAiChatId(restored.aiChatId);
        autoRunRef.current = restored.autoRanCommand;
        const text = savedText(restored);
        if (text !== undefined) setCommand(text);
        if (restored.scriptPath) scriptPathRef.current = restored.scriptPath;
        // A command recorded as running whose caller is not in this renderer:
        // the window was reloaded, or the tab arrived from another window,
        // while a script ran. Its result went to the view it started in. What
        // still matters is that the backend is busy with it — a shell that
        // believed itself idle would queue the next command behind it with no
        // Stop on screen — so show it running, keep Stop available, and wait
        // on the backend to learn when it ends. Nothing else here ever would.
        const orphan = restored.activeCommand;
        if (orphan && orphan.phase === 'mongosh' && restored.sessionId) {
          setActiveCommand(orphan);
          appendEntries([{ kind: 'note', text: t('mongoShell.notes.commandReattached') }]);
          void invoke('await_mongosh_idle', { sessionId: restored.sessionId })
            .catch(() => undefined)
            .then(() => writeShellCommand(sessionKey, orphan.since, null));
        } else if (orphan) {
          // Past mongosh already: the lock is free and there is nothing left to
          // stop or wait for.
          writeShellCommand(sessionKey, orphan.since, null);
        }
        if (restored.sessionId) {
          setSessionId(restored.sessionId);
          setSessionAttempted(true);
          attachedNonce.current = 0;
        }
      }
      setHydrated(true);
    });
    return () => {
      alive = false;
    };
  }, [hydrated, sessionKey]);
  const [retryNonce, setRetryNonce] = useState(0);

  // Restart the session without losing the scrollback: stop the process, note
  // it in the transcript, then let the start effect attach a fresh one. Bumping
  // `retryNonce` is what makes that effect skip its reattach shortcut.
  const [restarting, setRestarting] = useState(false);
  const restartSession = async () => {
    setRestarting(true);
    try {
      if (sessionKey) await stopShellSessionProcess(sessionKey);
      else if (sessionId) await invoke('stop_mongosh_session', { sessionId }).catch(() => undefined);
      setSessionId(null);
      setSessionAttempted(false);
      appendEntries([{ kind: 'note', text: t('mongoShell.notes.sessionRestarting') }]);
      setRetryNonce((n) => n + 1);
    } finally {
      setRestarting(false);
    }
  };

  // Mirror the transcript and current database into the session registry.
  // `sessionId` is deliberately NOT mirrored here: the start path sets it to
  // null before spawning, and persisting that transient null would make a
  // remount think there is nothing to reattach to.
  useEffect(() => {
    if (!sessionKey) return;
    persistSession({ entries, currentDb });
  }, [sessionKey, entries, currentDb]);

  // ...and the other direction: pick up writes made by SOMEONE ELSE. A command
  // that was still running when the user switched away completes against the
  // registry, and that instance has no way to reach this one — so without this
  // its output sat in storage, invisible until the next local append or tab
  // switch. Assigning the same array back is a no-op for React, which is what
  // keeps this from looping against the mirror effect above.
  useEffect(() => {
    if (!sessionKey) return;
    return watchShellSession(sessionKey, (session) => {
      setEntries((prev) => (session.entries === prev ? prev : session.entries));
      entriesRef.current = session.entries;
      if (session.currentDb) setCurrentDb(session.currentDb);
      // The instance that started a command may be unmounted by now; this one
      // still has to show it running, offer Stop, and see it finish.
      setActiveCommand(session.activeCommand ?? null);
    });
  }, [sessionKey]);
  // Guided setup on session failure: a working mongosh found outside the
  // configured path (offered as one click), or null when nothing was found.
  const [detectedMongosh, setDetectedMongosh] = useState<
    { path: string; version: string; source: string } | null
  >(null);
  // Reuses the retry-nonce mechanism above: when a parent-driven reconnect signal
  // changes (e.g. the guided tool-install dialog finished), re-attempt the session
  // the same way the gate's own Retry button does.
  const reconnectSignalRef = useRef(reconnectSignal);
  useEffect(() => {
    if (reconnectSignal !== undefined && reconnectSignal !== reconnectSignalRef.current) {
      reconnectSignalRef.current = reconnectSignal;
      // The signal fires after ANY tool install completes — only re-attempt
      // when no session is attached (failed/not running). A healthy session
      // must not be restarted; that would drop its state mid-work.
      if (sessionId === null) setRetryNonce((n) => n + 1);
    }
    // sessionId is only read when the signal actually changed; including it
    // keeps the read fresh without re-triggering (the ref guard above).
  }, [reconnectSignal, sessionId]);
  const scrollRef = useRef<HTMLDivElement>(null);
  // The console's own content: the find bar and the transcript, and nothing
  // else. It has to reach past the transcript so a second Cmd/Ctrl+F with the
  // caret already in the search box resolves this pane and refocuses the input
  // rather than falling through to the browser — the one flow the find input's
  // routing attribute exists to support.
  //
  // It deliberately stops short of the tab strip above. That is shared chrome:
  // with it inside, a Cmd/Ctrl+F from the Data Viewer tab's trigger resolved to
  // the console, which cannot open a find bar while the viewer is showing, and
  // the router stopped there instead of reaching the DataGrid's own target.
  // This element does not exist at all on the viewer tab, so the grid answers
  // for it (#357 review).
  const consolePaneRef = useRef<HTMLDivElement>(null);

  // Find over the transcript (#357). The console renders every entry — it is
  // not virtualized — so matching against the entry text is matching against
  // exactly what is on screen, and the results pane's machinery carries over
  // unchanged: one match per entry, because the entry is what stepping moves
  // between.
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [activeFind, setActiveFind] = useState(-1);
  const [findFocusToken, setFindFocusToken] = useState(0);
  const activeMatchRef = useRef<HTMLDivElement>(null);

  const findCells: FindCell[] = useMemo(
    () => entries.map((entry, index) => ({ rowIndex: index, text: shellEntryText(entry) })),
    [entries]
  );
  const findMatchList = useMemo(
    () => (findOpen ? findMatches(findCells, findQuery) : []),
    [findOpen, findCells, findQuery]
  );
  const activeFindMatch = activeFind >= 0 ? findMatchList[activeFind] : undefined;
  const matchedRows = useMemo(
    () => new Set(findMatchList.map((m) => m.rowIndex)),
    [findMatchList]
  );
  // The same two states the results grid uses, so a match reads the same in
  // both places — and so the count always corresponds to something visible even
  // when the term straddles the prompt and the command, where no single marked
  // run can carry it (#357 review).
  const rowHighlightClass = (index: number): string | undefined => {
    if (!matchedRows.has(index)) return undefined;
    return isMatchAt(activeFindMatch, index)
      ? 'bg-warning/40 ring-1 ring-inset ring-warning'
      : 'bg-warning/15';
  };

  // A new query starts at its first match rather than keeping an index into a
  // list that no longer exists. A longer list under the SAME query does not:
  // output arriving mid-search that happens to contain the term used to snap
  // the selection back to the first match, moving the user off the one they had
  // stepped to (#357 review). Matches are in transcript order and new output is
  // appended, so the indexes already held stay pointing at the same entries;
  // only the tail is new, and the index is clamped in case entries were cleared.
  const lastFindQuery = useRef(findQuery);
  useEffect(() => {
    const queryChanged = lastFindQuery.current !== findQuery;
    lastFindQuery.current = findQuery;
    if (queryChanged) {
      setActiveFind(findMatchList.length > 0 ? 0 : -1);
      return;
    }
    setActiveFind((current) => {
      if (findMatchList.length === 0) return -1;
      if (current < 0) return 0;
      return Math.min(current, findMatchList.length - 1);
    });
  }, [findQuery, findMatchList.length]);

  // The match the user stepped to has to be on screen to be of any use —
  // including after output arrives underneath it and moves it.
  useEffect(() => {
    activeMatchRef.current?.scrollIntoView({ block: 'nearest' });
    // `tab` too: leaving for the Data Viewer unmounts the console subtree, and
    // coming back builds a fresh transcript scrolled to the top. Nothing else
    // here changes across that, and bottom-pinning stands down while a search
    // has matches, so the status kept naming a match that was off screen
    // (#357 review).
  }, [activeFind, findQuery, entries, tab]);

  const closeFind = useCallback(() => {
    setFindOpen(false);
    setFindQuery('');
    setActiveFind(-1);
  }, []);

  // Registered with the results pane's router so one Cmd/Ctrl+F reaches exactly
  // one pane: a shell and a results grid can be split side by side, and without
  // a shared notion of "which pane is the user in" both would answer.
  useEffect(
    () =>
      registerResultsFindTarget({
        element: () => consolePaneRef.current,
        open: () => {
          setFindOpen(true);
          setFindFocusToken((n) => n + 1);
        },
        // Only the console has a transcript to search; the Data Viewer tab
        // renders a DataGrid, which registers its own.
        canOpenFind: () => tab === 'console',
      }),
    [tab]
  );

  // Cmd/Ctrl+A selects the transcript. The app disables selection globally
  // (`user-select: none` on body), so the console opts back in below and this
  // gives the shortcut something to select — without it the key selected
  // nothing here at all (#357).
  useEffect(() => {
    if (tab !== 'console') return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key !== 'a' && event.key !== 'A') return;
      if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return;
      // Inside the editor or the find box the key means "select what I am
      // typing", which is not ours to answer.
      if (isTextEntryContext(event.target)) return;
      const transcript = scrollRef.current;
      const pane = consolePaneRef.current;
      if (!transcript || !pane) return;
      // The same resolver, and the same element it was registered with, so the
      // two can never disagree about which pane the user is in. The selection
      // itself still covers the transcript alone — the toolbar and find bar are
      // chrome, not output.
      if (resultsPaneElementForEvent(event.target) !== pane) return;
      const selection = window.getSelection();
      if (!selection) return;
      const range = document.createRange();
      range.selectNodeContents(transcript);
      selection.removeAllRanges();
      selection.addRange(range);
      event.preventDefault();
    };
    // Capture, like the find shortcut, so this runs before anything that would
    // otherwise claim the key first.
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, [tab]);
  const wrapRef = useRef<HTMLDivElement>(null);
  const runRef = useRef<(script?: string) => void>(() => {});
  // The script file last opened or saved, offered again by Save. Kept in the
  // tab's session too, since a ref resets when the shell remounts.
  const scriptPathRef = useRef<string | null>(storedSession?.scriptPath ?? null);
  const rememberScriptPath = (path: string) => {
    scriptPathRef.current = path;
    persistSession({ scriptPath: path });
  };
  // Seeded from the tab's session: the opening command must run once per TAB,
  // not once per mount, or switching tabs re-executes it (#240).
  const autoRunRef = useRef(storedSession?.autoRanCommand ?? false);
  // Tracks the latest result docs so the Monaco completion provider (registered
  // once in onMount) can derive field names from the current results.
  const viewerRef = useRef<{ docs: Record<string, any>[] } | null>(null);
  // What the completion provider (registered once in onMount) samples field
  // paths from: the collection a statement names, else the shell's own.
  const schemaScopeRef = useRef({ connectionId, db: currentDb, collection: collectionName });
  schemaScopeRef.current = { connectionId, db: currentDb, collection: collectionName };
  // Collection names for the current db, for `db.<coll>` completions in the shell.
  const collectionsRef = useRef<string[]>([]);
  useEffect(() => {
    let alive = true;
    invoke<Array<{ name: string }>>('list_collections', { id: connectionId, db: currentDb })
      .then((cols) => { if (alive) collectionsRef.current = cols.map((c) => c.name); })
      .catch(() => { if (alive) collectionsRef.current = []; });
    return () => { alive = false; };
  }, [connectionId, currentDb]);

  // The default is read only at mount: App keys this view by tab id and
  // opening command, so a new default (a rename, another command) remounts it.
  // Keep the editor's text in the tab's session, with the script path it
  // belongs to, while this view still owns that session: a rename or a move to
  // another window re-keys it before this view unmounts. Not before hydration,
  // which may bring back a saved text this would overwrite.
  // ponytail: 300ms debounce, so the last 300ms of typing before a rename or
  // move is lost; flush from those paths if that matters.
  const commandRef = useRef(command);
  commandRef.current = command;
  const hydratedRef = useRef(hydrated);
  hydratedRef.current = hydrated;
  useEffect(() => {
    if (!hydrated) return;
    const timer = setTimeout(() => persistSession({ editorText: command, editorFor: openingCommand }), 300);
    return () => clearTimeout(timer);
  }, [command, hydrated]);
  useEffect(() => () => {
    if (hydratedRef.current) persistSession({ editorText: commandRef.current, editorFor: openingCommand });
  }, []);

  useEffect(() => {
    let cancelled = false;

    const updateStartupEntry = (mongodbVersion: string, mongoshVersion: string) => {
      if (cancelled) return;
      changeEntries((prev) => {
        if (prev.length === 0 || prev[0].kind !== 'text') return prev;
        const lines = buildStartupLines(startupLogId, connectionTarget, mongodbVersion, mongoshVersion);
        // Unchanged, as on a fresh mount: no write, so nothing to notify.
        if (prev[0].lines.join('\n') === lines.join('\n')) return prev;
        const next = [...prev];
        next[0] = { kind: 'text', lines };
        return next;
      });
    };

    updateStartupEntry('detecting...', 'detecting...');

    const loadStartupVersions = async () => {
      const [mongodbResult, settingsResult] = await Promise.allSettled([
        invoke<string>('get_mongodb_version', { id: connectionId }),
        invoke<AppSettings>('load_app_settings'),
      ]);

      const mongodbVersion =
        mongodbResult.status === 'fulfilled' ? extractVersion(mongodbResult.value) : 'unavailable';
      const settings = settingsResult.status === 'fulfilled' ? settingsResult.value : { mongosh_path: '' };
      if (!cancelled) setMongoshPath(settings.mongosh_path || '');
      // A server shell's mongosh is the server's, which reports no version;
      // this machine's would be beside the point.
      const mongoshResult = server
        ? 'on MQLens Server'
        : await invoke<string>('test_mongosh_path', {
            path: settings.mongosh_path || '',
          }).then(
            (value) => extractVersion(value),
            () => 'unavailable'
          );

      updateStartupEntry(mongodbVersion, mongoshResult);
    };

    loadStartupVersions();

    return () => {
      cancelled = true;
    };
  }, [connectionId, connectionTarget, server, startupLogId, retryNonce]);

  // Appends that must land even if the tab was switched away mid-command.
  // While mounted, setEntries drives the mirror effect as usual; once unmounted
  // that effect is gone, so the transcript is written straight to the tab's
  // session — otherwise the command runs, the backend answers, and the output
  // is discarded because there is no component left to hold it.
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const changeEntries = (update: (current: ShellEntry[]) => ShellEntry[]) => {
    if (!sessionKey) {
      // No tab identity: this instance's state is the only transcript there is.
      if (mountedRef.current) {
        setEntries((prev) => {
          const next = update(prev);
          entriesRef.current = next;
          return next;
        });
      }
      return;
    }
    // Change the REGISTRY, mounted or not. A slow command can still be
    // running when the tab is switched away and back, leaving two MongoShell
    // instances alive with two independent `entriesRef`s. Basing either one on
    // its own snapshot means the later completion silently drops whatever the
    // other appended — and doing it only off-screen is not enough: when the old
    // command finishes after the remount, the mounted instance's next append
    // (and the mirror effect behind it) would overwrite the registry with a
    // `prev` that never saw that output.
    //
    // Every change goes this way, not only appends. One made with `setEntries`
    // alone is not in the registry until the mirror effect runs, and any write
    // landing before then notifies the watcher with the stored transcript,
    // which replaces the change before it is ever saved: `cls` was undone by
    // its own command's completion, and the banner kept saying "detecting...".
    const base = readShellSession(sessionKey)?.entries ?? entriesRef.current;
    const next = update(base);
    if (next === base) return;
    entriesRef.current = next;
    // Also show it here, so the visible console reflects everything the tab has
    // accumulated rather than only what this instance witnessed.
    if (mountedRef.current) setEntries(next);
    persistSession({ entries: next });
  };
  const appendEntries = (added: ShellEntry[]) => {
    if (added.length === 0) return;
    changeEntries((current) => [...current, ...added]);
  };
  const clearTranscript = () => changeEntries(() => []);

  const appendCommandOutput = (output: MongoshCommandOutput) => {
    const nextEntries: ShellEntry[] = [];
    if (output.stdout.length > 0) nextEntries.push({ kind: 'text', lines: output.stdout });
    if (output.stderr.length > 0) nextEntries.push({ kind: 'error', message: output.stderr.join('\n') });
    appendEntries(nextEntries);
  };

  useEffect(() => {
    // Waiting on the backend lookup above: starting before it lands would spawn
    // a second child for a tab that already has one.
    if (!hydrated) return;
    if (mongoshPath === null) return;
    if (!connectionUri && !server) {
      setSessionAttempted(true);
      return;
    }
    // A session already attached to this tab is still running — the process
    // outlives the unmount now, so reattach instead of spawning a second one.
    // `retryNonce` is the deliberate exception: Retry means start fresh (it
    // clears the stored id first, so `attachedSessionId` is null by then).
    //
    // Read live rather than from the mount-time snapshot: an instance that
    // mounted DURING a start has `attachedNonce.current === null`, and against
    // a snapshot the check could never match afterwards — so it started a
    // second child even once the first had recorded its id.
    const attachedSessionId = sessionKey ? readShellSession(sessionKey)?.sessionId : null;
    if (attachedSessionId && (attachedNonce.current === null || retryNonce === attachedNonce.current)) {
      attachedNonce.current = retryNonce;
      // Adopt it: this instance may have mounted before the id existed, and
      // would otherwise sit behind the starting gate forever.
      setSessionId(attachedSessionId);
      setSessionAttempted(true);
      return;
    }
    attachedNonce.current = retryNonce;
    // Retry/reconnect means start fresh: drop any in-flight start so the next
    // call issues its own rather than joining the attempt being replaced.
    if (sessionKey && retryNonce > 0) dropPendingShellStart(sessionKey);

    // Which start attempt this is. A dependency change (a Retry, or
    // `reconnectSignal` firing when a tool install finishes) tears this effect
    // down and immediately starts another, so "cancelled" alone cannot tell a
    // real unmount from a supersession — and treating a superseded attempt as
    // an unmount retains its child, whose id the replacement then overwrites,
    // leaving the first mongosh process untracked.
    const thisRun = ++startRunRef.current;
    const superseded = () => startRunRef.current !== thisRun;

    let cancelled = false;
    let openedSessionId: string | null = null;
    setSessionId(null);
    setSessionAttempted(false);
    setStartError(null);

    const startSession = async () => {
      try {
        const runStart = () =>
          invoke<MongoshSessionInfo>('start_mongosh_session', {
            connectionId,
            uri: connectionUri,
            database: currentDb,
            mongoshPath,
            // So the backend can stop this child itself if the window closes
            // before the start returns — at that point this renderer is gone and
            // cannot cancel anything, and the id it would have recorded never
            // reaches the tab state the close sweep reads.
            windowId: windowLabel(),
          });
        // Joins the start already running for this tab, if there is one. A
        // start is slow and records nothing until it returns, so a remount
        // partway through used to see an unattached tab and spawn a rival
        // child — after which the two ids overwrote each other and one process
        // was left with nothing pointing at it.
        const session = sessionKey ? await shareShellStart(sessionKey, runStart) : await runStart();
        // Record it before the cancellation check: the tab owns the session, so
        // it must be findable by `disposeShellSession` even if this mount is
        // already gone.
        if (superseded()) {
          // A newer attempt is already running for this same tab. Recording
          // this id would only get overwritten by that attempt, so stop the
          // child here — this is the one case where a keyed session must NOT
          // outlive its start.
          await invoke('stop_mongosh_session', { sessionId: session.session_id }).catch(
            () => undefined
          );
          return;
        }
        if (sessionKey) {
          if (shellSessionEpoch(sessionKey) !== epochRef.current) {
            // This tab stopped belonging to this renderer while mongosh was
            // starting — closed, or moved to another window. Either way nobody
            // is coming back for this particular child: a closed tab has
            // nothing left to read its id, and a moved tab is served by the
            // destination window's own session. Recording it would be worse
            // than useless, since the write re-stamps this window as the owner
            // and can overwrite the mapping the destination is using — so
            // closing this window would then kill the process it is showing.
            await invoke('stop_mongosh_session', { sessionId: session.session_id }).catch(
              () => undefined
            );
            return;
          }
          // The backend has already drained the startup output; if this mount is
          // gone, appending it to state would vanish, so fold it into the stored
          // transcript instead of losing warnings and errors.
          const startupEntries: ShellEntry[] = [];
          if (session.stdout.length > 0) startupEntries.push({ kind: 'text', lines: session.stdout });
          if (session.stderr.length > 0)
            startupEntries.push({ kind: 'error', message: session.stderr.join('\n') });
          startupEntries.push({ kind: 'note', text: t('mongoShell.notes.sessionAttached') });
          // Past the epoch check above, so this tab is still ours; the write
          // carries the epoch anyway, since nothing guarantees it stays ours
          // between here and the next line.
          writeShellSession(sessionKey, {
            sessionId: session.session_id,
            // Against the registry, like every other append: by the time a
            // slow start returns, the tab may have been remounted and another
            // completion may already have landed. Building this from
            // `entriesRef` would erase it.
            ...(cancelled
              ? {
                  entries: [
                    ...(readShellSession(sessionKey)?.entries ?? entriesRef.current),
                    ...startupEntries,
                  ],
                }
              : {}),
          }, epochRef.current);
        }
        if (cancelled) {
          // Unmounting means the user switched tabs mid-startup. With a tab
          // identity the session survives that; without one there is nothing to
          // reattach to later, so it has to be stopped.
          if (!sessionKey) {
            await invoke('stop_mongosh_session', { sessionId: session.session_id }).catch(() => undefined);
          }
          return;
        }
        openedSessionId = session.session_id;
        setSessionId(session.session_id);
        if (session.stdout.length > 0 || session.stderr.length > 0) {
          appendCommandOutput({ stdout: session.stdout, stderr: session.stderr });
        }
        appendEntries([{ kind: 'note', text: t('mongoShell.notes.sessionAttached') }]);
      } catch (err: any) {
        persistSession({ sessionId: null });
        if (!cancelled) {
          setSessionId(null);
          setStartError(err.message || String(err));
          appendEntries([
            {
              kind: 'error',
              message: t('mongoShell.notes.sessionUnavailable', { detail: err.message || String(err) }),
            },
          ]);
        }
      } finally {
        if (!cancelled) setSessionAttempted(true);
      }
    };

    startSession();

    return () => {
      cancelled = true;
      // Deliberately does NOT stop the session. Unmounting means the user
      // switched tabs, not that they are done with the shell; the process is
      // now owned by the tab and torn down by `disposeShellSession` when the
      // tab closes (#240). Without a `sessionKey` there is nothing to reattach
      // to later, so keep the old behaviour and clean up.
      if (!sessionKey && openedSessionId) {
        invoke('stop_mongosh_session', { sessionId: openedSessionId }).catch(() => undefined);
      }
    };
    // The session is started once per shell tab. currentDb is intentionally used only as startup database.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectionId, connectionUri, server, mongoshPath, retryNonce, sessionKey, hydrated]);

  // Pinned to the newest output. Not while the tab is hidden: a kept-alive
  // tab (#240) is `display: none`, where scrollHeight is 0 and the assignment
  // would reset the position — and nothing would scroll again on reveal. So
  // the scroll waits for the tab to be shown, which is what brings a command
  // that finished while the user was elsewhere into view.
  const tabVisible = useTabVisible();
  useEffect(() => {
    if (!tabVisible) return;
    // Not while a search has something selected: a command finishing — or
    // another mounted instance of this shell appending output — would jump the
    // view to the bottom and take the active match off screen, while the find
    // status went on pointing at it (#357 review).
    if (findOpen && findMatchList.length > 0) return;
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [entries, tab, tabVisible, findOpen, findMatchList.length]);

  // When the session failed to attach, probe for a usable mongosh (managed
  // install, PATH, well-known locations) so the gate can offer a one-click
  // fix instead of only pointing at Settings.
  useEffect(() => {
    if (server || !sessionAttempted || sessionId !== null || mongoshPath === null) return;
    let alive = true;
    invoke<{ path: string; version: string; source: string } | null>('detect_mongosh_binary', {
      configured: mongoshPath || '',
    })
      .then((found) => {
        if (!alive) return;
        // A hit at the configured path means the session failure has some
        // other cause — offering "use this path" would be a no-op.
        setDetectedMongosh(found && found.source !== 'configured' ? found : null);
      })
      .catch(() => {
        if (alive) setDetectedMongosh(null);
      });
    return () => {
      alive = false;
    };
  }, [server, sessionAttempted, sessionId, mongoshPath, retryNonce]);

  // Persist a newly chosen mongosh path and re-attempt the session. The
  // retry-nonce bump matters when the picked path equals the current one
  // (setMongoshPath alone would be a no-op state update, so no re-attempt).
  const saveMongoshPath = async (path: string) => {
    try {
      await invoke('patch_app_settings', {
        patch: { mongosh_path: path },
      });
    } catch {
      /* settings persistence is best-effort — still try the new path below */
    }
    setDetectedMongosh(null);
    setMongoshPath(path);
    setRetryNonce((n) => n + 1);
  };

  const browseForMongosh = async () => {
    try {
      const picked = await openFileDialog({ multiple: false, title: t('mongoShell.gate.browseDialogTitle') });
      if (typeof picked === 'string' && picked) await saveMongoshPath(picked);
    } catch {
      /* user cancelled */
    }
  };

  // OS-specific manual install hint for the gate card. The commands themselves
  // are literal shell input the user copies verbatim, so only the parenthetical
  // notes around them are translated (Global Constraint 2).
  const installHint = useMemo(() => {
    const ua = typeof navigator !== 'undefined' ? navigator.userAgent : '';
    if (/mac/i.test(ua)) return 'brew install mongosh';
    if (/win/i.test(ua)) return `winget install MongoDB.Shell (${t('mongoShell.gate.installNote.windows')})`;
    if (/linux/i.test(ua)) return `sudo apt install mongodb-mongosh (${t('mongoShell.gate.installNote.linux')})`;
    return t('mongoShell.gate.installNote.generic');
  }, [t]);

  const executeFind = async (
    collName: string,
    calls: ParsedCall[],
    label: string,
    forceLimit?: number
  ) => {
    const op = calls[0];
    const call = (name: string) => calls.find((candidate) => candidate.name === name);
    const [filterArg, projectionArg] = splitArgs(op.argText);
    const filter = parseLoose(filterArg, {}, t);
    const sort = call('sort') ? parseLoose(call('sort')!.argText, {}, t) : {};
    const projection = parseLoose(call('projection')?.argText ?? projectionArg ?? '', {}, t);
    const skip = call('skip') ? Number.parseInt(call('skip')!.argText, 10) || 0 : 0;
    const limit = forceLimit ?? (call('limit') ? Number.parseInt(call('limit')!.argText, 10) || 50 : 50);
    const started = performance.now();
    const result = await invoke<string[]>('execute_mql_query', {
      id: connectionId,
      database: currentDb,
      collection: collName,
      filter: JSON.stringify(filter),
      sort: JSON.stringify(sort),
      projection: JSON.stringify(projection),
      limit,
      skip,
    });
    const docs = result.map((doc) => JSON.parse(doc));
    setViewer({ docs, label, ms: Math.round((performance.now() - started) * 10) / 10 });
    setTab('viewer');
    appendEntries([
      {
        kind: 'note',
        text: t('mongoShell.notes.resultToDataViewer', { count: docs.length }),
      },
    ]);
  };

  const executeAggregate = async (collName: string, calls: ParsedCall[]) => {
    const pipeline = parseLoose(calls[0].argText, [], t) as Array<Record<string, unknown>>;
    if (!Array.isArray(pipeline)) throw new Error(t('mongoShell.errors.aggregateExpectsPipeline'));
    // Run the real pipeline (every stage — $group, $project, $unwind, …) via the
    // driver, rather than collapsing it down to a find().
    const started = performance.now();
    const result = await invoke<string[]>('execute_aggregate', {
      id: connectionId,
      database: currentDb,
      collection: collName,
      pipeline: JSON.stringify(pipeline),
    });
    const docs = result.map((doc) => JSON.parse(doc));
    setViewer({ docs, label: `db.${collName}.aggregate()`, ms: Math.round((performance.now() - started) * 10) / 10 });
    setTab('viewer');
    appendEntries([
      {
        kind: 'note',
        text: t('mongoShell.notes.resultToDataViewer', { count: docs.length }),
      },
    ]);
  };

  const runExternalMongoshCommand = async (raw: string) => {
    if (!sessionId) return false;
    const output = await invoke<MongoshCommandOutput>('run_mongosh_command', {
      sessionId,
      command: raw,
    });
    appendCommandOutput(output);
    setTab('console');
    return true;
  };

  // A multi-line script runs as one non-interactive `mongosh --file` program
  // rather than being fed to the REPL a line at a time. That is what makes a
  // pasted diagnostic script reliable: it is parsed and run as a unit, so an
  // unclosed brace is a single reported error rather than a hang, and a
  // `quit()` inside it just ends the run instead of tearing down the session
  // (#344 shell reliability). It is one-shot, so it does not need the warm
  // session; the current database is passed so `db` still points at the tab's.
  // A server shell has no local mongosh to do that with, so the script runs in
  // its session on the server, which ends with it whatever ends that session.
  const runMongoshScriptOnce = async (script: string) => {
    if (mongoshPath === null || (!server && !connectionUri)) return false;
    const output = await invoke<MongoshCommandOutput>('run_mongosh_script', {
      connectionId,
      uri: connectionUri,
      database: currentDb,
      mongoshPath,
      script,
      sessionId,
    });
    appendCommandOutput(output);
    setTab('console');
    return true;
  };

  // The shell's current collection context for AI-generated commands.
  const aiCollection = collectionName ?? 'collection';

  const handleAIInsert = (query: GeneratedQuery) => {
    setCommand(buildRunnableCommand(query, aiCollection));
    setIsAIOpen(false);
  };

  const handleAIInsertAndRun = (query: GeneratedQuery) => {
    const cmd = buildRunnableCommand(query, aiCollection);
    setCommand(cmd);
    setIsAIOpen(false);
    const decision = guardScriptRun(query, cmd);
    if (decision.action === 'confirm') {
      // Hold the command and ask before running a destructive script.
      setPendingDestructive({ command: cmd, operation: decision.operation });
      return;
    }
    runCommand(cmd);
  };

  const confirmDestructive = () => {
    if (!pendingDestructive) return;
    const cmd = pendingDestructive.command;
    setPendingDestructive(null);
    runCommand(cmd);
  };

  const cancelDestructive = () => {
    setPendingDestructive(null);
    appendEntries([{ kind: 'note', text: t('mongoShell.notes.destructiveCancelled') }]);
  };

  const scriptFilters = [
    { name: t('mongoShell.script.filter'), extensions: ['js', 'mongodb'] },
    { name: t('mongoShell.script.allFiles'), extensions: ['*'] },
  ];

  const openScript = async () => {
    try {
      const path = await openFileDialog({
        multiple: false,
        directory: false,
        title: t('mongoShell.toolbar.openScript'),
        filters: scriptFilters,
      });
      if (typeof path !== 'string') return;
      setCommand(await readTextFile(path));
      rememberScriptPath(path);
    } catch (err: any) {
      appendEntries([{ kind: 'error', message: t('mongoShell.script.openFailed', { message: String(err?.message ?? err) }) }]);
      setTab('console');
    }
  };

  const saveScript = async () => {
    try {
      const path = await saveFileDialog({
        title: t('mongoShell.toolbar.saveScript'),
        defaultPath: scriptPathRef.current ?? 'script.js',
        filters: scriptFilters,
      });
      if (!path) return;
      await writeTextFile(path, command);
      rememberScriptPath(path);
    } catch (err: any) {
      appendEntries([{ kind: 'error', message: t('mongoShell.script.saveFailed', { message: String(err?.message ?? err) }) }]);
      setTab('console');
    }
  };

  const runCommand = async (commandOverride?: string) => {
    const raw = (commandOverride ?? command).trim().replace(/;$/, '');
    if (!raw || running) return;
    appendEntries([{ kind: 'input', db: currentDb, text: raw }]);
    // Before the first await: the tab can be switched away (and this unmounted) during the run.
    recallRef.current = NO_RECALL;
    recordShellHistory(historyKey, raw, currentDb).then(refreshHistory, () => undefined);
    const started: ActiveShellCommand = { since: Date.now(), phase: 'mongosh', stopRequested: false };
    setActive(started);
    try {
      if (/^(cls|clear)$/i.test(raw)) {
        clearTranscript();
        setTab('console');
        return;
      }
      if (/^help$/i.test(raw)) {
        const helpLines = HELP_LINE_KEYS.map((key) => (key ? t(`mongoShell.${key}`) : ''));
        appendEntries([{ kind: 'text', lines: helpLines }]);
        setTab('console');
        return;
      }
      // An OIDC shell's session takes the script instead: a one-shot mongosh is
      // a new process with no token, and would open a browser sign-in every run
      // (#518). The backend runs it there as one unit, as `--file` would.
      // Either way a multi-line script runs as a unit, which prints nothing for
      // a bare expression; it is sent with each one printing its value.
      const multiLine = raw.includes('\n');
      const sent = multiLine ? echoValues(raw) : raw;
      const ranExternally = multiLine && !isOidcUri(connectionUri)
        ? await runMongoshScriptOnce(sent)
        : await runExternalMongoshCommand(sent);
      // Whatever follows — a driver call for a recognised command, or nothing —
      // is not something Stop can end. Read live: Stop may have been pressed,
      // and `stopRequested` must not be lost by overwriting the record.
      updateCommand(started.since, { phase: 'driver' });

      if (raw === 'db') {
        if (ranExternally) return;
        appendEntries([{ kind: 'text', lines: [currentDb] }]);
        setTab('console');
        return;
      }
      const useMatch = raw.match(/^use\s+([A-Za-z0-9_.-]+)$/);
      if (useMatch) {
        setCurrentDb(useMatch[1]);
        // Persist directly, not just via the mirroring effect: the switch is
        // awaited above, so the tab may already have been switched away and
        // this instance unmounted. `setCurrentDb` would then be a no-op and the
        // mongosh child would sit on the new database while the remounted UI
        // restored the old one — with the prompt and the driver-backed
        // commands aimed somewhere the raw shell commands are not.
        persistSession({ currentDb: useMatch[1] });
        if (!ranExternally) {
          appendEntries([
            { kind: 'note', text: t('mongoShell.notes.switchedToDb', { db: useMatch[1] }) },
          ]);
        }
        setTab('console');
        return;
      }
      if (/^show\s+(dbs|databases)$/i.test(raw)) {
        if (ranExternally) return;
        const dbs = await invoke<string[]>('list_databases', { id: connectionId });
        appendEntries([{ kind: 'text', lines: dbs }]);
        setTab('console');
        return;
      }
      if (/^show\s+(collections|tables)$/i.test(raw)) {
        if (ranExternally) return;
        const collections = await invoke<{ name: string }[]>('list_collections', { id: connectionId, db: currentDb });
        appendEntries([{ kind: 'text', lines: collections.map((c) => c.name) }]);
        setTab('console');
        return;
      }

      const collMatch =
        raw.match(/^db\.getCollection\(["']([^"']+)["']\)\.([\s\S]+)$/) ||
        raw.match(/^db\.([A-Za-z_$][\w$]*)\.([\s\S]+)$/);

      const { calls, rest } = collMatch
        ? splitCalls(collMatch[2])
        : { calls: [] as ParsedCall[], rest: '' };

      const STRUCTURED_OPS = ['find', 'findOne', 'aggregate', 'countDocuments', 'count', 'getIndexes'];
      const isSingleStructured =
        !!collMatch && calls.length > 0 && rest.trim() === '' && STRUCTURED_OPS.includes(calls[0].name);

      if (isSingleStructured) {
        const collName = collMatch![1];
        const op = calls[0].name;
        if (op === 'find') {
          await executeFind(collName, calls, `db.${collName}.find()`);
        } else if (op === 'findOne') {
          await executeFind(collName, calls, `db.${collName}.findOne()`, 1);
        } else if (op === 'aggregate') {
          await executeAggregate(collName, calls);
        } else if (op === 'countDocuments' || op === 'count') {
          const started = performance.now();
          const count = await invoke<number>('count_documents', {
            id: connectionId,
            database: currentDb,
            collection: collName,
            filter: JSON.stringify(parseLoose(splitArgs(calls[0].argText)[0], {}, t)),
          });
          appendEntries([{ kind: 'value', value: count }, { kind: 'note', text: `${Math.round((performance.now() - started) * 10) / 10} ms` }]);
          setTab('console');
        } else if (op === 'getIndexes') {
          const indexes = await invoke<IndexInfo[]>('list_indexes', { id: connectionId, db: currentDb, collection: collName });
          appendEntries([{ kind: 'value', value: toShellIndexes(indexes) }]);
          setTab('console');
        }
        return;
      }

      // Anything else is a JavaScript script. With a live session it already ran
      // via runExternalMongoshCommand above (console output shown). The shell is
      // gated behind a session, so the no-session case is unreachable in practice;
      // guard defensively.
      if (ranExternally) return;
      throw new Error(t('mongoShell.errors.sessionRequiredForScripts'));
    } catch (err: any) {
      // Stop may have been pressed by this instance, or by the one on screen
      // now if this tab was switched away and back; the session knows either way.
      const stopped =
        cancelRequestedRef.current ||
        (sessionKey ? readShellCommand(sessionKey, started.since)?.stopRequested === true : false);
      if (stopped) {
        // The rejection is the session being killed, and the user is the one
        // who killed it. That is not an error; it is what Stop does.
        appendEntries([{ kind: 'note', text: t('mongoShell.notes.commandStopped') }]);
      } else {
        appendEntries([{ kind: 'error', message: err.message || String(err) }]);
      }
      setTab('console');
    } finally {
      // Cleared here, on every exit, and not only in the catch: if Stop races a
      // command that completes first, the catch never runs and a flag left set
      // would report the NEXT command's genuine failure as a stop.
      cancelRequestedRef.current = false;
      updateCommand(started.since, null);
    }
  };

  // Stop the running command. mongosh has no way to interrupt a statement over
  // a pipe — Ctrl+C is a terminal affordance, and the process is not on one —
  // so the only reliable stop is ending the session and starting a fresh one.
  // The transcript survives that; `restartSession` keeps it. What the user
  // loses is the session's variables and `use` state, which is the honest
  // price of stopping a script that will not stop on its own.
  const stopCommand = () => {
    cancelRequestedRef.current = true;
    if (activeCommand) updateCommand(activeCommand.since, { stopRequested: true });
    void restartSession();
  };

  runRef.current = (script) => runCommand(script);
  viewerRef.current = viewer;

  useEffect(() => {
    if (!initialCommand || autoRunRef.current || !sessionAttempted || !sessionId) return;
    autoRunRef.current = true;
    persistSession({ autoRanCommand: true });
    runCommand(initialCommand);
    // Run exactly once for the command that opened this shell tab.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialCommand, sessionAttempted, sessionId, sessionKey]);

  const dragging = useRef(false);
  useEffect(() => {
    const move = (event: MouseEvent) => {
      if (!dragging.current || !wrapRef.current) return;
      const rect = wrapRef.current.getBoundingClientRect();
      setTopHeight(Math.max(120, Math.min(rect.height - 180, event.clientY - rect.top)));
    };
    const up = () => {
      dragging.current = false;
      document.body.style.cursor = '';
    };
    window.addEventListener('mousemove', move);
    window.addEventListener('mouseup', up);
    return () => {
      window.removeEventListener('mousemove', move);
      window.removeEventListener('mouseup', up);
    };
  }, []);

  // The shell requires a live mongosh session. Until one is attached, gate the
  // body with a starting spinner or a setup screen (Open Settings / Retry).
  if (!sessionId) {
    return (
      <div className="flex h-full flex-col bg-background" data-testid="shell-session-gate">
        <div className="flex h-full flex-1 flex-col items-center justify-center gap-3 p-8 text-center select-none">
          {!sessionAttempted ? (
            <>
              <div className="h-6 w-6 animate-spin rounded-full border-b-2 border-primary" />
              <span className="text-sm text-muted-foreground">{t('mongoShell.gate.startingSession')}</span>
            </>
          ) : server ? (
            <>
              <Terminal size={28} className="text-muted-foreground" />
              <div className="text-sm font-semibold text-foreground">{t('mongoShell.gate.serverFailed')}</div>
              <div className="max-w-sm text-xs leading-relaxed text-muted-foreground" data-testid="shell-server-failed">
                {startError}
              </div>
              <Button variant="outline" onClick={() => setRetryNonce((n) => n + 1)} data-testid="gate-retry">
                {t('mongoShell.gate.retry')}
              </Button>
            </>
          ) : (
            <>
              <Terminal size={28} className="text-muted-foreground" />
              <div className="text-sm font-semibold text-foreground">{t('mongoShell.gate.requiresMongosh')}</div>
              <div className="max-w-sm text-xs leading-relaxed text-muted-foreground">
                {t('mongoShell.gate.requiresMongoshBody')}
              </div>
              {detectedMongosh && (
                <div
                  className="max-w-sm rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs"
                  data-testid="shell-detected-mongosh"
                >
                  <div className="text-foreground">
                    {t('mongoShell.gate.found')}{' '}
                    <span className="font-semibold">
                      {t('mongoShell.gate.foundMongoshVersion', { version: detectedMongosh.version })}
                    </span>
                  </div>
                  <div className="truncate font-mono text-ui-2xs text-muted-foreground" title={detectedMongosh.path}>
                    {detectedMongosh.path}
                  </div>
                  <Button
                    size="sm"
                    className="mt-1.5"
                    onClick={() => void saveMongoshPath(detectedMongosh.path)}
                    data-testid="shell-use-detected-btn"
                  >
                    {t('mongoShell.gate.useThisBinary')}
                  </Button>
                </div>
              )}
              <div className="mt-1 flex items-center gap-2">
                {onInstallTools && (
                  <Button onClick={onInstallTools} data-testid="shell-install-tools-btn">
                    {t('mongoShell.gate.installTools')}
                  </Button>
                )}
                <Button variant="outline" onClick={() => void browseForMongosh()} data-testid="shell-browse-mongosh-btn">
                  {t('mongoShell.gate.browseForBinary')}
                </Button>
                {onOpenSettings && (
                  <Button variant="outline" onClick={onOpenSettings} data-testid="gate-open-settings">
                    {t('mongoShell.gate.openSettings')}
                  </Button>
                )}
                <Button variant="outline" onClick={() => setRetryNonce((n) => n + 1)} data-testid="gate-retry">
                  {t('mongoShell.gate.retry')}
                </Button>
              </div>
              <div className="max-w-sm text-ui-2xs text-muted-foreground" data-testid="shell-install-hint">
                <Trans i18nKey="shell:mongoShell.gate.installHint" t={t} values={{ hint: installHint }}>
                  Or install it yourself:{' '}
                  <code className="font-mono">{{ hint: installHint } as unknown as string}</code>{' '}
                  — see the{' '}
                  <button
                    type="button"
                    className="text-primary underline-offset-2 hover:underline"
                    onClick={() => void openUrl('https://www.mongodb.com/docs/mongodb-shell/install/')}
                    data-testid="shell-mongosh-docs-link"
                  >
                    mongosh install docs
                  </button>
                  .
                </Trans>
              </div>
            </>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full flex-row">
    <div className="flex min-h-0 min-w-0 flex-1 flex-col bg-background" ref={wrapRef} data-testid="mongo-shell">
      <div
        className="flex min-h-0 flex-col border-b border-border"
        style={topHeight != null ? { height: topHeight, flex: 'none' } : { flex: 1 }}
      >
        <div className="flex items-center gap-2 border-b border-border bg-card px-3 py-2">
          <Terminal size={12} className="text-success" />
          <span className="text-xs font-semibold text-foreground">mongosh</span>
          <span className="font-mono text-[11px] text-muted-foreground">{connectionName} · {currentDb}</span>
          <span className="flex-1" />
          {running ? (
            <span
              className="font-mono text-[10px] text-muted-foreground"
              data-testid="shell-running-for"
            >
              {t('mongoShell.notes.runningFor', { seconds: runningFor })}
            </span>
          ) : (
            <span className="font-mono text-[10px] text-muted-foreground" data-testid="shell-run-hint">
              {formatShortcut(shortcutById('shell-run-all')!)}
            </span>
          )}
          {running && inMongosh ? (
            <Button
              size="sm"
              variant="destructive"
              onClick={stopCommand}
              disabled={restarting}
              data-testid="shell-stop-command"
              title={t('mongoShell.toolbar.stopTitle')}
            >
              <Square size={11} />
              {t('mongoShell.toolbar.stop')}
            </Button>
          ) : (
            // Disabled rather than replaced while a recognised command is in
            // its driver phase: Stop could not end that, so it is not offered.
            <Button
              size="sm"
              onClick={() => runRef.current()}
              disabled={running}
              data-testid="shell-run"
              title={t('mongoShell.toolbar.runTitle', {
                all: formatShortcut(shortcutById('shell-run-all')!),
                statement: formatShortcut(shortcutById('run-query')!),
              })}
            >
              <Play size={11} />
              {t('mongoShell.toolbar.run')}
            </Button>
          )}
          <Button
            variant="outline"
            size="sm"
            onClick={() => void restartSession()}
            disabled={restarting || running}
            data-testid="shell-restart-session"
            title={t('mongoShell.toolbar.restartSessionTitle')}
          >
            <RotateCcw size={11} />
            {t('mongoShell.toolbar.restartSession')}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => setIsAIOpen(!isAIOpen)}
            data-testid="shell-ai-toggle"
            title={t('mongoShell.toolbar.aiToggleTitle')}
          >
            <Sparkles size={11} />
            {t('mongoShell.toolbar.aiToggleLabel')}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void openScript()}
            data-testid="shell-open-script"
            title={t('mongoShell.toolbar.openScript')}
          >
            <FolderOpen size={11} />
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void saveScript()}
            data-testid="shell-save-script"
            title={t('mongoShell.toolbar.saveScript')}
          >
            <Save size={11} />
          </Button>
          <Popover
            open={historyOpen}
            onOpenChange={(open) => {
              setHistoryOpen(open);
              if (!open) return;
              setHistoryFilter('');
              refreshHistory();
            }}
          >
            <PopoverTrigger asChild>
              <Button
                variant="outline"
                size="sm"
                data-testid="shell-history-toggle"
                title={t('mongoShell.toolbar.history')}
                aria-label={t('mongoShell.toolbar.history')}
              >
                <History size={11} />
              </Button>
            </PopoverTrigger>
            <PopoverContent
              align="end"
              className="w-[28rem] p-2"
              data-testid="shell-history-list"
              // The editor, not the button, keeps focus after an insert.
              onCloseAutoFocus={(event) => event.preventDefault()}
            >
              <Input
                autoFocus
                value={historyFilter}
                onChange={(event) => setHistoryFilter(event.target.value)}
                placeholder={t('mongoShell.history.filter')}
                aria-label={t('mongoShell.history.filter')}
                className="mb-2 h-7 text-xs"
              />
              <div className="max-h-80 overflow-y-auto">
                {shownHistory.length === 0 ? (
                  <div className="px-2 py-3 text-xs text-muted-foreground">
                    {t(history.length === 0 ? 'mongoShell.history.empty' : 'mongoShell.history.noMatch')}
                  </div>
                ) : (
                  shownHistory.map((entry) => (
                    <button
                      key={entry.text}
                      type="button"
                      data-testid="shell-history-entry"
                      title={t('mongoShell.history.insert')}
                      onClick={() => insertFromHistory(entry.text)}
                      className="block w-full rounded px-2 py-1 text-left hover:bg-accent focus-visible:bg-accent focus-visible:outline-none"
                    >
                      <pre className="line-clamp-3 whitespace-pre-wrap break-all font-mono text-[11px] text-foreground">
                        {entry.text}
                      </pre>
                      <span className="text-[10px] text-muted-foreground">
                        {entry.db} · {new Date(entry.ranAt).toLocaleString()}
                      </span>
                    </button>
                  ))
                )}
              </div>
            </PopoverContent>
          </Popover>
        </div>
        <div className="min-h-0 flex-1">
          <Editor
            // Not `value`: the library's own write of it can land on the next
            // keystroke (see useMonacoValue).
            defaultValue={commandEditor.defaultValue}
            onChange={commandEditor.onChange}
            defaultLanguage="javascript"
            theme={monacoTheme}
            options={{
              fontFamily: 'JetBrains Mono, SF Mono, Consolas, monospace',
              fontSize: monacoFontSize,
              // Must follow the font: Monaco treats lineHeight >= 8 as absolute px, so
              // a fixed 21 clips descenders once the font scales past it.
              lineHeight: Math.round(monacoFontSize * 1.6),
              minimap: { enabled: false },
              scrollBeyondLastLine: false,
              lineNumbersMinChars: 3,
              glyphMargin: false,
              folding: false,
              wordWrap: 'on',
              automaticLayout: true,
              tabSize: 2,
              contextmenu: false,
              // Enter accepts an open suggestion; otherwise inserts a newline.
              acceptSuggestionOnEnter: 'on',
              // Suggest while typing, in quoted keys too: a dotted path needs quotes.
              quickSuggestions: { other: true, comments: false, strings: true },
            }}
            onMount={(editor, monaco) => {
              commandEditor.onMount(editor, monaco);
              editorRef.current = editor;
              attachMonaco(monaco);
              monaco.editor.setTheme(monacoTheme);
              // Enter accepts an open suggestion, else newline. Ctrl/Cmd+Enter
              // runs the selection, or the statement under the cursor; Shift+Enter
              // runs everything. Scoped via onKeyDown (not addCommand, which leaks
              // globally).
              editor.onKeyDown((e) => {
                if (e.keyCode !== monaco.KeyCode.Enter || e.altKey) return;
                const mod = e.ctrlKey || e.metaKey;
                if (mod === e.shiftKey) return;
                e.preventDefault();
                e.stopPropagation();
                const model = editor.getModel();
                const selection = editor.getSelection();
                const position = editor.getPosition();
                if (e.shiftKey || !model || !position) {
                  runRef.current();
                } else if (selection && !selection.isEmpty()) {
                  runRef.current(model.getValueInRange(selection));
                } else {
                  runRef.current(statementAt(model.getValue(), model.getOffsetAt(position)));
                }
              });
              // Up on the first line and Down on the last recall earlier runs,
              // as in mongosh; anywhere else they move the cursor as usual.
              editor.onKeyDown((e) => {
                const key = e.keyCode === monaco.KeyCode.UpArrow ? 'up' : e.keyCode === monaco.KeyCode.DownArrow ? 'down' : null;
                const model = editor.getModel();
                const position = editor.getPosition();
                if (!key || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey || !model || !position) return;
                if (!editor.getSelection()?.isEmpty()) return;
                const last = model.getLineCount();
                if (position.lineNumber !== (key === 'up' ? 1 : last)) return;
                // Lines wrap: only the edge line's top (or bottom) screen row counts.
                const rowTop = (at: { lineNumber: number; column: number }) => editor.getScrolledVisiblePosition(at)?.top;
                const edge = key === 'up' ? { lineNumber: 1, column: 1 } : { lineNumber: last, column: model.getLineMaxColumn(last) };
                const top = rowTop(position);
                if (top === undefined || top !== rowTop(edge)) return;
                // An open suggestion list takes the arrows. Monaco's own arrow
                // bindings ask `suggestWidgetVisible`, set as the list opens; the
                // `visible` class only follows 100 ms later.
                const contextKeys = (editor as unknown as { contextKeyService?: { getContextKeyValue(key: string): unknown } })
                  .contextKeyService;
                if (contextKeys?.getContextKeyValue('suggestWidgetVisible') || editor.getDomNode()?.querySelector('.suggest-widget.visible')) {
                  return;
                }
                const next = recallStep(recallRef.current, key, historyRef.current.map((h) => h.text), model.getValue());
                if (!next) return;
                e.preventDefault();
                e.stopPropagation();
                editor.executeEdits('shell-history', [{ range: model.getFullModelRange(), text: next.shown }]);
                editor.pushUndoStop();
                // As the model holds it: its line endings can differ (CRLF on Windows).
                recallRef.current = { ...next, shown: model.getValue() };
                // On the edge row the same key leaves from, so pressing it again
                // goes on, even when the line wraps. The model's own end, since
                // its CRLF makes it longer than the text.
                const end = model.getLineCount();
                editor.setPosition(
                  key === 'up' ? { lineNumber: 1, column: 1 } : { lineNumber: end, column: model.getLineMaxColumn(end) },
                );
              });
              editor.focus();
              registerMongoCompletionProvider(monaco);
              // mongosh is a REPL, not a linter: like the real shell we don't
              // statically red-squiggle in-progress JS (errors surface on run).
              // Explicit here so the behavior is intentional and independent of
              // whether a query editor (which disables diagnostics globally) has
              // mounted first.
              monaco.typescript.javascriptDefaults.setDiagnosticsOptions({
                noSemanticValidation: true,
                noSyntaxValidation: true,
                noSuggestionDiagnostics: true,
              });
              // Sampled schemas that have arrived. Suggestions never wait for a
              // sample: the first ask starts it and offers what needs none, and
              // the list stays "incomplete" meanwhile, so the next keystroke
              // asks again and picks the fields up once they are in.
              const sampled = new Map<string, SchemaMap>();
              const pending = new Set<string>();
              const sampledSchema = (text: string): SchemaMap => {
                const { connectionId: id, db, collection } = schemaScopeRef.current;
                const coll = shellCollectionAt(text) ?? collection;
                if (!coll) return new Map();
                const key = `${id}::${db}::${coll}`;
                const ready = sampled.get(key);
                if (ready || pending.has(key)) return ready ?? new Map();
                pending.add(key);
                void fetchSchema(id, db, coll).then((schema) => {
                  pending.delete(key);
                  sampled.set(key, schema);
                  // A list still open while the sample was out is asked again,
                  // now with the fields. `auto` so an empty answer closes it
                  // instead of pinning "No suggestions" while the user types on.
                  // The controller itself: editor.trigger() goes through the
                  // command service, which did not reach this editor here.
                  if (editor.hasTextFocus() && editor.getDomNode()?.querySelector('.suggest-widget.visible')) {
                    editor.getContribution<{ dispose(): void; triggerSuggest(onlyFrom?: unknown, auto?: boolean): void }>('editor.contrib.suggestController')?.triggerSuggest(undefined, true);
                  }
                });
                return new Map();
              };
              const model = editor.getModel();
              if (model) {
                const uri = model.uri.toString();
                setModelMeta(uri, {
                  surface: 'shell',
                  getFields: (text) => {
                    const docs = viewerRef.current?.docs ?? [];
                    const keys = new Set<string>(['_id']);
                    docs.forEach((d) => {
                      if (d && typeof d === 'object') Object.keys(d).forEach((k) => keys.add(k));
                    });
                    sampledSchema(text).forEach((_, path) => keys.add(path));
                    return Array.from(keys);
                  },
                  getSchema: sampledSchema,
                  getCollections: () => collectionsRef.current,
                  isIncomplete: () => pending.size > 0,
                });
                editor.onDidDispose(() => clearModelMeta(uri));
              }
            }}
            loading={
              <div className="flex h-full flex-col items-center justify-center gap-2 text-sm text-muted-foreground">
                <Terminal size={22} />
                <span>{t('mongoShell.editor.loading')}</span>
              </div>
            }
          />
        </div>
      </div>

      <div
        className="flex h-1 flex-shrink-0 cursor-row-resize items-center justify-center bg-border/50 hover:bg-primary/30"
        onMouseDown={() => {
          dragging.current = true;
          document.body.style.cursor = 'row-resize';
        }}
      >
        <span className="h-0.5 w-8 rounded-full bg-muted-foreground/40" />
      </div>

      <div className="flex min-h-0 flex-1 flex-col">
        <div className="flex items-center gap-1 border-b border-border bg-card px-2 py-1">
          <Tabs value={tab} onValueChange={(v) => setTab(v as ShellTab)}>
            <TabsList className="h-8 bg-transparent p-0">
              <TabsTrigger
                value="console"
                className="gap-1.5 rounded-none border-b-2 border-transparent text-xs data-[state=active]:border-primary data-[state=active]:bg-transparent"
                onClick={() => setTab('console')}
              >
                <Terminal size={12} className={tab === 'console' ? 'text-success' : ''} />
                {t('mongoShell.console.tabLabel')}
              </TabsTrigger>
              {viewer && (
                <TabsTrigger
                  value="viewer"
                  className="gap-1.5 rounded-none border-b-2 border-transparent text-xs data-[state=active]:border-primary data-[state=active]:bg-transparent"
                  onClick={() => setTab('viewer')}
                >
                  <Braces size={12} className={tab === 'viewer' ? 'text-primary' : ''} />
                  {t('mongoShell.console.dataViewerTabLabel')}
                  <Badge variant="secondary" className="ml-1 h-4 px-1 text-[10px]">{viewer.docs.length}</Badge>
                </TabsTrigger>
              )}
            </TabsList>
          </Tabs>
          <span className="flex-1" />
          {tab === 'console' ? (
            <Button type="button" variant="ghost" size="icon" className="h-7 w-7" title={t('mongoShell.console.clearTitle')} onClick={clearTranscript}>
              <Eraser size={12} />
            </Button>
          ) : (
            viewer && (
              <span className="font-mono text-[10px] text-muted-foreground">
                {viewer.label} · {viewer.ms} ms
              </span>
            )
          )}
        </div>

        {tab === 'console' ? (
          <div className="flex min-h-0 flex-1 flex-col" ref={consolePaneRef}>
          {findOpen && (
          <ResultsFindBar
            query={findQuery}
            onQueryChange={setFindQuery}
            matchCount={findMatchList.length}
            activeIndex={activeFind}
            onNext={() => setActiveFind((i) => stepMatch(findMatchList.length, i, 1))}
            onPrevious={() => setActiveFind((i) => stepMatch(findMatchList.length, i, -1))}
            onClose={closeFind}
            focusToken={findFocusToken}
          />
          )}
          <div
            // `select-text` re-enables selection against the app-wide
            // `user-select: none`. Without it the console could not be selected
            // with the mouse and Ctrl/Cmd+A had nothing to select, so output
            // could be read but never copied (#357).
            className="min-h-0 flex-1 select-text overflow-y-auto p-2 font-mono text-xs"
            ref={scrollRef}
            data-testid="shell-transcript"
          >
            {entries.length === 0 && (
              <div className="py-4 text-center text-muted-foreground">{t('mongoShell.console.cleared')}</div>
            )}
            {entries.map((entry, index) => {
              const isActive = isMatchAt(activeFindMatch, index);
              // Only the active entry is scrolled to; the ref goes on it alone.
              const rowRef = isActive ? activeMatchRef : undefined;
              const mark = (text: string) => (
                <MarkedText text={text} query={findOpen ? findQuery : ''} active={isActive} />
              );
              if (entry.kind === 'input') {
                return (
                  <div
                    className={cn('py-0.5 text-foreground', rowHighlightClass(index))}
                    key={index}
                    ref={rowRef}
                  >
                    {/* The prompt is searched as part of this entry, so it is
                        marked as well — otherwise a hit on the database name
                        was counted and stepped to with nothing highlighted.

                        The space between the two is a real text node, not a
                        flex gap: a gap is CSS, and copying serializes the DOM,
                        so `sales_db> db.stats()` on screen came out of the
                        clipboard as `sales_db>db.stats()` — not a command that
                        runs (#357 review). It also matches what
                        `shellEntryText` searches, so find and copy agree. */}
                    <span className="text-success">{mark(`${entry.db}>`)}</span>{' '}
                    <span>{mark(entry.text)}</span>
                  </div>
                );
              }
              if (entry.kind === 'note') {
                return (
                  <div
                    className={cn('flex items-center gap-1.5 py-0.5 text-muted-foreground', rowHighlightClass(index))}
                    key={index}
                    ref={rowRef}
                  >
                    <CornerDownLeft size={12} />
                    <span>{mark(entry.text)}</span>
                  </div>
                );
              }
              if (entry.kind === 'error') {
                return (
                  <div
                    className={cn('flex items-center gap-1.5 py-0.5 text-destructive', rowHighlightClass(index))}
                    key={index}
                    ref={rowRef}
                  >
                    <AlertCircle size={12} />
                    <span>{mark(entry.message)}</span>
                  </div>
                );
              }
              if (entry.kind === 'text') {
                return (
                  <div key={index} ref={rowRef} className={rowHighlightClass(index)}>
                    <pre className="m-0 whitespace-pre-wrap py-0.5 text-muted-foreground">
                      {mark(entry.lines.join('\n'))}
                    </pre>
                  </div>
                );
              }
              return (
                <div key={index} ref={rowRef} className={rowHighlightClass(index)}>
                  <HighlightedValue
                    value={entry.value}
                    query={findOpen ? findQuery : ''}
                    active={isActive}
                  />
                </div>
              );
            })}
          </div>
          </div>
        ) : (
          viewer && <DataGrid documents={viewer.docs} density={density} />
        )}
      </div>
    </div>
    <AIChatPanel
      variant="shell"
      connectionId={connectionId}
      connectionName={connectionName}
      scopeKey={scopeKey}
      databaseName={currentDb}
      collectionName={aiCollection}
      isOpen={isAIOpen}
      onClose={() => setIsAIOpen(false)}
      onInsertQuery={handleAIInsert}
      onInsertAndRunQuery={handleAIInsertAndRun}
      sessionKey={sessionKey}
      chatId={aiChatId}
      onChatIdChange={handleAiChatIdChange}
      initialMessages={aiMessages}
      onMessagesChange={handleAiMessagesChange}
    />
    {pendingDestructive && (
      <Dialog open onOpenChange={() => {}}>
        <DialogContent
          className="sm:max-w-[520px] [&>button.absolute]:hidden"
          data-testid="destructive-confirm"
          onPointerDownOutside={(e) => e.preventDefault()}
          onInteractOutside={(e) => e.preventDefault()}
          onEscapeKeyDown={(e) => {
            e.preventDefault();
            cancelDestructive();
          }}
        >
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2 text-sm">
              <AlertCircle size={18} className="text-destructive" />
              {t('mongoShell.destructiveDialog.title')}
            </DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">
            <Trans i18nKey="shell:mongoShell.destructiveDialog.body" t={t} values={{ operation: pendingDestructive.operation }}>
              This script runs <strong className="text-foreground">{{ operation: pendingDestructive.operation } as unknown as string}</strong>, which can permanently
              delete data. Review it before running.
            </Trans>
          </p>
          <pre className="max-h-[200px] overflow-auto rounded-md bg-muted p-3 font-mono text-xs text-foreground">
            {pendingDestructive.command}
          </pre>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={cancelDestructive} data-testid="destructive-cancel">
              {t('mongoShell.destructiveDialog.cancel')}
            </Button>
            <Button type="button" variant="destructive" onClick={confirmDestructive} data-testid="destructive-run">
              <Play size={11} />
              {t('mongoShell.destructiveDialog.runAnyway')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    )}
    </div>
  );
};
