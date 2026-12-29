import React, { useState, useEffect, useLayoutEffect, useRef, useCallback, useReducer } from 'react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { AppShell } from '@/components/layout/AppShell';
import { StatusBar } from '@/components/layout/StatusBar';
import { Toaster } from '@/components/ui/sonner';
import { useTheme } from '@/hooks/use-theme';
import { Sidebar } from './components/Sidebar';
import { CommandPalette, type PaletteAction } from './components/CommandPalette';
import { DocumentViewer, builderStateFromQueryTab, type BuilderState } from './components/DocumentViewer';
import type { ChatMessage } from './components/AIChatPanel';
import {
  clearChatRequest,
  getPendingChatRequest,
  renameChatRequest,
  resetChatRequests,
  takeSettledChatRequest,
} from './lib/aiChatRequest';
import { stopChangeStream } from './lib/changeStream';
import { describeConnectError } from './lib/describeConnectError';
import { connectToServer, MONITORING_READS, parseServerProfileId, type RemoteConnectionInfo } from './lib/serverMode';
import { startWriteRequests } from './lib/mcpWriteRequests';
import { McpWriteConfirm } from './components/McpWriteConfirm';
import {
  appendReplyToChat,
  releaseChatsForTab,
  retargetChatScope,
  transferChatClaim,
} from './lib/aiChatStore';
import {
  disposeShellSession,
  disposeShellSessionsForTabs,
  forgetShellSession,
  renameShellSession,
  retargetShellSessionDatabase,
} from './lib/mongoshSession';
import { DataGrid, type ViewMode, type ResultsTab, type ColumnLayout } from './components/DataGrid';
import { ConnectionManager } from './components/ConnectionManager';
import { WatchPanel } from './components/WatchPanel';
import { SettingsView, type SettingsTabId, MONGO_TOOLS_DIR_KEY } from './components/SettingsModal';
import { IndexViewer } from './components/IndexViewer';
import { CollectionIndexes } from './components/CollectionIndexes';
import { IndexModal } from './components/IndexModal';
import { inPlaceEdits, isPlainIndex, withoutServerFields, type IndexDocument } from './lib/indexSpec';
import { MongoShell } from './components/MongoShell';
import { ToolSetupDialog, type ManagedToolStatusUi, type InstallTaskUi } from './components/ToolSetupDialog';
import { QuickStart } from './components/QuickStart';
import { DocumentEditModal } from './components/DocumentEditModal';
import { collationArg, collationSummary, type Collation } from './lib/collation';
import { UpdateManyModal } from './components/UpdateManyModal';
import {
  ExportView,
  DEFAULT_EXPORT_OPTIONS,
  type ExportFormat,
  type ExportOptions,
  type FilteredExportSeed,
  type FilteredExportQuery,
} from './components/ExportView';
import { ImportView, type ImportPreviewData } from './components/ImportView';
import {
  DumpView,
  type ToolsStatusUi,
  type DumpScopeUi,
  type DumpOptionsUi,
} from './components/DumpView';
import {
  RestoreView,
  type DumpTreeUi,
  type RestoreOptionsUi,
} from './components/RestoreView';
import { CopyToDialog } from './components/CopyToDialog';
import { CompareView } from './components/CompareView';
import { SchemaView } from './components/SchemaView';
import { workspaceReducer, createInitialLayout, findPane, paneOfTab, allPanes, allTabIds, mapLayoutTabIds, type WorkspaceAction, type WorkspaceLayout } from './workspace/model';
import { WorkspaceRoot } from './workspace/WorkspaceRoot';
import {
  workspaceApply,
  updateTabState,
  actionToOp,
  workspaceGet,
  windowLabel,
  subscribeWorkspaceChanged,
  subscribeConnectionsChanged,
  subscribeTabCommand,
  setConnectionMeta,
  connectionList,
  detachTabToNewWindow,
  closeWorkspaceWindow,
  moveTabToWindow,
  flushTabState,
  cancelTabState,
  applyTabOp,
  renameTabState,
  hasPendingDocumentEdit,
  type WorkspaceChangedPayload,
  type ConnectionsChangedPayload,
  type ConnectionEntry,
} from './workspace/workspaceStore';
import { logFrontendError } from './lib/crashLog';
import {
  toPersistedTab,
  isEphemeralProfileId,
  toDisconnectedSnapshot,
  rebindConnection,
  toProfileSpaceId,
  toLiveSpaceId,
  materializeArrivingTab,
  carriedDocumentEdit,
  type PersistedWorkspace,
  type PersistedWindow,
  type PersistedTab,
} from './workspace/persistence';
import { ReconnectBanner } from './workspace/ReconnectBanner';
import { collectionTabsMatching } from './workspace/collectionTabs';
import { uniqueCollectionTabId } from './workspace/tabId';
import { rememberClosedTab, takeClosedTab, type ClosedTab } from './workspace/closedTabs';
import { tabCommandForKey, tabCommandFromMenu, targetTabId, type TabCommand } from './lib/tabShortcuts';
import { isMacPlatform } from './lib/shortcuts';
import { ContextMenu, type ContextMenuItem } from './components/ContextMenu';
import { CreateViewView } from './components/CreateViewView';
import { TransactionView } from './components/TransactionView';
import { hasQueuedOps, keepTransactionDrafts, renameTransactionDraft, retargetQueues } from './lib/transactionDrafts';
import { ValidationRulesView } from './components/ValidationRulesView';
import { GenerateView } from './components/GenerateView';
import { GridFsView } from './components/GridFsView';
import { MonitoringView } from './components/MonitoringView';
import { UserManagementView } from './components/UserManagementView';
import { TaskManager, type ExportTaskInfo } from './components/TaskManager';
import { ActivityPanel } from './components/ActivityPanel';
import { VaultGate } from './components/VaultGate';
import { UpdatePrompt, WhatsNew } from './components/UpdatePrompt';
import { DialogProvider, useDialogs } from './components/dialogs/DialogProvider';
import { formatBytes } from './lib/format';
import type { QueryCodeSpec } from './lib/queryCodeGen';
import type { IndexSuggestion } from './lib/indexSuggestions';
import { docToShell, shellToEjson } from './lib/shellDoc';
import { undoBaseline, undoCondition } from './lib/undoEdit';
import { undoTokens } from './lib/undoTokens';
import { recordWriteHistory, type DocumentWrite, type RestorePlan, type WriteHistoryEntry, type WriteOp } from './lib/writeHistory';
import { CollectionHistoryDialog, type HistoryTarget } from './components/CollectionHistoryDialog';
import { recordHistory, loadCollectionQueries, type SavedQueryBody } from './lib/queryStore';
import { clearNamespaceIndex, loadNamespaceIndex, matchesNamespaceScope } from './lib/paletteIndex';
import { CHECK_UPDATE_EVENT } from './components/UpdatePrompt';
import { confirmByTypedName } from './lib/typedNameConfirm';
import { detectAggregateWriteStage } from './lib/aggregateWriteStage';
import { recordLastConnected, uriWithAskedPassword, type ConnectionProfile } from './lib/connection';
import { save, open } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { FolderCode, GitCompareArrows, KeyRound, Radio, X, ChevronsRight, XSquare, Play, Settings, Terminal, Rocket, Download, Upload, Table2, Eye, HardDrive, Activity, Copy, Users, ListOrdered, ListChecks, DatabaseBackup, DatabaseZap, ShieldCheck, ExternalLink, MoveRight, Wand2, Lock, ShieldAlert, ScrollText } from 'lucide-react';
import logoMark from './assets/logo-mark.svg';
import { getBehaviorSettings, useBehaviorSettings } from './lib/behaviorSettings';
import { loadTabColors, saveTabColor, TAB_COLORS, tabColorCss, type TabColorId } from './lib/tabColors';

/** An edit or insert in progress, with everything true of it while it lasts.
 *
 *  All of it lives here rather than in the dialog because the dialog is a view
 *  of whichever tab is active: it unmounts when the user looks elsewhere and
 *  remounts on the way back. The draft came here first (#277), and the error
 *  and the pending save followed once it was clear they have the same lifetime
 *  — each was patched into the dialog separately and each went wrong in the
 *  same way, showing one tab's state on another or losing it in between (#326
 *  review). An edit ends when this object is replaced or removed, which is what
 *  makes "starting a new edit" and "clearing the last one's state" a single
 *  act. */
interface DocumentEdit {
  /** Identifies THIS edit, so a result can tell whether it is still the one.
   *
   *  The tab id is not enough. The dialog is non-modal and draggable, so the
   *  user can push it aside and start another insert on the same tab while the
   *  first save is still running — and a completion matched on tab alone would
   *  then clear the replacement's `saving`, write the old failure onto it, or
   *  close it and take its draft with it (#326 review). */
  id: string;
  mode: 'insert' | 'edit';
  initialJson: string;
  targetDoc: Record<string, any> | null;
  /** Live text. Kept here so it outlives the dialog unmounting on a tab switch. */
  draft: string;
  /** A save of THIS edit that failed, waiting to be seen by the tab that owns it. */
  error: string | null;
  /** True while this edit's save is in flight, so Save cannot fire twice. */
  saving: boolean;
}

/** A fresh identity for each edit, so a completion can name the one it belongs
 *  to. Same fallback as `queryStore`'s, for environments without `randomUUID`. */
const newEditId = (): string =>
  typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID()
    : /* v8 ignore next -- every engine the app runs on has randomUUID */
      `edit-${Date.now()}-${Math.random().toString(36).slice(2)}`;

export interface QueryTab {
  id: string;
  type: 'collection' | 'index' | 'indexes' | 'shell' | 'settings' | 'quickstart' | 'export' | 'import' | 'tasks' | 'activity' | 'schema' | 'create-view' | 'transaction' | 'gridfs' | 'monitoring' | 'users' | 'dump' | 'restore' | 'validation' | 'compare' | 'generate' | 'watch';
  connectionId: string;
  db: string;
  collection: string;
  indexName?: string;
  initialShellCommand?: string;
  exportSourceTabId?: string;
  results: any[];
  loading: boolean;
  error: string | null;
  explainResult: string | null;
  // Last executed query for this tab, so writes can refresh with the same view.
  lastQuery?: { filter: string; sort: string; projection: string; limit: number; skip: number };
  // Last executed aggregation pipeline, so an aggregate view refreshes as an aggregate.
  lastAggregate?: Record<string, unknown>[];
  // The collation whichever of the two ran last ran with.
  lastCollation?: Collation;
  // Results view mode, kept on the tab so it survives the grid remounting on
  // every run and the tab being switched away (#218).
  viewMode?: ViewMode;
  // Which results tab is showing, kept on the tab for the same reason as
  // viewMode: the grid remounts on every run (#281).
  resultsTab?: ResultsTab;
  // Table column widths the user dragged, kept on the tab for the same reason
  // again: re-running a query threw them away and every column snapped back to
  // its default, so widening a column to read a field had to be redone after
  // every run (#268). Keyed by column name, which is why this belongs to a tab
  // — a tab is one collection, and its columns are that collection's.
  columnWidths?: Record<string, number>;
  // The table's column order, hidden columns and sort: kept on the tab for the
  // same reason as the widths, since a tab that falls out of the keep-alive
  // budget (#345) unmounts its grid.
  columnLayout?: ColumnLayout;
  // An in-progress document edit belongs to the tab it was opened from, so it
  // survives a look at another tab and dies with this one (#277).
  documentEdit?: DocumentEdit;
  // What the results pager last asked for. The values travel with the revision
  // so the builder can never observe a new revision beside a stale page size —
  // see DocumentViewer's pagerRequest prop.
  pagerRequest?: { limit: number; skip: number; revision: number };
  // Bumped when App itself decides what the query bar shows (a pinned default
  // or a saved query loaded on open). Part of the viewer's key, so the bar is
  // rebuilt from the seeded builder state instead of keeping what it mounted with.
  builderSeed?: number;
  // Pagination count state.
  totalCount?: number;
  countLoading?: boolean;
  estimated?: boolean;
}

/// Stages that pass documents through unchanged, so the rows are still whole
/// stored documents with their real `_id`s and can be edited.
///
/// Anything else — `$group`, `$project`, `$replaceRoot`, `$unwind`, `$lookup`,
/// `$addFields` — reshapes the row or replaces its identity, so its `_id` may be
/// a group key rather than a document id and saving could hit an unrelated
/// document.
/** How long an edit stays frozen waiting for its tab's move to be reconciled.
 *
 *  A backstop, not a schedule: the freeze normally ends when the tab leaves
 *  this window, which is immediate. This is only so a move that never lands
 *  cannot leave an editor unusable for the rest of the session. */
const WINDOW_CHANGE_LOCK_MS = 10_000;

const DOCUMENT_PRESERVING_STAGES = new Set(['$match', '$sort', '$limit', '$skip']);

/** True when every stage of `pipeline` leaves documents intact. */
export function pipelineYieldsWholeDocuments(pipeline?: Record<string, unknown>[]): boolean {
  if (!pipeline || pipeline.length === 0) return true;
  return pipeline.every((stage) => {
    const keys = Object.keys(stage ?? {});
    return keys.length === 1 && DOCUMENT_PRESERVING_STAGES.has(keys[0]);
  });
}

/// True when a find projection replaces `_id` with a computed value, e.g.
/// `{"_id": "$email"}`. The row's `_id` is then not the document's, so a filter
/// built from it targets whatever happens to match. Only `1`/`0`/`true`/`false`
/// keep `_id` as the stored id; any other value is an aggregation expression.
export function projectionComputesId(projection?: string): boolean {
  const trimmed = (projection ?? '').trim();
  if (trimmed === '' || trimmed === '{}') return false;
  try {
    const parsed = JSON.parse(trimmed);
    if (typeof parsed !== 'object' || parsed === null || !('_id' in parsed)) return false;
    const value = (parsed as Record<string, unknown>)._id;
    return !(typeof value === 'number' || typeof value === 'boolean');
  } catch {
    // Unparseable: the backend refuses anyway, so withhold the action.
    return true;
  }
}

/// Whether a tab's rows are stored documents that row actions may target by
/// `_id`. False for reshaping pipelines, where `_id` may be a group key, and for
/// a find projection that computes `_id` — both make the row's id something other
/// than the stored document's, so editing or deleting would hit an unrelated one.
///
/// `DataGrid` offers the edit and delete actions only when the callbacks are
/// provided, so passing `undefined` withholds them rather than showing something
/// that would be refused.
function rowsAreStoredDocuments(tab: {
  lastAggregate?: Record<string, unknown>[];
  lastQuery?: { projection: string };
}): boolean {
  if (tab.lastAggregate) return pipelineYieldsWholeDocuments(tab.lastAggregate);
  return !projectionComputesId(tab.lastQuery?.projection);
}

const EMPTY_COLUMN_WIDTHS: Record<string, number> = {};
const EMPTY_COLUMN_LAYOUT: ColumnLayout = {};

/** The query a collection opens with. A function, not a constant: the page
 *  size comes from Settings → Behavior and must be read when the tab opens. */
const defaultQuery = () => ({
  filter: '{}',
  sort: '{}',
  projection: '{}',
  limit: getBehaviorSettings().pageSize,
  skip: 0,
});

/** What "Reopen Closed Tab" keeps of a tab: where it pointed and how it was
 *  queried, never its results, plan or draft (up to 20 of them stay in memory). */
export type ClosedTabSnapshot = Omit<
  QueryTab,
  | 'results' | 'loading' | 'error' | 'explainResult' | 'documentEdit' | 'pagerRequest'
  | 'builderSeed' | 'totalCount' | 'countLoading' | 'estimated' | 'initialShellCommand'
>;

export function closedTabSnapshot(tab: QueryTab): ClosedTabSnapshot {
  const {
    results, loading, error, explainResult, documentEdit, pagerRequest,
    builderSeed, totalCount, countLoading, estimated, initialShellCommand, ...snapshot
  } = tab;
  return snapshot;
}

// A cached/restored builder state may carry "{}" in the query/sort/projection
// fields (from workspaces saved before empties were blanked); normalize it to
// blank on read so those fields never display "{}". Passthrough for undefined.
function blankEmptyQueryFields(s: BuilderState | undefined): BuilderState | undefined {
  if (!s) return s;
  const blank = (v: string) => (v?.trim() === '{}' ? '' : v);
  return {
    ...s,
    filterQuery: blank(s.filterQuery),
    sortQuery: blank(s.sortQuery),
    projectionQuery: blank(s.projectionQuery),
  };
}

const isEmptyFilter = (s: string): boolean => {
  const t = (s || '').trim();
  return t === '' || t === '{}';
};

/** The configured MongoDB Database Tools directory (mongodump/mongorestore); '' means unset (use PATH). */
const getMongoToolsDir = (): string => {
  try {
    return localStorage.getItem(MONGO_TOOLS_DIR_KEY) || '';
  } catch {
    return '';
  }
};

// Describe whatever a tab last executed, for the DataGrid "Query Code" tab
// (rendered there as runnable driver code per language). Null before any run.
const buildTabQuerySpec = (tab: QueryTab): QueryCodeSpec | null => {
  const parse = (s: string): unknown => {
    try {
      return s.trim() ? JSON.parse(s) : {};
    } catch {
      return {};
    }
  };
  if (tab.lastAggregate) {
    return {
      db: tab.db,
      collection: tab.collection,
      query: { queryType: 'aggregate', pipeline: tab.lastAggregate, collation: tab.lastCollation },
    };
  }
  if (tab.lastQuery) {
    const q = tab.lastQuery;
    return {
      db: tab.db,
      collection: tab.collection,
      query: {
        queryType: 'find',
        filter: parse(q.filter),
        sort: parse(q.sort),
        projection: parse(q.projection),
        limit: q.limit,
        skip: q.skip,
        collation: tab.lastCollation,
      },
    };
  }
  return null;
};

/** The command a tab type cannot work without; on a connection that cannot run it, the tab is not mounted. */
const TAB_COMMANDS: Partial<Record<string, string>> = {
  indexes: 'list_indexes',
  schema: 'analyze_schema',
  'create-view': 'create_view',
  transaction: 'run_transaction',
  gridfs: 'list_gridfs_files',
  validation: 'set_validator',
  compare: 'start_compare',
  users: 'list_users',
  export: 'start_collection_export',
  import: 'start_import_task',
  dump: 'start_dump_task',
  restore: 'start_restore_task',
  generate: 'start_generate_task',
  watch: 'start_change_stream',
};

interface ActiveConnection {
  id: string;
  profileId: string;
  name: string;
  uri: string;
  color_tag?: string;
  /** True iff opened by the embedded MCP server's `connect` tool rather than a human (#98 Task 4). */
  viaMcp?: boolean;
  /**
   * Read-only / confirm-destructive production safeguard (#188), captured
   * at connect time. Type-only for now — populating this from
   * `connections-changed`/`connection_list` and rendering the banner off it
   * is Task 5; this field just needs to exist so that wiring compiles
   * against a stable shape.
   */
  mode?: 'normal' | 'read_only' | 'confirm_destructive';
}

/** Extract the auth username from a MongoDB connection URI; '' when there are no credentials. */
function usernameFromUri(uri: string): string {
  try {
    const { username } = new URL(uri);
    return username ? decodeURIComponent(username) : '';
  } catch {
    return '';
  }
}

const QUICK_START_TAB_ID = 'quickstart';

const createQuickStartTab = (): QueryTab => ({
  id: QUICK_START_TAB_ID,
  type: 'quickstart',
  connectionId: '',
  db: '',
  collection: '',
  results: [],
  loading: false,
  error: null,
  explainResult: null,
});

const TASKS_TAB_ID = 'tasks';

const createTasksTab = (): QueryTab => ({
  id: TASKS_TAB_ID,
  type: 'tasks',
  connectionId: '',
  db: '',
  collection: '',
  results: [],
  loading: false,
  error: null,
  explainResult: null,
});

const ACTIVITY_TAB_ID = 'activity';

const createActivityTab = (): QueryTab => ({
  id: ACTIVITY_TAB_ID,
  type: 'activity',
  connectionId: '',
  db: '',
  collection: '',
  results: [],
  loading: false,
  error: null,
  explainResult: null,
});

/**
 * The id of the tab that watches a namespace.
 *
 * The scope is encoded, not spelled with sentinel words: `database` and
 * `deployment` are legal MongoDB names, so a collection called `database` used
 * to produce the same tab id as its database-wide watch and the second target
 * could never be opened. Shared with the rename handlers, which have to mint
 * the same id — the generic tab id they would otherwise fall through to is the
 * ordinary collection tab's, and two tabs cannot share one.
 */
const watchTabId = (connectionId: string, dbName = '', collName = '') => {
  const scope = collName ? 'c' : dbName ? 'd' : 'x';
  return `watch.${scope}.${connectionId}.${dbName}.${collName}`;
};

const tabIconFor = (tab: QueryTab, isActive: boolean): React.ReactNode => {
  const className = isActive ? 'text-primary' : 'text-muted-foreground';
  const size = 11;
  switch (tab.type) {
    case 'index':
    case 'indexes':
      return <KeyRound size={size} className={className} />;
    case 'shell':
      return <Terminal size={size} className={className} />;
    case 'watch':
      return <Radio size={size} className={className} />;
    case 'settings':
      return <Settings size={size} className={className} />;
    case 'quickstart':
      return <Rocket size={size} className={className} />;
    case 'export':
      return <Download size={size} className={className} />;
    case 'import':
      return <Upload size={size} className={className} />;
    case 'tasks':
      return <ListChecks size={size} className={className} />;
    case 'activity':
      return <ScrollText size={size} className={className} />;
    case 'schema':
      return <Table2 size={size} className={className} />;
    case 'create-view':
      return <Eye size={size} className={className} />;
    case 'transaction':
      return <ListOrdered size={size} className={className} />;
    case 'gridfs':
      return <HardDrive size={size} className={className} />;
    case 'monitoring':
      return <Activity size={size} className={className} />;
    case 'users':
      return <Users size={size} className={className} />;
    case 'dump':
      return <DatabaseBackup size={size} className={className} />;
    case 'restore':
      return <DatabaseZap size={size} className={className} />;
    case 'validation':
      return <ShieldCheck size={size} className={className} />;
    case 'compare':
      return <GitCompareArrows size={size} className={className} />;
    case 'generate':
      return <Wand2 size={size} className={className} />;
    default:
      return <FolderCode size={size} className={className} />;
  }
};

export const tabLabelFor = (
  tab: QueryTab,
  connectionName: (connectionId: string) => string,
  t: TFunction,
  openTabs: QueryTab[] = [tab]
): string => {
  switch (tab.type) {
    case 'index':
      return `${tab.collection}.${tab.indexName}`;
    case 'indexes':
      return t('tabs.indexes', { collection: tab.collection });
    case 'shell':
      return `mongosh: ${tab.collection || tab.db}`;
    case 'watch':
      // Both are empty for a deployment-wide watch, which rendered as
      // "Watch: " — and several of them, one per connection, were
      // indistinguishable.
      return t('tabs.watch', {
        target: tab.collection || tab.db || connectionName(tab.connectionId),
      });
    case 'settings':
      return t('tabs.settings');
    case 'quickstart':
      return t('tabs.quickStart');
    case 'export':
      return t('tabs.export', { collection: tab.collection });
    case 'import':
      return t('tabs.import', { collection: tab.collection });
    case 'tasks':
      return t('tabs.tasks');
    case 'activity':
      return t('tabs.activity');
    case 'schema':
      return t('tabs.schema', { collection: tab.collection });
    case 'create-view':
      return t('tabs.createView', { db: tab.db });
    case 'transaction':
      return t('tabs.transaction', { db: tab.db });
    case 'gridfs':
      return t('tabs.gridfs', { collection: tab.collection });
    case 'monitoring':
      return t('tabs.monitor', { name: connectionName(tab.connectionId) });
    case 'users':
      return t('tabs.users', { name: connectionName(tab.connectionId) });
    case 'dump':
      return t('tabs.dump', { name: tab.db || connectionName(tab.connectionId) });
    case 'restore':
      return t('tabs.restore', { name: connectionName(tab.connectionId) });
    case 'validation':
      return t('tabs.validation', { collection: tab.collection });
    case 'compare':
      return t('tabs.compare', { collection: tab.collection });
    case 'generate':
      return t('tabs.generate', { name: tab.collection || tab.db });
    default: {
      const collisions = openTabs.filter(
        candidate => candidate.type === 'collection' && candidate.collection === tab.collection
      );
      if (collisions.length < 2) return tab.collection;

      const namespaceCollides = collisions.some(
        candidate => candidate.id !== tab.id && candidate.db === tab.db
      );
      return namespaceCollides
        ? `${connectionName(tab.connectionId)} / ${tab.db}:${tab.collection}`
        : `${tab.db}:${tab.collection}`;
    }
  }
};

export const tabTooltipFor = (
  tab: QueryTab,
  connectionName: (connectionId: string) => string
): string | undefined => tab.type === 'collection'
  ? `${connectionName(tab.connectionId)} / ${tab.db}.${tab.collection}`
  : undefined;

const tabColorLabel = (t: TFunction, color: TabColorId): string => {
  switch (color) {
    case 'slate': return t('shell:workspaceTabBar.contextMenu.tabColors.slate');
    case 'red': return t('shell:workspaceTabBar.contextMenu.tabColors.red');
    case 'orange': return t('shell:workspaceTabBar.contextMenu.tabColors.orange');
    case 'amber': return t('shell:workspaceTabBar.contextMenu.tabColors.amber');
    case 'green': return t('shell:workspaceTabBar.contextMenu.tabColors.green');
    case 'blue': return t('shell:workspaceTabBar.contextMenu.tabColors.blue');
    case 'violet': return t('shell:workspaceTabBar.contextMenu.tabColors.violet');
  }
};

/**
 * Tab types that operate on a live connection — everything except
 * `settings`/`quickstart`/`tasks`, which render regardless of (or without)
 * any particular connection. `renderTabContent`'s mode banner (#188 Task 5)
 * only mounts for these, matching the plan's "skip settings/quickstart/tasks"
 * instruction.
 */
const CONNECTION_TAB_TYPES = new Set<QueryTab['type']>([
  'collection',
  'index',
  'indexes',
  'shell',
  'export',
  'import',
  'schema',
  'create-view',
  'transaction',
  'gridfs',
  'monitoring',
  'users',
  'dump',
  'restore',
  'validation',
  'compare',
  'generate',
]);

/**
 * A short human hint for a FOREIGN window's tab-context-menu entry (Phase 3
 * Task 5's "Move to Window" list) — the collection/kind of that window's
 * currently active tab, resolved from the same `PersistedWorkspace` snapshot
 * `lastWorkspaceRef` already carries (no extra IPC round trip). `null` when
 * unresolvable (window has no focused pane's active tab, or that tab id
 * isn't in the flat `tabs[]` list — e.g. a not-yet-mirrored write race);
 * callers fall back to the bare window id in that case.
 */
function activeTabHintFor(win: PersistedWindow, allTabs: PersistedTab[], t: TFunction): string | null {
  const pane = findPane(win.splitTree, win.focusedPaneId);
  const activeId = pane?.activeTabId;
  if (!activeId) return null;
  const tab = allTabs.find((t) => t.id === activeId);
  if (!tab) return null;
  if (tab.type === 'quickstart') return t('tabs.quickStart');
  return tab.collection || tab.type;
}

function Workspace() {
  const { toast, confirm, prompt } = useDialogs();
  const { t } = useTranslation('common');
  // Settings → Behavior: the view a tab shows until it picks one of its own.
  const { defaultViewMode } = useBehaviorSettings();
  // Command palette action titles/keywords live in `shell` alongside the
  // rest of the palette's copy (see src/locales/{en,de}/shell.json), not
  // `common` — a second hook since `t` above is bound to `common`.
  const { t: tShell, i18n: shellI18n } = useTranslation('shell');
  const { config, resolvedMode, setMode, setSpacingDensity, resetZoom } = useTheme();
  const density = config.spacingDensity;
  // Phase 3 Task 4: every window runs this same component — `isMainWindow`
  // gates the behaviors that only make sense for the primary window
  // (quickstart resurrection, restore-driven secondary-window spawning).
  // `windowLabel()` is memoized process-wide (see workspaceStore.ts), so
  // this is stable for the component's whole lifetime.
  const isMainWindow = windowLabel() === 'main';
  // Open the Quick Start tab by default so the app never starts on a blank canvas.
  const [tabs, setTabs] = useState<QueryTab[]>([createQuickStartTab()]);
  const [tabColors, setTabColors] = useState(loadTabColors);
  // Foreign-event reconciliation (below) runs inside a `listen` callback
  // captured once at mount — it can never see a fresh `tabs` STATE value
  // from that closure, same staleness problem `activeConnectionsRef` exists
  // to solve for `handleBuilderStateChange`. Mirrors `tabs` on every change,
  // in a layout effect for the reason given on `activeConnectionsRef` below.
  const tabsRef = useRef<QueryTab[]>(tabs);
  // Which saved edit's Undo still works: only the latest (see undoEditAction).
  const latestUndoRef = useRef(0);
  const undoTokensRef = useRef(undoTokens(latestUndoRef));
  // The tab of each Undo that is current or could come back (a refused save
  // gives the one before it back). When a tab goes to another window, its
  // edits go with it, so all of its Undos here retire for good.
  // ponytail: one entry per save for the window's lifetime; prune if it matters.
  const undoTabsRef = useRef(new Map<number, string>());
  // The document each offered Undo restores (see docKey), so deleting it can
  // retire that Undo and no other.
  const undoDocsRef = useRef(new Map<number, string>());
  const retireUndoForTab = (tabId: string) => {
    for (const [token, id] of undoTabsRef.current) if (id === tabId) undoTabsRef.current.delete(token);
  };
  // The undo write in flight, if any: a save waits for it, so the save lands
  // last and the undo cannot overwrite it.
  const undoWriteRef = useRef<Promise<unknown>>(Promise.resolve());
  // How many undo writes are out. A save made meanwhile was edited from the
  // row as it was before the undo, so its own Undo would put back the wrong
  // values: it gets none.
  const undoInFlightRef = useRef(0);
  // Each document write, and each Update Many on or sync into a collection, takes the next
  // number in a sequence when it lands on the server, failed or not (a failed
  // bulk update may have written part of it), and counts as out from when it
  // is sent until the grid is refreshed after it. Each tab keeps the number
  // current when its rows were last requested and arrived; each document
  // dialog, the number when it opened. A row written after that, or while a
  // write to it is out, may be from before that write, and an Undo made from
  // it would put back stale values or erase the other write: the save gets
  // none. Neither does one from a tab whose rows have not loaded since, or a
  // dialog with no number here (from another window, or open across a rename).
  // ponytail: entries for the window's lifetime; prune if it matters.
  const writeSeqRef = useRef(0);
  const lastWriteRef = useRef(new Map<string, number>());
  const pendingWritesRef = useRef(new Map<string, number>());
  const rowsLoadedAtRef = useRef(new Map<string, number>());
  const writesAtOpenRef = useRef(new Map<string, number | null>());
  const bulkKey = (tab: Pick<QueryTab, 'connectionId' | 'db' | 'collection'>) => `${tab.connectionId}\u0000${tab.db}\u0000${tab.collection}`;
  const docKey = (tab: QueryTab, target: Record<string, any> | null | undefined) =>
    `${bulkKey(tab)}\u0000${JSON.stringify(target?._id)}`;
  const bump = (counts: Map<string, number>, key: string, by: number) => counts.set(key, (counts.get(key) ?? 0) + by);
  const beginWrite = (key: string) => bump(pendingWritesRef.current, key, 1);
  const writeLanded = (key: string) => lastWriteRef.current.set(key, ++writeSeqRef.current);
  const endWrite = (key: string) => bump(pendingWritesRef.current, key, -1);
  /** Whether `target` may have been written since `since`, or is being written. */
  const writtenSince = (tab: QueryTab, target: Record<string, any> | null | undefined, since: number | null | undefined) =>
    since == null ||
    [docKey(tab, target), bulkKey(tab)].some(
      (key) => (pendingWritesRef.current.get(key) ?? 0) > 0 || (lastWriteRef.current.get(key) ?? 0) > since
    );
  /** Taken as a tab's rows are requested; call what it returns once they arrive. */
  const rowsRequested = (tabId: string) => {
    const at = writeSeqRef.current;
    return () => rowsLoadedAtRef.current.set(tabId, at);
  };
  const documentEditFlushRef = useRef<(() => boolean) | null>(null);
  useLayoutEffect(() => {
    tabsRef.current = tabs;
  }, [tabs]);
  const [layout, dispatchLayout] = useReducer(
    workspaceReducer,
    undefined,
    () => createInitialLayout([QUICK_START_TAB_ID], QUICK_START_TAB_ID),
  );
  // `dispatchWorkspace` (below) needs to know, synchronously, whether an
  // action it's about to mirror to the backend is one the frontend reducer
  // itself no-opped on — but `layout` above is a render-scope closure value,
  // stale for every dispatch after the first in a single synchronous handler
  // (multiple `dispatchWorkspace` calls in one tick, e.g. a rename storm,
  // all fire before React re-renders and refreshes `layout`). `layoutRef`
  // mirrors `layout` on every render (assignment during render, not an
  // effect — the correct value once React settles) AND is advanced
  // optimistically inside `dispatchWorkspace` itself right after each
  // dispatch, so a second dispatch in the same tick compares against the
  // first dispatch's result, not the stale pre-tick value. #97 phase 2 final
  // review Fix 3.
  const layoutRef = useRef(layout);
  layoutRef.current = layout;
  const focusedPane = findPane(layout.root, layout.focusedPaneId);
  const activeTabId = focusedPane?.activeTabId ?? null;
  if (import.meta.env.DEV) {
    const known = new Set(tabs.map(t => t.id));
    const layoutIds = allTabIds(layout);
    for (const id of layoutIds) {
      if (!known.has(id)) console.error(`workspace layout references unknown tab: ${id}`);
    }
    const inLayout = new Set(layoutIds);
    const orphans = tabs.map(t => t.id).filter(id => !inLayout.has(id));
    if (orphans.length > 0) {
      console.error(`tabs[] contains ids missing from workspace layout: ${orphans.join(', ')}`);
    }
  }
  const tabBuilderStateCache = useRef(new Map<string, BuilderState>());
  // Per-tab AI helper state (#221): transcript + whether the panel is open.
  // A collection tab that falls out of its pane's keep-alive budget (#345)
  // unmounts DocumentViewer (and with it AIChatPanel), so both must live here —
  // same pattern as `tabBuilderStateCache` (#120).
  // Open state survives tab switches; only the panel close control (or opening
  // the query builder) turns it off.
  const tabChatCache = useRef(
    new Map<string, { messages: ChatMessage[]; isOpen: boolean; chatId?: string }>()
  );
  const closedTabsRef = useRef<ClosedTab<ClosedTabSnapshot, BuilderState>[]>([]);
  // Workspace-store mirroring plumbing (Phase 2 Task 5). Mirroring starts
  // DISABLED — the restore effect below is the only thing allowed to turn it
  // on, once workspace_get has resolved (snapshot applied or none found).
  // Starting it true would let the initial-render quickstart state (or
  // anything the user clicks before the restore settles) mirror to the
  // backend store as "new" ops, potentially clobbering a legitimate snapshot
  // a previous session already wrote before this GET resolves.
  const mirroringEnabledRef = useRef(false);
  // Tab ids the backend holds only as a placeholder: `toPersistedTab` returned
  // null (export/import/generate tabs, and any tab on an unsaved connection),
  // so their open_tab was mirrored without a tab model. The backend's layout
  // tree has the id, its `tabs[]` does not, and the id never reaches disk.
  // Every layout op on them is mirrored like any other tab's: a pane folds when
  // its last tab leaves, so both trees must count the same tabs (#370). Only
  // what needs a model (state patches, moving to another window) consults this.
  const unmirroredTabIdsRef = useRef(new Set<string>());
  // Guards `closeWorkspaceWindow()` (Phase 3 Task 5) against firing twice
  // for the same close: the remote-close reconciliation branch's own
  // `setTabs([])` flips `tabs.length` to 0, which would otherwise
  // independently re-trigger the tabs-empty effect's `closeWorkspaceWindow()`
  // call too. The backend command is idempotent either way (a second
  // `WindowClosed` apply for an already-removed window no-ops), but there is
  // no reason to fire the IPC call twice for one logical close.
  const windowClosingRef = useRef(false);
  // Set when this window boots empty because another one has Quick Start, so
  // the tabs-empty effect lets that stand. Bringing Quick Start back would
  // focus a window that is still being recreated, and open it twice.
  const bootedEmptyRef = useRef(false);
  // The most recent full backend `Workspace` document (Phase 3 Task 4) —
  // seeded from `workspace_get` at boot, kept current by every accepted
  // `workspace-changed` event thereafter (self-origin or not; see the
  // reconciliation effect below). Two consumers: the foreign-event
  // reconciliation itself, and `dispatchWorkspace`'s cross-window open
  // dedupe (a tab already open in ANOTHER window's tree must not be opened
  // here too — see its own comment). `lastSeenRevisionRef` guards against
  // applying an out-of-order/replayed event (revision <= what's already
  // been applied is dropped).
  const lastWorkspaceRef = useRef<PersistedWorkspace | null>(null);
  const lastSeenRevisionRef = useRef(-1);
  const [activeConnections, setActiveConnections] = useState<ActiveConnection[]>([]);
  // `handleBuilderStateChange` below is a `useCallback` with an empty deps
  // array (a stable identity for DocumentViewer), so it can never see a
  // fresh `activeConnections` STATE value from its closure — it would stay
  // pinned at mount's `[]` forever. A ref mirrors the state on every change
  // so the callback can read the current connections via `.current` instead.
  //
  // A layout effect, not a passive one: the `connections-changed` listener
  // reads this ref too, and React runs passive effects in a task it schedules
  // after the commit. A broadcast handled in between found a just-opened
  // connection already on screen but missing here, so it skipped the
  // self-heal re-announce for it. A layout effect runs inside the commit, so
  // no event can see the DOM and this ref disagree.
  const activeConnectionsRef = useRef<ActiveConnection[]>(activeConnections);
  useLayoutEffect(() => {
    activeConnectionsRef.current = activeConnections;
  }, [activeConnections]);
  // Every CONNECTION id this window has ever learned about from a
  // `connections-changed` broadcast OR the boot-time `connection_list` seed
  // (final whole-branch review, Fix 3; keyed by connection id, not
  // profileId, per the closing review's residual fix) — NOT from this
  // window's own local connects, which never touch it. Gates the removal
  // branch of the `connections-changed` listener below: a LOCAL connection
  // absent from a broadcast is only ever torn down if its own id was
  // previously SEEN live in some earlier broadcast. Without this, a
  // connection THIS window just opened itself (added to `activeConnections`
  // synchronously, but whose `set_connection_meta` hasn't landed
  // backend-side yet) looks identical to a genuinely-removed one the moment
  // an unrelated broadcast arrives — e.g. some other window
  // connecting/disconnecting something else — and would otherwise have its
  // tabs killed by a broadcast that has nothing to do with it.
  //
  // Keyed by connection id rather than profileId (closing review): a
  // profileId-keyed gate has a race once two rows can exist for the same
  // profile (final fix wave, agent-connection visibility) — a window opens
  // `connect_db` for profile P (local row added optimistically, id not yet
  // announced backend-side) and, before its own `set_connection_meta`
  // lands, a broadcast arrives carrying a DIFFERENT row for P (an agent
  // `connect`, or a second window). A profileId-keyed gate would mark P
  // "seen" off that unrelated row, and the removal loop below — seeing the
  // local id absent from that same broadcast — would tear down the user's
  // just-opened, still-live connection and close its tabs. Keying by
  // connection id means that broadcast never marks the local (still
  // unannounced) id as seen, so it falls through to the self-heal branch
  // (re-announce via `setConnectionMeta`) instead.
  const seenConnectionIdsRef = useRef<Set<string>>(new Set());
  // Shared by every `update_tab_state` emission site (handleBuilderStateChange
  // here, plus handleExecuteQuery/handleExecuteAggregate below): skips
  // unmirrored tabs and translates the live id to profile-space before
  // handing off to `updateTabState`, exactly like `dispatchWorkspace`'s
  // `actionToOp(..., activeConnections)` calls do for layout ops — see
  // persistence.ts's "Global Constraint" note. `connections` is threaded in
  // by each call site rather than closed over here so the memoized
  // `handleBuilderStateChange` below can supply the always-fresh
  // `activeConnectionsRef.current` instead of a potentially-stale closure.
  const mirrorUpdateTabState = (
    tabId: string,
    connections: ActiveConnection[],
    patch: Parameters<typeof updateTabState>[1]
  ) => {
    // Mirroring gate (#97 phase 2 final review Fix 5): airtight against the
    // same restore-race `dispatchWorkspace` guards against below — before
    // the session-restore effect flips `mirroringEnabledRef` on, an
    // `update_tab_state` mirror (builder-state edits, query/aggregate
    // refreshes) must be dropped too, not just layout ops.
    if (!mirroringEnabledRef.current) return;
    if (unmirroredTabIdsRef.current.has(tabId)) return;
    updateTabState(toProfileSpaceId(tabId, connections), patch);
  };
  const handleBuilderStateChange = useCallback((tabId: string, state: BuilderState) => {
    tabBuilderStateCache.current.set(tabId, state);
    mirrorUpdateTabState(tabId, activeConnectionsRef.current, { builderState: state });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const handleViewModeChange = useCallback((tabId: string, mode: ViewMode) => {
    setTabs((prev) => prev.map((t) => (t.id === tabId ? { ...t, viewMode: mode } : t)));
  }, []);
  const handleResultsTabChange = useCallback((tabId: string, resultsTab: ResultsTab) => {
    setTabs((prev) => prev.map((t) => (t.id === tabId ? { ...t, resultsTab } : t)));
  }, []);
  const handleColumnWidthsChange = useCallback(
    (tabId: string, columnWidths: Record<string, number>) => {
      setTabs((prev) => prev.map((t) => (t.id === tabId ? { ...t, columnWidths } : t)));
    },
    []
  );
  const handleColumnLayoutChange = useCallback((tabId: string, columnLayout: ColumnLayout) => {
    setTabs((prev) => prev.map((t) => (t.id === tabId ? { ...t, columnLayout } : t)));
  }, []);
  const handleChatMessagesChange = useCallback((tabId: string, messages: ChatMessage[]) => {
    const prev = tabChatCache.current.get(tabId);
    tabChatCache.current.set(tabId, { ...prev, messages, isOpen: prev?.isOpen ?? false });
  }, []);
  const handleAIHelperOpenChange = useCallback((tabId: string, isOpen: boolean) => {
    const prev = tabChatCache.current.get(tabId);
    tabChatCache.current.set(tabId, { ...prev, messages: prev?.messages ?? [], isOpen });
  }, []);
  /** Which stored conversation a tab has open — the transcript itself lives in
   *  the backend chat store, not here. */
  const handleAIChatIdChange = useCallback((tabId: string, chatId: string) => {
    const prev = tabChatCache.current.get(tabId);
    tabChatCache.current.set(tabId, {
      messages: prev?.messages ?? [],
      isOpen: prev?.isOpen ?? false,
      chatId,
    });
  }, []);
  const [profilesRefreshKey, setProfilesRefreshKey] = useState(0);
  const [isConnectionModalOpen, setIsConnectionModalOpen] = useState(false);
  // What each connection made through an MQLens Server cannot run, by
  // connection id, from the latest connection list.
  const [serverConnections, setServerConnections] = useState<Map<string, RemoteConnectionInfo>>(new Map());
  const noteServerConnections = (connections: ConnectionEntry[]) =>
    setServerConnections(new Map(connections.flatMap((c) => (c.server ? [[c.id, c.server] as const] : []))));
  const isCommandBlocked = (connectionId: string, command: string) =>
    serverConnections.get(connectionId)?.blockedCommands.includes(command) ?? false;
  const isBlockedByRole = (connectionId: string, command: string) =>
    serverConnections.get(connectionId)?.roleBlockedCommands?.includes(command) ?? false;
  // Whether the connection manager opens on the MQLens Server accounts.
  const [connectionModalServer, setConnectionModalServer] = useState(false);
  const [settingsInitialTab, setSettingsInitialTab] = useState<SettingsTabId | undefined>();

  // (final fix wave, agent-connection visibility) `viaMcp` entries dedupe by
  // CONNECTION id only, never by `profileId`: an MCP agent's `connect` to a
  // profile that already has a live human connection must still get its own
  // sidebar row (badged "via MCP") rather than being silently dropped —
  // previously the profileId dedupe below meant a second connection to an
  // already-connected profile was a live backend connection NO window ever
  // displayed, since it never made it into `activeConnections` at all. A
  // non-MCP entry keeps the original profileId dedupe (a human never opens
  // two simultaneous connections to the same profile from one path).
  // `mode` (#188 Task 3): the connection's read-only/confirm-destructive
  // safeguard, captured at connect time. `ActiveConnection.mode` was
  // type-only until now — this is the minimal threading needed so the
  // destructive-op call sites below (`handleDeleteMany`/`handleUpdateMany`)
  // can read a real value via `activeConnections.find(...).mode` instead of
  // always seeing `undefined`. Full UI consumption (persistent banner,
  // sidebar badge) is Task 5.
  const addActiveConnection = (
    id: string,
    name: string,
    uri: string,
    profileId: string,
    color_tag?: string,
    viaMcp?: boolean,
    mode?: ActiveConnection['mode']
  ) => {
    if (!viaMcp) recordLastConnected(profileId);
    setActiveConnections((prev) => {
      if (prev.some((c) => c.id === id)) return prev;
      if (!viaMcp && prev.some((c) => c.profileId === profileId)) return prev;
      return [...prev, { id, profileId, name, uri, color_tag, viaMcp, mode }];
    });
  };

  // Shared by every path that can hand a profile its first live connection
  // id in a session — `handleReconnectProfile`, `handleQuickConnect`, and the
  // ConnectionManager `onConnect` handler (#97 phase 2 final review Fix 1 /
  // Fix 2). Any restored-but-disconnected tab for `profileId` still carries
  // a `profile:<profileId>` id/connectionId (see persistence.ts's Global
  // Constraint note) and renders a ReconnectBanner (App.tsx's
  // `renderTabContent` keys the banner purely off that prefix) until it's
  // rebound onto `liveId`. Calling this from all three connect paths — not
  // just the banner's own onReconnect — means a normal quick-connect/
  // ConnectionManager connect clears those banners immediately instead of
  // leaving them stale until clicked; a stale banner click would otherwise
  // call `connect_db` a SECOND time for a profile that's already connected
  // (`addActiveConnection` dedupes by profileId, so that second id would
  // never land in `activeConnections` — every tab rebound to it becomes
  // unreachable, and every later mirror for those tabs ships a live id the
  // backend can't translate back to profile-space).
  //
  // Reads `layoutRef.current`, not the `layout` render-scope closure
  // (Phase 3 Task 4): the `connections-changed` reconciliation effect below
  // calls this from a `listen` callback captured once at mount, where
  // `layout` would be frozen at its mount-time value forever. `layoutRef`
  // is the same mutable ref object across every render, so reading
  // `.current` always sees whatever the component most recently committed,
  // regardless of which render's closure is doing the reading — identical
  // behavior to before for every existing (render-fresh) call site.
  const rebindProfileTabs = (
    profileId: string,
    liveId: string
  ): { pairs: Array<{ oldId: string; newId: string }>; idMap: Map<string, string> } => {
    const oldPrefix = `profile:${profileId}`;
    const pairs = rebindConnection(oldPrefix, liveId, allTabIds(layoutRef.current));
    if (pairs.length === 0) return { pairs, idMap: new Map() };

    const idMap = new Map(pairs.map((p) => [p.oldId, p.newId]));
    setTabs((prev) =>
      prev.map((t) => {
        const renamedId = idMap.get(t.id);
        return renamedId ? { ...t, id: renamedId, connectionId: liveId } : t;
      })
    );

    // Re-key any cached builder state (Fix 2): the session-restore effect
    // seeds `tabBuilderStateCache` under profile-space tab ids. Without
    // re-keying here, a rebind silently drops as-typed query-builder state
    // for the rebound tab — a cache MISS under the new id, and a leaked
    // entry under the now-dead old one — in the only flow that could ever
    // surface it (a restored tab that still has unsaved builder state).
    for (const { oldId, newId } of pairs) {
      const bs = tabBuilderStateCache.current.get(oldId);
      if (bs) {
        tabBuilderStateCache.current.set(newId, bs);
        tabBuilderStateCache.current.delete(oldId);
      }
      const chat = tabChatCache.current.get(oldId);
      if (chat) {
        tabChatCache.current.set(newId, chat);
        tabChatCache.current.delete(oldId);
        // And the open-chat claim, whose owner token is built from the tab id.
        // Left under the profile-space id it would keep the conversation marked
        // as open, the rebound tab would be refused it, and closing that tab
        // would release only the new owner.
        if (chat.chatId) void transferChatClaim(chat.chatId, oldId, newId);
      }
      // The in-flight request follows the tab; dropping it here would lose a
      // reply that is already on its way.
      renameChatRequest(oldId, newId);
      // So does the shell session — it is a live process, and leaving it under
      // the dead id would strand it while the rebound tab spawned another.
      renameShellSession(oldId, newId);
      renameTransactionDraft(oldId, newId);
    }

    // Dispatched straight to the layout reducer via `dispatchLayout`,
    // bypassing `dispatchWorkspace`'s mirror entirely — not a "skip mirror"
    // option, a raw dispatch. The backend store must stay in
    // `profile:<id>` id space (persistence.ts's Global Constraint note):
    // that's what the NEXT restart needs to restore from. Mirroring these
    // renames would leave the backend holding this session's live
    // connection id, which is worthless the moment the app closes.
    pairs.forEach(({ oldId, newId }) => dispatchLayout({ type: 'rename_tab', oldId, newId }));

    return { pairs, idMap };
  };

  // Shared "a live connection this window doesn't have locally yet" path
  // (final whole-branch review, Fix 2) — the connections-changed listener's
  // addition loop below AND the boot-time `connection_list` seed both funnel
  // through here, so a spawned window's very first paint and every later
  // broadcast add/rebind identically: `addActiveConnection` (dedupes by
  // profileId) plus `rebindProfileTabs` (rebinds any restored `profile:<id>`
  // tab onto the live id, same as `handleQuickConnect`/`handleReconnectProfile`
  // do after their own `connect_db`). Also updates `seenConnectionIdsRef`
  // (Fix 3; connection-id-keyed per the closing review) for every entry's
  // own id, regardless of whether it was new — a boot seed or broadcast
  // that mentions a connection is evidence that SPECIFIC connection is
  // being actively tracked, whether or not this window happens to already
  // have it locally. Deliberately NOT `entry.profileId` — see
  // `seenConnectionIdsRef`'s own doc comment for the teardown race that
  // profileId-keying opened up.
  const applyConnectionsAdditions = (connections: ConnectionEntry[]) => {
    for (const entry of connections) seenConnectionIdsRef.current.add(entry.id);
    const localById = new Map(activeConnectionsRef.current.map((c) => [c.id, c]));
    const localByProfile = new Map(activeConnectionsRef.current.map((c) => [c.profileId, c]));
    for (const entry of connections) {
      if (localById.has(entry.id)) continue; // already have exactly this connection row
      // A non-viaMcp entry still dedupes by profileId (unchanged): the
      // backend never hands out two ids for the same human-facing profile
      // connection. A viaMcp entry does NOT — see `addActiveConnection`'s
      // doc comment (final fix wave, agent-connection visibility) — so it
      // always reaches `addActiveConnection` below, which is itself the
      // authority on whether this exact row already exists.
      if (!entry.viaMcp && localByProfile.has(entry.profileId)) continue;
      addActiveConnection(entry.id, entry.name, '', entry.profileId, undefined, entry.viaMcp, entry.mode);
      rebindProfileTabs(entry.profileId, entry.id);
    }
  };

  // profileId -> profileName for every restored-but-not-yet-reconnected tab,
  // captured from the persisted snapshot at restore time. RestoredTab (what
  // toDisconnectedSnapshot hands back) deliberately drops profileName — it's
  // a structural subset of QueryTab, which has no such field — so this is the
  // only place ReconnectBanner's label can come from until the tab reconnects.
  const [restoredProfileNames, setRestoredProfileNames] = useState<Map<string, string>>(new Map());
  // Per-profile Reconnect busy/error state, keyed by profileId. Shared across
  // every ReconnectBanner instance for that profile (a profile's tabs can be
  // spread across multiple panes), so one click's busy/error state is visible
  // on all of them, and a second click while busy is a no-op (guarded below).
  const [reconnectState, setReconnectState] = useState<Map<string, { busy: boolean; error: string | null }>>(
    new Map()
  );
  // `reconnectState` is a render-captured snapshot — two ReconnectBanners for
  // the same profile (or a fast double-click on one) can both read `busy:
  // false` before either's `setReconnectState({busy:true})` has committed and
  // re-rendered, so the `reconnectState.get(profileId)?.busy` check alone
  // lets both calls through and fires `connect_db` twice (a leaked
  // connection). This ref is checked-and-set synchronously at the top of
  // `handleReconnectProfile`, before any `await`, so the second caller in the
  // same microtask/click burst sees it immediately — `reconnectState` stays
  // as the UI-facing (render-driven) busy/error source of truth.
  const reconnectBusyRef = useRef(new Set<string>());
  const patchReconnectState = (profileId: string, patch: Partial<{ busy: boolean; error: string | null }>) => {
    setReconnectState((prev) => {
      const next = new Map(prev);
      const cur = next.get(profileId) ?? { busy: false, error: null };
      next.set(profileId, { ...cur, ...patch });
      return next;
    });
  };

  // Session restore (Phase 2 Task 6). Runs once on mount: pulls whatever
  // workspace.json snapshot the backend has and, if it holds at least one
  // persisted tab, swaps the default Quick Start state for it — every
  // restored tab renders disconnected (ReconnectBanner) until its profile
  // reconnects. `restoredRef` guards against React 18 StrictMode's double-
  // invoke of effects in dev: the ref is set synchronously before the first
  // await, so a second invocation of this same effect (same component
  // instance, refs persist across it) returns immediately instead of firing
  // a second workspace_get / hydrate / mirroring-enable.
  //
  // Chosen behavior for a "slow disk" race (snapshot resolves AFTER the user
  // has already clicked around while mirroring was still suppressed): hydrate
  // wins and clobbers whatever the user did. workspace_get is a local file
  // read the backend caches after the first call, so the realistic window is
  // milliseconds at app boot, and merging "whatever the user did in that
  // window" with a persisted snapshot is a lot of complexity for an edge case
  // this narrow — losing a few clicks from before the very first paint has
  // settled is an acceptable trade for a wholesale, easy-to-reason-about
  // restore.
  // Phase 3 Task 4: every window boots from the SAME `workspace_get` call
  // but hydrates only ITS OWN slice — `toDisconnectedSnapshot(ws,
  // windowLabel())` selects the window entry matching this label (default
  // `"main"`) instead of always reading `windows[0]`, and filters
  // `ws.tabs` (a flat list shared across every window) down to the ids
  // this window's tree actually references.
  const restoredRef = useRef(false);
  useEffect(() => {
    if (restoredRef.current) return;
    restoredRef.current = true;
    (async () => {
      // Placeholder ids a previous renderer of this window left in the backend's
      // tree. `toDisconnectedSnapshot` folds them out here; the backend is told
      // to do the same below, or the two trees part at boot (#370).
      let staleIds: string[] = [];
      let keepsBootTabs = isMainWindow;
      try {
        const ws = await workspaceGet();
        // Guards against more than a bare `null`/absent snapshot — a
        // malformed or unexpectedly-shaped response (e.g. a test harness's
        // untyped default mock) must not seed `lastWorkspaceRef` with
        // something whose `.windows` isn't actually an array, which the
        // dedupe check and reconciliation effect both assume.
        const wsValid = !!ws && Array.isArray(ws.tabs) && Array.isArray(ws.windows);
        if (wsValid) {
          // Seed the cross-window view (dedupe's `lastWorkspaceRef`,
          // reconciliation's `lastSeenRevisionRef`) from the FULL document,
          // regardless of whether THIS window ends up with any tabs of its
          // own — both need to see every window, not just this one.
          lastWorkspaceRef.current = ws;
          lastSeenRevisionRef.current = typeof ws.revision === 'number' ? ws.revision : -1;
        }
        if (wsValid) {
          const snapshot = toDisconnectedSnapshot(ws, windowLabel());
          const own = ws.windows.find((w) => w.id === windowLabel());
          const modelIds = new Set(ws.tabs.map((t) => t.id));
          staleIds = own
            ? allTabIds({ root: own.splitTree, focusedPaneId: own.focusedPaneId }).filter((id) => !modelIds.has(id))
            : [];
          if (snapshot.tabs.length > 0) {
            keepsBootTabs = false;
            setTabs(snapshot.tabs as QueryTab[]);
            // Clear first: `hydrate` wholesale-replaces `tabs` (see the
            // "hydrate wins" note above), but the builder-state cache is a
            // ref keyed by tab id — if the user opened a builder on any
            // pre-restore tab (e.g. the default Quick Start render) before
            // this settled, that stale entry would otherwise survive under an
            // id that may now belong to a completely different restored tab.
            tabBuilderStateCache.current.clear();
            for (const [tabId, state] of snapshot.builderStates) {
              tabBuilderStateCache.current.set(tabId, state as BuilderState);
            }
            // Chat is session-local (not in the workspace snapshot) — drop any
            // pre-restore entries so a Quick Start tab id can't inherit a
            // stale transcript after hydrate reuses ids.
            tabChatCache.current.clear();
            resetChatRequests();
            // Scoped to the ids this window is about to hydrate: a global clear
            // would strip other windows' live shells of their recovery mapping.
            void disposeShellSessionsForTabs(snapshot.tabs.map((t) => t.id));
            const windowTabIds = new Set(snapshot.tabs.map((t) => t.id));
            const profileNames = new Map<string, string>();
            for (const t of ws.tabs) {
              if (windowTabIds.has(t.id) && t.profileId) profileNames.set(t.profileId, t.profileName || t.profileId);
            }
            setRestoredProfileNames(profileNames);
            // `hydrate` is a frontend-only reducer action — there is no backend
            // op for "replace my whole layout". Dispatched via raw
            // `dispatchLayout`, bypassing `dispatchWorkspace`'s mirror-to-
            // backend choke point entirely, so this restore is never echoed
            // back to workspace_apply as a stream of synthetic ops (mirroring
            // is still disabled here regardless — see mirroringEnabledRef's
            // init above — but the direct dispatch documents the exception
            // even once mirroring flips on below).
            dispatchLayout({ type: 'hydrate', layout: snapshot.layout });
            // `dispatchLayout` (React's reducer dispatch) doesn't commit
            // synchronously — `layoutRef.current` (line ~350) only catches up
            // on the next render. The connection_list seed below (Fix 2) runs
            // later in this SAME tick and needs `rebindProfileTabs` (which
            // reads `layoutRef.current`, not React state) to already see this
            // hydrated layout's restored tab ids, so advance the ref by hand
            // here — same technique `dispatchWorkspace`'s own `nextLayout`
            // optimistic-advance uses below, for the same reason.
            layoutRef.current = snapshot.layout;
          } else if (!isMainWindow) {
            // No tabs for THIS window and it's a secondary one: the
            // component's initializers default to a Quick Start tab
            // regardless of window kind (shared across `Workspace()`
            // instances), which would otherwise sit there forever — a
            // secondary window never resurrects Quick Start, so nothing
            // would ever make `tabs.length` actually hit 0 to trigger the
            // tabs-empty effect's `window_closed` dispatch below. Clear it
            // explicitly so that effect fires.
            setTabs([]);
            dispatchLayout({ type: 'hydrate', layout: createInitialLayout([], null) });
          } else if (ws.windows.some((w) => w.id !== windowLabel() &&
            allTabIds({ root: w.splitTree, focusedPaneId: w.focusedPaneId }).includes(QUICK_START_TAB_ID))) {
            // Another window has Quick Start. A second copy here would put one
            // tab id in two windows, and the next launch rejects such a file.
            keepsBootTabs = false;
            bootedEmptyRef.current = true;
            setTabs([]);
            dispatchLayout({ type: 'hydrate', layout: snapshot.layout });
            layoutRef.current = snapshot.layout;
          } else {
            // Main window with nothing of its own: the default Quick Start tab
            // stands, but in the backend's tree. An emptied root pane keeps its
            // id, and later splits mint theirs from it.
            const bootLayout = allTabIds(layoutRef.current).reduce(
              (l, tabId) => workspaceReducer(l, { type: 'open_tab', tabId }),
              snapshot.layout
            );
            dispatchLayout({ type: 'hydrate', layout: bootLayout });
            layoutRef.current = bootLayout;
          }
        }
      } catch {
        // workspace_get failing (corrupt file, IO error) is not fatal —
        // fall back to the default Quick Start state exactly as if there
        // were no snapshot at all.
      } finally {
        // Final whole-branch review, Fix 2: seed every connection already
        // live in this session BEFORE mirroring flips on below, same
        // "restore settles first" ordering as the hydrate above. Every
        // window does this (not just spawned secondaries) — main boots
        // first in the common case and simply seeds nothing, but a window
        // spawned later (or re-launched into an already-running session)
        // needs this to avoid a spurious ReconnectBanner + duplicate
        // connect_db for a profile another window already connected.
        // `applyConnectionsAdditions` (Fix 3) also seeds `seenConnectionIdsRef`
        // for every entry's own id here, exactly like a `connections-changed`
        // broadcast would.
        try {
          const connections = await connectionList();
          if (Array.isArray(connections) && connections.length > 0) {
            noteServerConnections(connections);
            applyConnectionsAdditions(connections);
          }
        } catch {
          // connection_list failing at boot is not fatal — this window
          // just starts with nothing pre-seeded, same as before this fix;
          // the next connections-changed broadcast still catches it up.
        }
        mirroringEnabledRef.current = true;
        if (staleIds.length > 0) {
          workspaceApply(actionToOp({ type: 'close_many', tabIds: staleIds }));
        }
        if (keepsBootTabs) {
          // These opened before mirroring was on, so the backend has yet to
          // hear of them. Left out, it would count one tab fewer in this pane
          // and refuse a split the window goes through with (#370).
          const connections = activeConnectionsRef.current;
          for (const tabId of allTabIds(layoutRef.current)) {
            const tab = tabsRef.current.find((x) => x.id === tabId);
            if (!tab) continue;
            const persisted = toPersistedTab(tab, connections.find((c) => c.id === tab.connectionId), undefined);
            if (persisted === null) unmirroredTabIdsRef.current.add(tabId);
            workspaceApply(actionToOp({ type: 'open_tab', tabId }, persisted, connections));
          }
        }
        if (isMainWindow) {
          // Recreates a real OS window per `windows[1..]` the snapshot above
          // just proved exist (main-window-only — a secondary window has no
          // business recreating siblings). Fire-and-forget: this window has
          // nothing further to do once the spawn requests are sent, and a
          // failure here (e.g. a window that can't be created) is not fatal
          // to this window's own boot.
          invoke('spawn_saved_windows').catch(console.warn);
        }
      }
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A profile saved without its password asks for it here, every time; the
  // answer goes to this one connect and is never stored.
  const askMissingPassword = (profile: ConnectionProfile) =>
    uriWithAskedPassword(profile.uri, prompt, {
      title: t('connections:passwordPrompt.title', { name: profile.name }),
      message: t('connections:passwordPrompt.message'),
      confirmLabel: t('connections:actions.connect'),
    });

  const handleQuickConnect = async (profile: ConnectionProfile): Promise<string | null> => {
    const existing = activeConnections.find(
      (c) =>
        c.profileId === profile.id ||
        // Matching on name is a convenience for a profile reconnecting under a
        // new session id. An unsaved connection must not answer to it: its name
        // is editable and can be set to this profile's, and quick-connect would
        // then hand back a session pointing at a different server (#369 review).
        (c.name === profile.name && !isEphemeralProfileId(c.profileId)),
    );
    if (existing) return existing.id;
    const uri = await askMissingPassword(profile);
    if (uri === null) return null;
    try {
      const id = await invoke<string>('connect_db', { uri, ssh: profile.ssh ?? null, oidc: profile.oidc ?? null, profileId: profile.id, savedUri: profile.uri });
      addActiveConnection(id, profile.name, profile.uri, profile.id, profile.color_tag ?? undefined, undefined, profile.connection_mode ?? 'normal');
      // Announce this fresh id to every other window (Phase 3 Task 6) — see
      // `setConnectionMeta`'s doc comment for why every connect path calls it.
      setConnectionMeta(id, profile.id, profile.name, profile.connection_mode ?? 'normal');
      // Clear any ReconnectBanner this profile still has showing (#97 phase
      // 2 final review Fix 1) — see `rebindProfileTabs`'s doc comment.
      rebindProfileTabs(profile.id, id);
      return id;
    } catch (e) {
      toast(t('toast.couldNotConnectToProfile', { name: profile.name, detail: describeConnectError(e, t) }), 'error');
      // Refused when another window has changed the profile since this one read
      // it (#371); read it again, so the next click connects.
      setProfilesRefreshKey((k) => k + 1);
      return null;
    }
  };

  const handleLoadSampleData = async () => {
    const SAMPLE_ID = '__sample__';
    if (activeConnections.some((c) => c.profileId === SAMPLE_ID)) return;
    try {
      const id = await invoke<string>('connect_db', { uri: 'mongodb://mock', ssh: null, oidc: null });
      addActiveConnection(id, 'Sample (mqlens_demo)', 'mongodb://mock', SAMPLE_ID);
    } catch (e) {
      toast(t('toast.couldNotLoadSampleData', { detail: (e as any)?.message || String(e) }), 'error');
    }
  };
  const [isIndexModalOpen, setIsIndexModalOpen] = useState(false);
  const [isSavingIndex, setIsSavingIndex] = useState(false);
  const [indexModalTarget, setIndexModalTarget] = useState<{
    connectionId: string;
    db: string;
    collection: string;
    initialData?: IndexDocument | null;
    prefill?: {
      name: string;
      keys: Record<string, number>;
    } | null;
  } | null>(null);
  const indexModalTargetRef = useRef(indexModalTarget);
  indexModalTargetRef.current = indexModalTarget;
  // Document writes sent and not yet answered, one entry per request.
  //
  // Kept beside the tabs rather than on them because a request outlives the
  // edit that started it: replace the edit, close the dialog, switch tabs, and
  // the write is still out. Whatever wants to know whether a namespace is busy
  // has to ask about requests (#326 review).
  const [pendingSaves, setPendingSaves] = useState<
    Array<{ editId: string; tabId: string; connectionId: string; db: string; collection: string }>
  >([]);
  // Tabs whose move has been dispatched and not yet reconciled away. Their
  // edits are frozen for that window — see lockTabForWindowChange.
  const [movingTabIds, setMovingTabIds] = useState<ReadonlySet<string>>(() => new Set());
  // Read after an await, where the render closure is already stale.
  const pendingSavesRef = useRef(pendingSaves);
  pendingSavesRef.current = pendingSaves;
  const [indexMutationTrigger, setIndexMutationTrigger] = useState(0);
  const [collectionMutationTrigger, setCollectionMutationTrigger] = useState(0);
  const [sidebarFilterQuery, setSidebarFilterQuery] = useState('');
  const [sidebarWidth, setSidebarWidth] = useState(300);
  const [isResizing, setIsResizing] = useState(false);

  const startResizing = (mouseDownEvent: React.MouseEvent) => {
    mouseDownEvent.preventDefault();
    setIsResizing(true);
  };

  const toggleTheme = () => {
    setMode(resolvedMode === 'dark' ? 'light' : 'dark');
  };

  // Poll this process's CPU + memory for the status bar.
  const [resUsage, setResUsage] = useState<{ cpu_percent: number; memory_bytes: number } | null>(null);
  useEffect(() => {
    let active = true;
    const poll = async () => {
      try {
        const usage = await invoke<{ cpu_percent: number; memory_bytes: number }>('get_resource_usage');
        if (active && usage && typeof usage.cpu_percent === 'number') setResUsage(usage);
      } catch {
        /* ignore — keep last reading */
      }
    };
    poll();
    const id = setInterval(poll, 5000);
    return () => {
      active = false;
      clearInterval(id);
    };
  }, []);

  // Writes the agent has asked for are held outside the tree, and the listener
  // has to exist before there is any panel to show them in: an external MCP
  // client's write is confirmed too, and it does not come from a panel. Started
  // here because `App` is mounted for the life of the webview.
  useEffect(() => {
    startWriteRequests();
  }, []);

  // App + connected MongoDB versions for the status bar.
  const [appVersion, setAppVersion] = useState('');
  const [mongoVersion, setMongoVersion] = useState<string | null>(null);
  useEffect(() => {
    getVersion().then(setAppVersion).catch(() => undefined);
  }, []);

  const [exportTasks, setExportTasks] = useState<ExportTaskInfo[]>([]);
  // Import tasks started from the Import tab, keyed by task id, so the poll
  // below can refresh the source collection tab once the task completes.
  // TaskInfo has no connection/db/collection fields, so we track them here
  // at the point the task is started instead of trying to recover them later.
  const pendingImportRefreshRef = React.useRef(
    new Map<string, { connectionId: string; db: string; collection: string }>()
  );
  // #91: the generate task id running for a given `generate` tab, so the
  // rendered GenerateView instance can find its own `task` in `exportTasks`
  // (TaskInfo carries no tab/connection/db/collection fields to match on —
  // same reasoning as pendingImportRefreshRef above). Entries are evicted
  // ONLY on tab close — `close_tab` AND `close_many`, both in
  // `dispatchWorkspace` below — not on task completion. A completion-
  // triggered eviction was tried and reverted: the SAME watcher effect that
  // would evict it also calls `refreshTabResults` for the matching
  // collection tab (both keyed off the same completed task id, since
  // `handleRunGenerate` sets both refs together), and that refresh's state
  // update re-renders this tab reading the just-cleared ref BEFORE the user
  // ever sees the "Inserted N documents" message — the completed banner
  // silently never appears, regressing "Completed/failed states render
  // their message." Evicting only on close avoids that: a still-open tab
  // keeps showing its finished task's status (as it must). Close-based
  // eviction covers every REACHABLE staleness path for this ref
  // (`close_tab` for a single tab; `close_many` for
  // `handleDatabaseDropped`'s drop-and-later-recreate-the-same-db case,
  // which reuses the connection's connectionId and so can reuse this ref's
  // deterministic tab id too) — see `close_many`'s branch below for why its
  // other two call sites need no such fix.
  const generateTaskIdsRef = React.useRef(new Map<string, string>());
  // Bumped on every optimistic task insert below. A list_export_tasks response
  // requested BEFORE a start_*_task registered could otherwise resolve AFTER the
  // optimistic insert and clobber it for a whole poll cycle — so a load only
  // applies when no insert happened since it started (the next poll is ≤1s away).
  const exportTasksSeqRef = React.useRef(0);
  const loadExportTasks = React.useCallback(async () => {
    const seq = exportTasksSeqRef.current;
    try {
      const tasks = await invoke<ExportTaskInfo[]>('list_export_tasks');
      if (exportTasksSeqRef.current === seq) setExportTasks(tasks);
    } catch {
      /* ignore — task polling should not interrupt the main workspace */
    }
  }, []);
  // Optimistically surface freshly-started tasks ahead of the next poll.
  const insertExportTasks = React.useCallback((tasks: ExportTaskInfo[]) => {
    exportTasksSeqRef.current += 1;
    setExportTasks((prev) => [...tasks, ...prev.filter((t) => !tasks.some((n) => n.id === t.id))]);
  }, []);

  useEffect(() => {
    let active = true;
    const poll = async () => {
      if (!active) return;
      await loadExportTasks();
    };
    poll();
    const id = setInterval(poll, 1000);
    return () => {
      active = false;
      clearInterval(id);
    };
  }, [loadExportTasks]);

  const handleClearFinishedTasks = async () => {
    try {
      const tasks = await invoke<ExportTaskInfo[]>('clear_finished_export_tasks');
      setExportTasks(tasks);
    } catch {
      /* ignore */
    }
  };

  type CopySource = { connectionId: string; db: string; collections: string[] };
  const [copyDialog, setCopyDialog] = useState<
    { source: CopySource; target?: { connectionId: string; db?: string } } | null
  >(null);
  // In-app clipboard for the Copy → Paste-here flow.
  const [copyClipboard, setCopyClipboard] = useState<CopySource | null>(null);

  // Destination to refresh in the sidebar after a copy starts (and periodically
  // while it runs), so newly-copied databases/collections show up live.
  const [copyRefresh, setCopyRefresh] = useState<
    { connectionId: string; db?: string; expand: boolean } | null
  >(null);
  const [copyRefreshNonce, setCopyRefreshNonce] = useState(0);
  const triggerCopyRefresh = React.useCallback(
    (target: { connectionId: string; db?: string }, expand: boolean) => {
      setCopyRefresh({ ...target, expand });
      setCopyRefreshNonce((n) => n + 1);
    },
    []
  );

  // While a copy task is running, periodically re-refresh its destination so
  // collections that trickle in during a long copy stay visible. `expand: false`
  // keeps reloading collections without re-opening a db the user has collapsed.
  const copyRunning = exportTasks.some(
    (t) => (t.kind === 'collection_copy' || t.kind === 'database_copy') && t.status === 'running'
  );
  const refreshConnId = copyRefresh?.connectionId;
  const refreshDb = copyRefresh?.db;
  useEffect(() => {
    if (!copyRunning || !refreshConnId) return;
    const id = setInterval(() => {
      setCopyRefresh((prev) => (prev ? { ...prev, expand: false } : prev));
      setCopyRefreshNonce((n) => n + 1);
    }, 4000);
    return () => clearInterval(id);
  }, [copyRunning, refreshConnId, refreshDb]);

  const handleCopyCollections = (connectionId: string, db: string, collections: string[]) =>
    setCopyDialog({ source: { connectionId, db, collections } });
  const handleCopyDatabase = (connectionId: string, db: string) =>
    setCopyDialog({ source: { connectionId, db, collections: [] } });

  // Copy → clipboard (no dialog); Paste-here opens the dialog pre-filled with that target.
  const handleCopyToClipboard = (connectionId: string, db: string, collections: string[]) => {
    setCopyClipboard({ connectionId, db, collections });
    const what = collections.length === 0
      ? t('toast.copyWhatDatabase', { db })
      : t('toast.copyWhatCollections', { count: collections.length });
    toast(t('toast.copiedToClipboard', { what }), 'success');
  };
  const handlePasteInto = (connectionId: string, db?: string) => {
    if (!copyClipboard) return;
    setCopyDialog({ source: copyClipboard, target: { connectionId, db } });
  };

  const handleCancelTask = async (taskId: string): Promise<boolean> => {
    try {
      await invoke('cancel_task', { id: taskId });
      await loadExportTasks();
      return true;
    } catch (err: any) {
      toast(t('toast.couldNotCancelTask', { detail: err?.message || err }), 'error');
      return false;
    }
  };

  useEffect(() => {
    const handleMouseMove = (mouseMoveEvent: MouseEvent) => {
      if (!isResizing) return;
      const newWidth = mouseMoveEvent.clientX;
      if (newWidth >= 180 && newWidth <= 600) {
        setSidebarWidth(newWidth);
      }
    };

    const handleMouseUp = () => {
      setIsResizing(false);
    };

    if (isResizing) {
      window.addEventListener('mousemove', handleMouseMove);
      window.addEventListener('mouseup', handleMouseUp);
    }

    return () => {
      window.removeEventListener('mousemove', handleMouseMove);
      window.removeEventListener('mouseup', handleMouseUp);
    };
  }, [isResizing]);

  const activeTab = tabs.find(t => t.id === activeTabId) || null;

  // The collection tab an 'export' tab was opened from (results/query source for the
  // Current Results and Filtered cards). Falls back to a matching collection tab by
  // namespace when the originating tab has since closed.
  const deriveExportSourceTab = (exportTab: QueryTab): QueryTab | null =>
    tabs.find(t => t.id === exportTab.exportSourceTabId && t.type === 'collection') ||
    tabs.find(
      t =>
        t.type === 'collection' &&
        t.connectionId === exportTab.connectionId &&
        t.db === exportTab.db &&
        t.collection === exportTab.collection
    ) ||
    null;

  // MongoDB server version of the active connection, for the status bar.
  const activeConnId = activeTab && activeConnections.some(c => c.id === activeTab.connectionId) ? activeTab.connectionId : null;
  useEffect(() => {
    if (!activeConnId) {
      setMongoVersion(null);
      return;
    }
    let alive = true;
    invoke<string>('get_mongodb_version', { id: activeConnId })
      .then((v) => { if (alive) setMongoVersion(v || null); })
      .catch(() => { if (alive) setMongoVersion(null); });
    return () => { alive = false; };
  }, [activeConnId]);

  const connectionNameFor = (connectionId: string): string =>
    activeConnections.find((c) => c.id === connectionId)?.name || connectionId;

  /**
   * The key a connection's saved queries, default query and history live under.
   *
   * Normally the display name, which is what these stores have always been
   * keyed on. An unsaved connection gets its own ephemeral id instead: its name
   * is editable and can be a saved profile's, and sharing a namespace would
   * mean opening a collection ran the saved profile's default query against the
   * trial server, while the trial's own history wrote back into the saved
   * profile's (#369 review).
   *
   * Its entries are orphaned when the session ends, which is the right outcome
   * for a connection the user declined to keep.
   */
  /**
   * Whether this connection is one the user never saved.
   *
   * Read from the profile id, which is the only thing that actually knows.
   * Callers must not infer it from the query store key: that key is the display
   * NAME for an ordinary connection, and display names are unrestricted — one
   * that happens to start with "ephemeral:" would otherwise make a perfectly
   * saved connection look like a trial (#369 review).
   */
  const isEphemeralConnection = (connectionId: string): boolean =>
    isEphemeralProfileId(activeConnections.find((c) => c.id === connectionId)?.profileId);

  const connectionQueryKeyFor = (connectionId: string): string => {
    const conn = activeConnections.find((c) => c.id === connectionId);
    if (!conn) return connectionId;
    return isEphemeralProfileId(conn.profileId) ? conn.profileId! : conn.name;
  };

  // Never sit on a blank canvas — if every tab is closed, bring back Quick
  // Start. Main-window-only (Phase 3 Task 4): a secondary window has no
  // quickstart concept — the spec says an emptied secondary window closes
  // itself instead. `closeWorkspaceWindow()` (Phase 3 Task 5) applies
  // `WindowClosed` for THIS window's own label itself (broadcasting
  // `workspace-changed` so every other window sees it's gone) and then
  // destroys the real OS window — no separate `workspaceApply` call needed
  // here, and there is nothing else useful to render once it fires.
  useEffect(() => {
    if (tabs.length !== 0) return;
    if (bootedEmptyRef.current) {
      bootedEmptyRef.current = false;
      return;
    }
    if (isMainWindow) {
      const qs = createQuickStartTab();
      setTabs([qs]);
      dispatchWorkspace({ type: 'open_tab', tabId: QUICK_START_TAB_ID }, { tab: qs });
      return;
    }
    if (windowClosingRef.current) return; // already closing via the remote-close path below
    windowClosingRef.current = true;
    closeWorkspaceWindow();
  }, [tabs.length, isMainWindow]);

  // The resolved query definition for a tab: either a saved query or the
  // collection's pinned default (see handleSelectCollection below).
  type QueryDef =
    & { collation?: Collation }
    & (
      | { queryType: 'aggregate'; pipeline: Record<string, unknown>[] }
      | { queryType: 'find'; filter?: unknown; sort?: unknown; projection?: unknown; limit?: number; skip?: number }
    );

  // Runs `def` for `tabId` (aggregate or find), updates its results/loading
  // state, fetches the document count for find queries, and records history.
  // Assumes the tab already exists in `tabs` and its `open_tab` dispatch has
  // already happened — callers are responsible for both.
  const loadTabResults = async (
    tabId: string,
    connectionId: string,
    dbName: string,
    collName: string,
    def: QueryDef | null,
  ) => {
    const collation = def?.collation;
    try {
      if (def && def.queryType === 'aggregate') {
        const pipeline = (def.pipeline ?? []) as Record<string, unknown>[];
        const loaded = rowsRequested(tabId);
        const resultStrs = await invoke<string[]>('execute_aggregate', {
          id: connectionId,
          database: dbName,
          collection: collName,
          pipeline: JSON.stringify(pipeline),
          ...collationArg(collation),
        });
        const parsedResults = resultStrs.map(s => JSON.parse(s));
        setTabs(prev => prev.map(t => t.id === tabId ? { ...t, results: parsedResults, loading: false, lastAggregate: pipeline, lastCollation: collation } : t));
        loaded();
        mirrorUpdateTabState(tabId, activeConnectionsRef.current, { lastAggregate: pipeline, lastCollation: collation ?? null });
        // History is best-effort: never surface an error after a successful run.
        recordHistory(connectionQueryKeyFor(connectionId), dbName, collName, {
          queryType: 'aggregate',
          pipeline,
          collation,
        }).catch(() => {});
      } else {
        const q = def && def.queryType === 'find'
          ? {
              filter: JSON.stringify(def.filter ?? {}),
              sort: JSON.stringify(def.sort ?? {}),
              projection: JSON.stringify(def.projection ?? {}),
              limit: def.limit ?? getBehaviorSettings().pageSize,
              skip: def.skip ?? 0,
            }
          : defaultQuery();
        const loaded = rowsRequested(tabId);
        const resultStrs = await invoke<string[]>('execute_mql_query', {
          id: connectionId,
          database: dbName,
          collection: collName,
          ...q,
          ...collationArg(collation),
        });
        const parsedResults = resultStrs.map(s => JSON.parse(s));
        setTabs(prev => prev.map(t => t.id === tabId ? { ...t, results: parsedResults, loading: false, lastQuery: q, lastAggregate: undefined, lastCollation: collation } : t));
        loaded();
        mirrorUpdateTabState(tabId, activeConnectionsRef.current, { lastQuery: q, lastAggregate: null, lastCollation: collation ?? null });
        // History is best-effort: never surface an error after a successful run.
        recordHistory(connectionQueryKeyFor(connectionId), dbName, collName, {
          queryType: 'find',
          filter: JSON.parse(q.filter || '{}'),
          sort: JSON.parse(q.sort || '{}'),
          projection: JSON.parse(q.projection || '{}'),
          limit: q.limit,
          skip: q.skip,
          collation,
        }).catch(() => {});
        // Fetch count for first open (filter is always new on open).
        setTabs(prev => prev.map(t => t.id === tabId ? { ...t, countLoading: true } : t));
        try {
          const total = await invoke<number>('count_documents', {
            id: connectionId, database: dbName, collection: collName, filter: q.filter,
            ...collationArg(collation),
          });
          setTabs(prev => prev.map(t => t.id === tabId
            ? { ...t, totalCount: total, estimated: isEmptyFilter(q.filter), countLoading: false }
            : t));
        } catch {
          setTabs(prev => prev.map(t => t.id === tabId ? { ...t, countLoading: false } : t));
        }
      }
    } catch (err: any) {
      setTabs(prev => prev.map(t => t.id === tabId ? { ...t, error: String(err), loading: false } : t));
    }
  };

  // savedQuery (palette "jump to saved query") runs instead of the pinned
  // default — for existing tabs it re-runs in place.
  const handleSelectCollection = async (
    connectionId: string,
    dbName: string,
    collName: string,
    savedQuery?: SavedQueryBody,
    opts?: { newTab?: boolean },
  ) => {
    if (!connectionId || !dbName || !collName) return;

    const baseId = `${connectionId}.${dbName}.${collName}`;
    const tabId = opts?.newTab
      ? uniqueCollectionTabId(baseId, tabs.map((t) => t.id))
      : baseId;
    const tabExists = !opts?.newTab && tabs.some(t => t.id === tabId);

    if (!tabExists || savedQuery) {
      let newTab: QueryTab | undefined;
      if (!tabExists) {
        newTab = {
          id: tabId,
          type: 'collection',
          connectionId,
          db: dbName,
          collection: collName,
          results: [],
          loading: true,
          error: null,
          explainResult: null,
          lastQuery: defaultQuery(),
        };
        setTabs(prev => [...prev, newTab as QueryTab]);
      } else {
        setTabs(prev => prev.map(t => t.id === tabId ? { ...t, loading: true, error: null, resultsTab: 'results' } : t));
      }
      dispatchWorkspace({ type: 'open_tab', tabId }, newTab ? { tab: newTab } : undefined);

      // A saved query (palette) wins; otherwise a pinned default query loads
      // instead of the plain {} find.
      let def: QueryDef | null = (savedQuery as QueryDef | undefined) ?? null;
      if (!def) {
        try {
          const cq = await loadCollectionQueries(connectionQueryKeyFor(connectionId), dbName, collName);
          def = (cq.default as QueryDef | null) ?? null;
        } catch {
          def = null;
        }
      }
      // The viewer mounted with a blank bar before the default was known (it
      // loads asynchronously). Show the query that is about to run, so the
      // results on screen never disagree with the fields above them.
      if (def) {
        const json = (v: unknown) => JSON.stringify(v ?? {}, null, 2);
        // An aggregation saved with every stage disabled has an empty
        // pipeline. It still runs as an aggregation, so it stays one in the
        // bar: `builderStateFromQueryTab` alone reads "no stages" as a find.
        // A stored aggregation may lack `pipeline`; it runs as an empty one
        // (see `loadTabResults`), so it is seeded as one.
        const pipeline = def.queryType === 'aggregate' ? def.pipeline ?? [] : [];
        const seeded: BuilderState = def.queryType === 'aggregate'
          ? {
              ...builderStateFromQueryTab(undefined, pipeline),
              collation: def.collation,
              queryMode: 'aggregate',
              ...(pipeline.length === 0 && { stages: [] }),
            }
          : builderStateFromQueryTab({
              filter: json(def.filter),
              sort: json(def.sort),
              projection: json(def.projection),
              limit: def.limit ?? getBehaviorSettings().pageSize,
              skip: def.skip ?? 0,
            }, undefined, def.collation);
        handleBuilderStateChange(tabId, seeded);
        setTabs(prev => prev.map(t => t.id === tabId ? { ...t, builderSeed: (t.builderSeed ?? 0) + 1 } : t));
      }
      await loadTabResults(tabId, connectionId, dbName, collName, def);
    } else {
      dispatchWorkspace({ type: 'open_tab', tabId });
    }
  };

  const lastQueryDefOf = (src: QueryTab): QueryDef | null => {
    try {
      return src.lastAggregate
        ? { queryType: 'aggregate', pipeline: src.lastAggregate, collation: src.lastCollation }
        : src.lastQuery
          ? {
              queryType: 'find',
              filter: JSON.parse(src.lastQuery.filter || '{}'),
              sort: JSON.parse(src.lastQuery.sort || '{}'),
              projection: JSON.parse(src.lastQuery.projection || '{}'),
              limit: src.lastQuery.limit,
              skip: src.lastQuery.skip,
              collation: src.lastCollation,
            }
          : null;
    } catch {
      return null; // corrupted persisted query — fall back to the default find
    }
  };

  const handleDuplicateTab = (sourceTabId: string) => {
    const src = tabs.find((t) => t.id === sourceTabId && t.type === 'collection');
    if (!src) return;

    const baseId = `${src.connectionId}.${src.db}.${src.collection}`;
    const tabId = uniqueCollectionTabId(baseId, tabs.map((t) => t.id));
    const def = lastQueryDefOf(src);

    const newTab: QueryTab = {
      id: tabId,
      type: 'collection',
      connectionId: src.connectionId,
      db: src.db,
      collection: src.collection,
      results: [],
      loading: true,
      error: null,
      explainResult: null,
      lastQuery: src.lastQuery ?? defaultQuery(),
      lastAggregate: src.lastAggregate,
      lastCollation: src.lastCollation,
    };
    setTabs((prev) => [...prev, newTab]);
    dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
    void loadTabResults(tabId, src.connectionId, src.db, src.collection, def);
  };

  const handleSelectIndex = (connectionId: string, dbName: string, collName: string, indexName: string) => {
    if (!connectionId || !dbName || !collName || !indexName) return;

    const tabId = `${connectionId}.${dbName}.${collName}.${indexName}`;
    const tabExists = tabs.some(t => t.id === tabId);

    if (!tabExists) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'index',
        connectionId,
        db: dbName,
        collection: collName,
        indexName,
        results: [],
        loading: false,
        error: null,
        explainResult: null
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
    } else {
      dispatchWorkspace({ type: 'open_tab', tabId });
    }
  };

  /** Open the consolidated Indexes view for a collection (#512). */
  const handleOpenIndexesTab = (connectionId: string, dbName: string, collName: string) => {
    const tabId = `indexes.${connectionId}.${dbName}.${collName}`;
    if (!tabs.some(t => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'indexes',
        connectionId,
        db: dbName,
        collection: collName,
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  /** Open a live tail. One tab per target, so re-opening focuses rather than
   *  starting a second cursor on the same collection. */
  const handleOpenWatch = (connectionId: string, dbName = '', collName = '') => {
    if (!connectionId) return;
    const tabId = watchTabId(connectionId, dbName, collName);
    if (!tabs.some((t) => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'watch',
        connectionId,
        db: dbName,
        collection: collName,
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs((prev) => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  const handleOpenShell = (connectionId: string, dbName: string, collName = '', initialCommand?: string) => {
    if (!connectionId || !dbName) return;

    const tabId = `shell.${connectionId}.${dbName}.${collName || 'database'}`;
    const tabExists = tabs.some(t => t.id === tabId);

    if (!tabExists) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'shell',
        connectionId,
        db: dbName,
        collection: collName,
        initialShellCommand: initialCommand,
        results: [],
        loading: false,
        error: null,
        explainResult: null
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    if (initialCommand) {
      setTabs(prev => prev.map(t => t.id === tabId ? { ...t, initialShellCommand: initialCommand } : t));
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  const openSettingsTab = (section: SettingsTabId = 'appearance') => {
    const tabId = 'settings';
    const tabExists = tabs.some(t => t.id === tabId);
    setSettingsInitialTab(section);
    if (!tabExists) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'settings',
        connectionId: '',
        db: '',
        collection: '',
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  const handleOpenSettingsTab = () => openSettingsTab('appearance');
  // Tool guidance cards ("mongodump was not found…") point the user at the
  // tool paths, so they land on the Tools section rather than Appearance.
  const handleOpenToolsSettings = () => openSettingsTab('tools');
  const handleOpenShortcutsReference = () => openSettingsTab('shortcuts');

  const handleOpenTasksTab = () => {
    if (!tabs.some(t => t.id === TASKS_TAB_ID)) {
      const tasksTab = createTasksTab();
      setTabs(prev => [...prev, tasksTab]);
      dispatchWorkspace({ type: 'open_tab', tabId: TASKS_TAB_ID }, { tab: tasksTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId: TASKS_TAB_ID });
  };

  const handleOpenActivityTab = () => {
    if (!tabs.some(t => t.id === ACTIVITY_TAB_ID)) {
      const activityTab = createActivityTab();
      setTabs(prev => [...prev, activityTab]);
      dispatchWorkspace({ type: 'open_tab', tabId: ACTIVITY_TAB_ID }, { tab: activityTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId: ACTIVITY_TAB_ID });
  };

  const handleOpenExportTab = (sourceTab: QueryTab) => {
    if (sourceTab.type !== 'collection') return;
    const tabId = `export.${sourceTab.connectionId}.${sourceTab.db}.${sourceTab.collection}`;
    const tabExists = tabs.some(t => t.id === tabId);
    if (!tabExists) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'export',
        connectionId: sourceTab.connectionId,
        db: sourceTab.db,
        collection: sourceTab.collection,
        exportSourceTabId: sourceTab.id,
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
    } else {
      setTabs(prev => prev.map(t => t.id === tabId ? { ...t, exportSourceTabId: sourceTab.id } : t));
      dispatchWorkspace({ type: 'open_tab', tabId });
    }
    loadExportTasks();
  };

  const handleOpenImportTab = (sourceTab: QueryTab) => {
    if (sourceTab.type !== 'collection') return;
    const tabId = `import.${sourceTab.connectionId}.${sourceTab.db}.${sourceTab.collection}`;
    const tabExists = tabs.some(t => t.id === tabId);
    if (!tabExists) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'import',
        connectionId: sourceTab.connectionId,
        db: sourceTab.db,
        collection: sourceTab.collection,
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
    } else {
      dispatchWorkspace({ type: 'open_tab', tabId });
    }
    loadExportTasks();
  };

  // Detection of the mongodump/mongorestore binaries, refreshed whenever a Dump
  // or Restore tab is opened (so a Settings change to the tools directory takes
  // effect the next time either tab is opened).
  const [mongoTools, setMongoTools] = useState<ToolsStatusUi | null>(null);
  const loadMongoTools = React.useCallback(async () => {
    try {
      const dir = getMongoToolsDir();
      const status = await invoke<ToolsStatusUi>('detect_mongo_tools', {
        configuredDir: dir || null,
      });
      setMongoTools(status);
    } catch {
      setMongoTools({ mongodump: null, mongorestore: null });
    }
  }, []);

  // Guided MongoDB tool setup — a single dialog instance at app level. Entry
  // points (Dump/Restore guidance cards, the shell's spawn-failure gate,
  // Settings) all call handleOpenToolSetup(); the running/most-recent install
  // task is fed in from the existing task-polling list (exportTasks) by id.
  const [toolSetupOpen, setToolSetupOpen] = useState(false);
  const [managedToolStatuses, setManagedToolStatuses] = useState<ManagedToolStatusUi[] | null>(null);
  const [toolInstallTaskId, setToolInstallTaskId] = useState<string | null>(null);
  // Bumped when the tool-install dialog finishes, so an open mongosh tab (gated
  // on a failed session) re-attempts its session the same way its own Retry does.
  const [shellReconnectNonce, setShellReconnectNonce] = useState(0);
  // Bumped when the tool-install dialog finishes, so a mounted Settings view
  // re-fetches managed_tools_status instead of showing a stale "Managed tools" card.
  const [toolStatusRefreshNonce, setToolStatusRefreshNonce] = useState(0);

  const refreshManagedToolStatuses = React.useCallback(async () => {
    try {
      const statuses = await invoke<ManagedToolStatusUi[]>('managed_tools_status');
      setManagedToolStatuses(statuses);
      return statuses;
    } catch {
      setManagedToolStatuses([]);
      return [];
    }
  }, []);

  const handleOpenToolSetup = React.useCallback(async () => {
    setManagedToolStatuses(null);
    await refreshManagedToolStatuses();
    setToolSetupOpen(true);
  }, [refreshManagedToolStatuses]);

  const handleInstallTools = React.useCallback(
    async (tools: string[], force: boolean) => {
      try {
        const task = await invoke<ExportTaskInfo>('start_tool_install_task', { tools, force });
        setToolInstallTaskId(task.id);
        insertExportTasks([task]);
        await loadExportTasks();
      } catch (err: any) {
        toast(t('toast.couldNotStartToolInstall', { detail: err?.message || err }), 'error');
      }
    },
    [loadExportTasks, toast, t]
  );

  const handleCancelToolInstall = React.useCallback(() => {
    if (toolInstallTaskId) void handleCancelTask(toolInstallTaskId);
  }, [toolInstallTaskId]);

  // Completion side effects — refresh tool discovery, managed statuses, and the
  // shell/Settings nonces. Runs from the Done button AND from any other way of
  // closing the dialog after the install reached a terminal state (ESC, X,
  // overlay), so guidance cards can't keep showing "not found" for tools that
  // just got installed.
  const finalizeToolSetup = React.useCallback(() => {
    setToolInstallTaskId(null);
    void loadMongoTools();
    void refreshManagedToolStatuses();
    setShellReconnectNonce((n) => n + 1);
    setToolStatusRefreshNonce((n) => n + 1);
  }, [loadMongoTools, refreshManagedToolStatuses]);

  const handleToolSetupDone = React.useCallback(() => {
    setToolSetupOpen(false);
    finalizeToolSetup();
  }, [finalizeToolSetup]);

  const handleToolSetupOpenChange = React.useCallback(
    (open: boolean) => {
      setToolSetupOpen(open);
      if (!open && toolInstallTaskId) {
        const task = exportTasks.find((t) => t.id === toolInstallTaskId);
        if (task && task.status !== 'running') finalizeToolSetup();
      }
    },
    [toolInstallTaskId, exportTasks, finalizeToolSetup]
  );

  const toolInstallTask: InstallTaskUi | null = React.useMemo(() => {
    if (!toolInstallTaskId) return null;
    const task = exportTasks.find((t) => t.id === toolInstallTaskId);
    if (!task) return null;
    return {
      status: task.status,
      message: task.status === 'failed' ? task.error || task.message : task.message,
      processed: task.processed,
      total: task.total ?? null,
    };
  }, [exportTasks, toolInstallTaskId]);

  // Database/collection tree per connection, for the Dump view's scope picker.
  // Dump has no standing sidebar-tree state to reuse from App, so this loads it
  // directly via list_databases/list_collections when a Dump tab is opened.
  const [dumpDbTrees, setDumpDbTrees] = useState<Record<string, { name: string; collections: string[] }[]>>({});
  const loadDumpDbTree = React.useCallback(async (connectionId: string) => {
    try {
      const dbs = await invoke<string[]>('list_databases', { id: connectionId });
      const withColls = await Promise.all(
        dbs.map(async (name) => {
          try {
            const colls = await invoke<{ name: string }[]>('list_collections', { id: connectionId, db: name });
            return { name, collections: colls.map((c) => c.name) };
          } catch {
            return { name, collections: [] as string[] };
          }
        })
      );
      setDumpDbTrees((prev) => ({ ...prev, [connectionId]: withColls }));
    } catch {
      setDumpDbTrees((prev) => ({ ...prev, [connectionId]: [] }));
    }
  }, []);

  const handleOpenDumpTab = (connectionId: string, db?: string, coll?: string) => {
    const idParts = ['dump', connectionId, db, coll].filter((p): p is string => !!p);
    const tabId = idParts.join('.');
    if (!tabs.some(t => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'dump',
        connectionId,
        db: db ?? '',
        collection: coll ?? '',
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
    } else {
      dispatchWorkspace({ type: 'open_tab', tabId });
    }
    void loadMongoTools();
    void loadDumpDbTree(connectionId);
  };

  // #91: open a Generate Data tab — schema-seeded when opened on a specific
  // collection, a starter template when opened on a database (Sidebar's
  // database-row entry; GenerateView lets the user type a target collection
  // in that case — Task 5).
  const handleOpenGenerateTab = (connectionId: string, db: string, collection?: string) => {
    const idParts = ['generate', connectionId, db, collection].filter((p): p is string => !!p);
    const tabId = idParts.join('.');
    if (!tabs.some(t => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'generate',
        connectionId,
        db,
        collection: collection ?? '',
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
    } else {
      dispatchWorkspace({ type: 'open_tab', tabId });
    }
  };

  const handleOpenRestoreTab = (connectionId: string) => {
    const tabId = `restore.${connectionId}`;
    if (!tabs.some(t => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'restore',
        connectionId,
        db: '',
        collection: '',
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
    } else {
      dispatchWorkspace({ type: 'open_tab', tabId });
    }
    void loadMongoTools();
  };

  // On an MQLens Server connection the server runs the Database Tools.
  const serverHostOf = (connectionId: string): string | undefined => {
    const url = serverConnections.get(connectionId)?.serverUrl;
    if (!url) return undefined;
    try {
      return new URL(url).host || url;
    } catch {
      return url;
    }
  };

  const handleRunDump = async (tab: QueryTab, options: DumpOptionsUi) => {
    const onServer = !!serverHostOf(tab.connectionId);
    const toolPath = onServer ? '' : mongoTools?.mongodump?.path;
    if (!onServer && !toolPath) return;
    try {
      const task = await invoke<ExportTaskInfo>('start_dump_task', {
        id: tab.connectionId,
        toolPath,
        options,
      });
      insertExportTasks([task]);
      handleOpenTasksTab();
      await loadExportTasks();
    } catch (err: any) {
      toast(t('toast.dumpFailedToStart', { detail: err?.message || err }), 'error');
    }
  };

  const handleRunRestore = async (tab: QueryTab, options: RestoreOptionsUi) => {
    const onServer = !!serverHostOf(tab.connectionId);
    const toolPath = onServer ? '' : mongoTools?.mongorestore?.path;
    if (!onServer && !toolPath) return;
    try {
      const task = await invoke<ExportTaskInfo>('start_restore_task', {
        id: tab.connectionId,
        toolPath,
        options,
      });
      insertExportTasks([task]);
      handleOpenTasksTab();
      await loadExportTasks();
    } catch (err: any) {
      toast(t('toast.restoreFailedToStart', { detail: err?.message || err }), 'error');
    }
  };

  // #91: start a background generate run (mirrors handleRunDump). `collection`
  // is GenerateView's resolved target — for a collection-scoped tab this is
  // just `tab.collection` handed back; for a database-scoped tab (opened
  // with no collection) it's the name the user typed into GenerateView's own
  // "Target collection" field, since `tab.collection` is empty in that case.
  const handleRunGenerate = async (
    tab: QueryTab,
    template: string,
    count: number,
    seed: number | undefined,
    collection: string
  ) => {
    try {
      const task = await invoke<ExportTaskInfo>('start_generate_task', {
        id: tab.connectionId,
        database: tab.db,
        collection,
        template,
        count,
        seed: seed ?? null,
      });
      generateTaskIdsRef.current.set(tab.id, task.id);
      pendingImportRefreshRef.current.set(task.id, {
        connectionId: tab.connectionId,
        db: tab.db,
        collection,
      });
      insertExportTasks([task]);
      // Unlike `handleRunDump`/`handleRunRestore` (which have no in-tab
      // progress UI, so switching to the Tasks tab is the only way to see
      // anything happening), GenerateView renders its own inline
      // `TaskProgress` for this tab's task — stealing focus to the Tasks
      // tab here would yank the user away right as that inline progress
      // appears. "View in Tasks" on that inline progress panel already
      // covers discoverability, so this run intentionally does not call
      // `handleOpenTasksTab()`.
      await loadExportTasks();
    } catch (err: any) {
      toast(t('toast.generateFailedToStart', { detail: err?.message || err }), 'error');
    }
  };

  useEffect(() => keepTransactionDrafts(tabs.map((t) => t.id)), [tabs]);

  // Open a database's Create View (M7) or Transaction (#213) tab.
  const handleOpenDatabaseTab = (type: 'create-view' | 'transaction', connectionId: string, db: string) => {
    const tabId = `${type}.${connectionId}.${db}`;
    if (!tabs.some(t => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type,
        connectionId,
        db,
        collection: '',
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  // Open a collection's Validation Rules (#93) or Compare (#212) tab.
  const handleOpenCollectionToolTab = (type: 'validation' | 'compare', connectionId: string, db: string, collection: string) => {
    const tabId = `${type}.${connectionId}.${db}.${collection}`;
    if (!tabs.some(t => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type,
        connectionId,
        db,
        collection,
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  // M7: open a GridFS browser tab for a bucket (bucket stored in `collection`).
  const handleOpenGridfsTab = (connectionId: string, db: string, bucket: string) => {
    const tabId = `gridfs.${connectionId}.${db}.${bucket}`;
    if (!tabs.some(t => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'gridfs',
        connectionId,
        db,
        collection: bucket,
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  // M6: open a schema-analysis tab for a collection.
  const handleOpenSchemaTab = (connectionId: string, db: string, collection: string) => {
    const tabId = `schema.${connectionId}.${db}.${collection}`;
    const tabExists = tabs.some(t => t.id === tabId);
    if (!tabExists) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'schema',
        connectionId,
        db,
        collection,
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs(prev => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  const handleOpenMonitoringTab = (connectionId: string) => {
    const tabId = `monitoring.${connectionId}`;
    if (!tabs.some((t) => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'monitoring',
        connectionId,
        db: '',
        collection: '',
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs((prev) => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  const handleOpenUsersTab = (connectionId: string, db?: string) => {
    const tabId = `users.${connectionId}`;
    if (!tabs.some((t) => t.id === tabId)) {
      const newTab: QueryTab = {
        id: tabId,
        type: 'users',
        connectionId,
        db: db ?? '',
        collection: '',
        results: [],
        loading: false,
        error: null,
        explainResult: null,
      };
      setTabs((prev) => [...prev, newTab]);
      dispatchWorkspace({ type: 'open_tab', tabId }, { tab: newTab });
      return;
    }
    if (db) {
      // Re-opened scoped to a database (sidebar db menu): refocus the scope.
      setTabs((prev) => prev.map((t) => (t.id === tabId ? { ...t, db } : t)));
    }
    dispatchWorkspace({ type: 'open_tab', tabId });
  };

  /** Carry a tab's chat state to its new id. A rename mints a new tab id, so
   *  without this the renamed tab opens with no remembered conversation and an
   *  in-flight reply is left addressed to a key nothing will mount under
   *  again. `rebindProfileTabs` already does this for the same reason. */
  const moveTabChatState = useCallback((oldId: string, newId: string) => {
    const chat = tabChatCache.current.get(oldId);
    if (chat) {
      tabChatCache.current.set(newId, chat);
      tabChatCache.current.delete(oldId);
      // The open-chat claim is held under an owner token built from the tab id,
      // so a rename has to move it as well. Left behind, the old owner keeps
      // the conversation marked as open — the remounted tab claims under its
      // new id, is refused, and nothing releases the stale claim until the
      // whole window closes.
      if (chat.chatId) void transferChatClaim(chat.chatId, oldId, newId);
    }
    renameChatRequest(oldId, newId);
  }, []);

  /** Hand an in-flight or already-settled reply to the stored conversation.
   *  Used when a tab leaves this renderer: the destination is a different
   *  window with its own request registry and cannot see ours, but the chat
   *  store is shared. */
  const parkPendingReply = useCallback((tabId: string) => {
    const chatId = tabChatCache.current.get(tabId)?.chatId;
    if (!chatId) return;
    // A reply that settled while the tab was inactive is sitting unconsumed in
    // the registry — `getPendingChatRequest` deliberately reports nothing for
    // it, so it has to be taken separately or it goes out with the clear.
    const settled = takeSettledChatRequest(tabId);
    if (settled) {
      void appendReplyToChat(chatId, settled);
      return;
    }
    const inFlight = getPendingChatRequest(tabId);
    if (inFlight) void inFlight.then((reply) => appendReplyToChat(chatId, reply));
  }, []);

  const handleCollectionRenamed = (
    connectionId: string,
    dbName: string,
    oldName: string,
    newName: string
  ) => {
    // An Undo would write to the old name. The new name has no write counts
    // yet, so an open dialog's stamp could match again: dialogs lose theirs.
    // ponytail: retires every Undo and every dialog's stamp, not only those
    // for this collection.
    undoTokensRef.current.retire();
    writesAtOpenRef.current.clear();
    retargetQueues(tabs.filter((tab) => tab.connectionId === connectionId).map((tab) => tab.id), { database: dbName, collection: oldName }, newName);
    const renameTab = (tab: QueryTab): QueryTab => {
      if (tab.connectionId !== connectionId || tab.db !== dbName || tab.collection !== oldName) {
        return tab;
      }
      if (tab.type === 'index') {
        return { ...tab, id: `${connectionId}.${dbName}.${newName}.${tab.indexName}`, collection: newName };
      }
      if (tab.type === 'indexes') {
        return { ...tab, id: `indexes.${connectionId}.${dbName}.${newName}`, collection: newName };
      }
      if (tab.type === 'shell') {
        return { ...tab, id: `shell.${connectionId}.${dbName}.${newName}`, collection: newName };
      }
      if (tab.type === 'export') {
        return { ...tab, id: `export.${connectionId}.${dbName}.${newName}`, collection: newName };
      }
      if (tab.type === 'watch') {
        // Its own id scheme, and not optional: the generic form below is the
        // ordinary collection tab's id, so a renamed watch would collide with
        // an open query tab on the same namespace.
        return {
          ...tab,
          id: watchTabId(connectionId, dbName, newName),
          collection: newName,
        };
      }
      // Only the name changes: a tab type's own prefix is what keeps it apart from others.
      const id = tab.id.replace(`${connectionId}.${dbName}.${oldName}`, () => `${connectionId}.${dbName}.${newName}`);
      return { ...tab, id, collection: newName };
    };

    const renamedPairs = tabs
      .map(t => ({ oldId: t.id, newId: renameTab(t).id, isWatch: t.type === 'watch' }))
      .filter(p => p.oldId !== p.newId);
    setTabs(prev => prev.map(renameTab));
    renamedPairs.forEach(({ oldId, newId, isWatch }) => {
      // The tail was watching a namespace that no longer exists. Left alone it
      // would sit under the dead tab id for as long as the app runs, holding a
      // cursor nothing polls, while the renamed tab opens a second one.
      if (isWatch) void stopChangeStream(oldId);
      // A rename mints a new tab id, so the shell session has to follow it —
      // otherwise the live mongosh child is stranded under the dead id and the
      // renamed tab starts a second one.
      renameShellSession(oldId, newId);
      moveTabChatState(oldId, newId);
      dispatchWorkspace({ type: 'rename_tab', oldId, newId });
    });
    // The stored conversations still name the old collection; without this the
    // renamed tab reads its own chat as belonging somewhere else and refuses to
    // continue it.
    const renamedConnection = activeConnections.find((c) => c.id === connectionId);
    if (renamedConnection) {
      for (const variant of ['editor', 'shell'] as const) {
        void retargetChatScope(
          // Keyed like the panel that wrote these chats. Since an unsaved
          // connection stores under its ephemeral id, retargeting by display
          // name would leave its own conversations behind on the old namespace
          // — and, if that name matches a saved profile, would move THAT
          // profile's chats instead (#369 review).
          {
            connectionName: connectionQueryKeyFor(connectionId),
            database: dbName,
            collection: oldName,
            variant,
          },
          { database: dbName, collection: newName }
        );
      }
    }
    invalidatePaletteNamespaceIndex(connectionId);
  };

  const handleDatabaseDropped = (connectionId: string, dbName: string) => {
    invalidatePaletteNamespaceIndex(connectionId);
    const removed = tabs
      .filter(t => t.connectionId === connectionId && t.db === dbName)
      .map(t => t.id);
    setTabs(prev => prev.filter(t => t.connectionId !== connectionId || t.db !== dbName));
    dispatchWorkspace({ type: 'close_many', tabIds: removed });
  };

  const handleDatabaseRenamed = (connectionId: string, oldName: string, newName: string) => {
    undoTokensRef.current.retire(); // as in handleCollectionRenamed
    writesAtOpenRef.current.clear();
    retargetQueues(tabs.filter((tab) => tab.connectionId === connectionId).map((tab) => tab.id), { database: oldName }, newName);
    const renameTab = (tab: QueryTab): QueryTab => {
      if (tab.connectionId !== connectionId || tab.db !== oldName) {
        return tab;
      }
      if (tab.type === 'index') {
        return {
          ...tab,
          id: `${connectionId}.${newName}.${tab.collection}.${tab.indexName}`,
          db: newName,
        };
      }
      if (tab.type === 'indexes') {
        return { ...tab, id: `indexes.${connectionId}.${newName}.${tab.collection}`, db: newName };
      }
      if (tab.type === 'shell') {
        return {
          ...tab,
          id: `shell.${connectionId}.${newName}.${tab.collection || 'database'}`,
          db: newName,
        };
      }
      if (tab.type === 'export') {
        return {
          ...tab,
          id: `export.${connectionId}.${newName}.${tab.collection}`,
          db: newName,
        };
      }
      if (tab.type === 'watch') {
        return {
          ...tab,
          id: watchTabId(connectionId, newName, tab.collection),
          db: newName,
        };
      }
      // Only the name changes: a tab type's own prefix is what keeps it apart from others.
      return {
        ...tab,
        id: tab.id.replace(`${connectionId}.${oldName}`, () => `${connectionId}.${newName}`),
        db: newName,
      };
    };

    const renamedPairs = tabs
      .map(t => ({
        oldId: t.id,
        newId: renameTab(t).id,
        isShell: t.type === 'shell',
        isWatch: t.type === 'watch',
      }))
      .filter(p => p.oldId !== p.newId);
    setTabs(prev => prev.map(renameTab));
    renamedPairs.forEach(({ oldId, newId, isShell, isWatch }) => {
      // Watching a database that no longer exists. See the collection rename.
      if (isWatch) void stopChangeStream(oldId);
      // A rename mints a new tab id, so the shell session has to follow it —
      // otherwise the live mongosh child is stranded under the dead id and the
      // renamed tab starts a second one.
      renameTransactionDraft(oldId, newId);
      const moved = renameShellSession(oldId, newId);
      if (isShell) {
        // Moving the session is not enough when the DATABASE is what changed:
        // the retained mongosh child is still `use`-d into the old name, and
        // Sidebar renames with `dropSource: true`, so a write from this
        // apparently-renamed tab would recreate the database the rename just
        // dropped. Called synchronously, not off `moved`: the `setTabs` above
        // re-keys this tab, so React remounts the shell before any awaited
        // continuation would run and the new instance would seed itself from a
        // registry entry still naming the old database. The retarget only falls
        // back to awaiting the rename when nothing is cached to remount from.
        void retargetShellSessionDatabase(newId, newName, moved);
      }
      moveTabChatState(oldId, newId);
      dispatchWorkspace({ type: 'rename_tab', oldId, newId });
    });
    // Every conversation under the old database name — including collections
    // with no open tab, which this renderer cannot enumerate, so the backend
    // matches on the database alone.
    const renamedConnection = activeConnections.find((c) => c.id === connectionId);
    if (renamedConnection) {
      void retargetChatScope(
        { connectionName: connectionQueryKeyFor(connectionId), database: oldName },
        { database: newName }
      );
    }
    invalidatePaletteNamespaceIndex(connectionId);
  };

  const handleOpenIndexModalForCreate = (connectionId: string, dbName: string, collName: string) => {
    setIndexModalTarget({
      connectionId,
      db: dbName,
      collection: collName,
      initialData: null,
    });
    setIsIndexModalOpen(true);
  };

  // Fired by the DataGrid COLLSCAN suggestion banner: opens the create-index
  // flow pre-filled with the ESR-ordered keys, scoped to the active tab's own
  // connection/db/collection (preferred over parsing the explain namespace).
  const handleCreateSuggestedIndex = (tab: QueryTab, suggestion: IndexSuggestion) => {
    if (tab.type !== 'collection') return;
    setIndexModalTarget({
      connectionId: tab.connectionId,
      db: tab.db,
      collection: tab.collection,
      initialData: null,
      prefill: {
        name: suggestion.suggestedName,
        keys: suggestion.keys,
      },
    });
    setIsIndexModalOpen(true);
  };

  const handleOpenIndexModalForEdit = (
    connectionId: string,
    dbName: string,
    collName: string,
    spec: IndexDocument
  ) => {
    setIndexModalTarget({
      connectionId,
      db: dbName,
      collection: collName,
      initialData: spec,
    });
    setIsIndexModalOpen(true);
  };

  const handleSaveIndex = async (spec: IndexDocument, commitQuorum: string | null) => {
    // Dropping the index a save is building would abort the build.
    if (!indexModalTarget || isSavingIndex) return;
    setIsSavingIndex(true);
    const target = indexModalTarget;
    const { connectionId, db, collection, initialData } = target;
    const place = { id: connectionId, database: db, collection };
    const create = (document: IndexDocument, quorum: string | null) =>
      invoke('create_index', { ...place, spec: JSON.stringify(document), commitQuorum: quorum });
    const finish = () => {
      // A long build can outlast this modal, and another may be open by now.
      if (indexModalTargetRef.current === target) {
        setIsIndexModalOpen(false);
        setIndexModalTarget(null);
      }
      // Trigger sidebar refresh; an open viewer refetches on it too.
      setIndexMutationTrigger(prev => prev + 1);
      // Automatically open/focus the index tab!
      handleSelectIndex(connectionId, db, collection, spec.name);
    };

    try {
      // What collMod can change keeps the build, where the connection can run it.
      const edits = initialData ? inPlaceEdits(initialData, spec) : null;
      if (edits?.every(({ command }) => !isCommandBlocked(connectionId, command))) {
        for (const { command, args } of edits) {
          await invoke(command, { ...place, indexName: spec.name, ...args });
        }
        finish();
        return;
      }

      // Refused before an edit drops the old index, not after.
      const apiVersion = serverConnections.get(connectionId)?.apiVersion;
      if (!isPlainIndex(spec) && apiVersion !== undefined && apiVersion < 5) {
        toast(t('toast.indexOptionsNeedServerApi5', { version: apiVersion }), 'error');
        return;
      }

      if (!initialData) {
        await create(spec, commitQuorum);
        finish();
        return;
      }

      await invoke('delete_index', { ...place, indexName: initialData.name });
      try {
        await create(spec, commitQuorum);
      } catch (err: any) {
        // The new definition did not build, so put back the one just dropped.
        const original = withoutServerFields(initialData);
        try {
          await create(original, null);
          toast(t('toast.indexPutBack', { detail: err }), 'error');
        } catch {
          toast(t('toast.indexNotPutBack', { detail: err, spec: JSON.stringify(original) }), 'error');
        }
        setIndexMutationTrigger(prev => prev + 1);
        return;
      }
      // Under the same name the open tab is still right, and refetches.
      if (spec.name !== initialData.name) {
        closeTabById(`${connectionId}.${db}.${collection}.${initialData.name}`);
      }
      finish();
    } catch (err: any) {
      toast(t('toast.failedToSaveIndex', { detail: err }), 'error');
    } finally {
      setIsSavingIndex(false);
    }
  };

  const setIndexOption = (
    connectionId: string,
    dbName: string,
    collName: string,
    indexName: string,
    option: 'hidden' | 'prepareUnique' | 'unique',
    value: boolean
  ) =>
    invoke('set_index_option', { id: connectionId, database: dbName, collection: collName, indexName, option, value });

  const handleSetIndexOption = async (
    connectionId: string,
    dbName: string,
    collName: string,
    indexName: string,
    option: 'hidden' | 'prepareUnique',
    value: boolean
  ) => {
    try {
      await setIndexOption(connectionId, dbName, collName, indexName, option, value);
      setIndexMutationTrigger(prev => prev + 1);
    } catch (err: any) {
      toast(t('toast.failedToSaveIndex', { detail: err }), 'error');
    }
  };

  // Writes that would add a duplicate are refused from the first step, so the
  // second can check the documents. If it finds duplicates the index stays
  // prepared, and the viewer offers to undo that.
  const handleConvertToUnique = async (connectionId: string, dbName: string, collName: string, indexName: string) => {
    if (!(await confirm({
      title: t('admin:indexViewer.confirm.convertToUniqueTitle'),
      message: t('admin:indexViewer.confirm.convertToUniqueMessage'),
      confirmLabel: t('admin:indexViewer.actions.convertToUnique'),
    }))) return;
    try {
      await setIndexOption(connectionId, dbName, collName, indexName, 'prepareUnique', true);
      await setIndexOption(connectionId, dbName, collName, indexName, 'unique', true);
    } catch (err: any) {
      toast(t('toast.indexStaysNonUnique', { detail: err }), 'error');
    }
    setIndexMutationTrigger(prev => prev + 1);
  };

  const handleDeleteIndex = async (connectionId: string, dbName: string, collName: string, indexName: string) => {
    if (!(await confirmByTypedName(prompt, {
      title: t('admin:indexViewer.confirm.deleteTitle'),
      kind: 'index',
      expectedName: indexName,
      destructive: true,
    }, t))) return;
    try {
      await invoke('delete_index', {
        id: connectionId,
        database: dbName,
        collection: collName,
        indexName,
      });

      // Close the deleted index tab
      const tabId = `${connectionId}.${dbName}.${collName}.${indexName}`;
      closeTabById(tabId);

      // Trigger sidebar refresh
      setIndexMutationTrigger(prev => prev + 1);
      toast(t('toast.deleteIndexSuccess', { name: indexName }), 'success');
    } catch (err: any) {
      toast(t('toast.failedToDeleteIndex', { detail: err }), 'error');
    }
  };

  const closeTabById = (tabId: string) => {
    dispatchWorkspace({ type: 'close_tab', tabId });
  };

  // Passed to WorkspaceRoot/PaneView as their `dispatch`, and the single
  // choke point every other workspace action flows through — the ONLY place
  // `dispatchLayout` is called. Two responsibilities beyond forwarding to the
  // layout reducer:
  //  1. `close_tab` also needs `tabs` state and the builder-state cache kept
  //     in sync (panes close their own tabs by dispatching `close_tab`
  //     directly — drag/drop and split ops only touch the layout reducer;
  //     `closeTabById` above is just a thin wrapper for other call sites).
  //  2. Every action is mirrored to the backend store via `workspaceApply`
  //     (fire-and-forget), unless mirroring is globally suppressed
  //     (`mirroringEnabledRef` — Task 6 flips this off until the
  //     restore-on-boot snapshot settles) OR the frontend reducer itself
  //     no-opped the action (#97 phase 2 final review Fix 3 — see the
  //     no-op check below; there is no longer an `options.mirror` escape
  //     hatch, nothing ever used one — hydrate/reconnect renames bypass
  //     this function entirely via a raw `dispatchLayout`, same as
  //     `open_tab`'s persisted-payload enrichment below). `open_tab` is
  //     enriched with the persisted tab payload when `options.tab` is
  //     supplied (i.e. this call just created a brand-new frontend tab);
  //     reopening/refocusing an already-open tab omits it — the backend
  //     already has that tab's model. `toPersistedTab` returning null
  //     (export/import) means the tab must not be restored, not that the
  //     backend may ignore it: its open_tab goes without a tab payload, which
  //     leaves a placeholder id in the backend's layout tree. Both trees then
  //     hold the same tabs, so they split and fold alike (#370). See
  //     `unmirroredTabIdsRef`; the backend drops placeholders when it saves.
  const dispatchWorkspace = (
    action: WorkspaceAction,
    options?: { tab?: QueryTab; rememberClosed?: boolean }
  ) => {
    // Cross-window open dedupe (Phase 3 Task 4 — MANDATE from Task 2
    // review): the backend's own OpenTab dedupe only applies WITHIN one
    // window's tree, so it would happily accept a tab id that's already
    // open in a DIFFERENT window — the next `workspace_get`/`validate()`
    // would then choke on the same tab id living in two trees at once.
    // `lastWorkspaceRef` (seeded at boot, kept current by every accepted
    // `workspace-changed` event) is the full cross-window view; compare in
    // PROFILE-space (the backend's own space) since a live id is only
    // meaningful within the window that minted/owns the connection.
    // Every `open_tab` caller in this file does its own optimistic
    // `setTabs`/local-state update BEFORE calling `dispatchWorkspace` (it
    // has no way to know about a foreign duplicate ahead of time) — the
    // filter below undoes that speculative insert so the tab never lingers
    // in `tabs[]` unreferenced by any pane. `focus_window` (Phase 3 Task 5)
    // brings that foreign window to the front; fire-and-forget, same as
    // `spawn_saved_windows` above — losing this race (the window closed in
    // the meantime) is a no-op on the backend side, never an error worth
    // surfacing.
    if (action.type === 'open_tab') {
      const profileSpaceId = toProfileSpaceId(action.tabId, activeConnections);
      // A placeholder is that window's own business (its export form cannot be
      // shown from here), so only an id with a tab model counts as open there.
      const hasModel = lastWorkspaceRef.current?.tabs.some((t) => t.id === profileSpaceId);
      const foreignWindow = hasModel && lastWorkspaceRef.current?.windows.find(
        (w) =>
          w.id !== windowLabel() &&
          allTabIds({ root: w.splitTree, focusedPaneId: w.focusedPaneId }).includes(profileSpaceId)
      );
      if (foreignWindow) {
        setTabs((prev) => prev.filter((t) => t.id !== action.tabId));
        invoke('focus_window', { label: foreignWindow.id }).catch(console.warn);
        return;
      }
    }
    // Before the evictions below, which drop the builder states it keeps.
    const closedIds = action.type === 'close_tab'
      ? [action.tabId]
      : action.type === 'close_many' && options?.rememberClosed ? action.tabIds : [];
    for (const id of closedIds) {
      const closing = tabs.find(t => t.id === id);
      if (!closing) continue;
      closedTabsRef.current = rememberClosedTab(closedTabsRef.current, {
        tab: closedTabSnapshot(closing),
        builderState: tabBuilderStateCache.current.get(id),
      });
    }
    if (action.type === 'close_tab') {
      tabBuilderStateCache.current.delete(action.tabId);
      tabChatCache.current.delete(action.tabId);
      clearChatRequest(action.tabId);
      // The tab held its conversation for as long as it existed — panels do not
      // release on unmount, because an inactive tab is unmounted and still owns
      // its chat. Closing is where that ends.
      releaseChatsForTab(action.tabId);
      // A watch cursor is a server-side resource that deliberately outlives an
      // unmount — inactive tabs are unmounted while still open. Closing the
      // tab is where it ends.
      void stopChangeStream(action.tabId);
      void disposeShellSession(action.tabId);
      // #91: forget this tab's generate-task tracking on close (running or
      // finished) — otherwise reopening "Generate Data…" on the same
      // namespace reuses the same deterministic tab id and the fresh view
      // would immediately render the OLD task's progress bar. `close_many`
      // (below) gets the identical treatment for the multi-tab-close path.
      generateTaskIdsRef.current.delete(action.tabId);
      setTabs(prev => prev.filter(t => t.id !== action.tabId));
    }
    if (action.type === 'close_many') {
      // Same eviction as close_tab, just over `action.tabIds`. Of this
      // action's three call sites, only `handleDatabaseDropped` (dropping a
      // database) is exploitable for `generateTaskIdsRef`: it reuses the
      // connection's existing connectionId, so a later-recreated db.coll
      // can resolve the SAME deterministic `generate.<connId>.<db>.<coll>`
      // tab id a stale entry was keyed under. The other two `close_many`
      // sites tear down an entire connection instead (Sidebar's
      // `onDisconnect`, and the cross-window connection-removal listener —
      // which calls `dispatchLayout` directly and never reaches this
      // function at all): `connect_db` mints a fresh connectionId on every
      // connect, so any stale entries either of those leaves behind
      // permanently fall outside the tab-id space any future tab could
      // ever resolve — harmless, not reachable again. No fix needed there.
      const closing = new Set(action.tabIds);
      action.tabIds.forEach((id) => {
        generateTaskIdsRef.current.delete(id);
        tabBuilderStateCache.current.delete(id);
        tabChatCache.current.delete(id);
        clearChatRequest(id);
        releaseChatsForTab(id);
        void stopChangeStream(id);
        void disposeShellSession(id);
      });
      // Prune `tabs[]` here rather than leaving it to the caller. Every
      // pre-existing call site happened to do its own `setTabs` first, so the
      // gap was invisible until a new one did not — and the symptom is a
      // layout/tabs mismatch ("tabs[] contains ids missing from workspace
      // layout") rather than anything that points at the cause. Filtering twice
      // is harmless; forgetting to filter is not. `close_tab` already does this.
      setTabs((prev) => prev.filter((t) => !closing.has(t.id)));
    }
    dispatchLayout(action);

    // Skip mirroring an action the frontend reducer itself no-opped on —
    // e.g. `split_pane` moving a pane's only tab. The reducer is pure and
    // returns the SAME layout object reference for a no-op, so identity comparison is exact, no deep-equal needed.
    // React still sees the dispatch above (a harmless no-op there too) —
    // only the backend mirror is skipped: backend only sees ops the
    // frontend actually applied. `layoutRef.current` (not the `layout`
    // render-scope closure) because multiple `dispatchWorkspace` calls can
    // land in one synchronous handler (rename storms) — see layoutRef's
    // declaration above for why the closure value would be stale for the
    // second and later calls in that case.
    // This trial reducer call used to need a snapshot/restore bracket
    // (`snapshotLayoutIds`/`restoreLayoutIds`) around it: `workspaceReducer`
    // minted fresh pane/split ids via module-level counters, and this
    // trial's return value is discarded except for reference-identity
    // comparison — left unchecked, a real `split_pane` minted TWICE per
    // dispatch (once here, once more when React actually applies the action
    // during render), so the id React committed ended up one generation
    // ahead of what the mirrored op caused the backend to mint from its own,
    // separately-counted id space. Minting is now a stateless scan of the
    // layout being reduced (model.ts's `nextPaneId`/`nextSplitId`, #197) —
    // the same (layout, action) pair always mints the same id no matter how
    // many times it's evaluated, so this trial call and the later real
    // render-time application naturally mint identical ids with no
    // bracketing required. `nextLayout` below is a different object than
    // what React eventually commits, but its pane/split ids are identical,
    // so using it for the optimistic `layoutRef.current` advance (compared
    // against by later same-tick dispatches) stays accurate.
    const currentLayout = layoutRef.current;
    const nextLayout = workspaceReducer(currentLayout, action);
    layoutRef.current = nextLayout;
    const isNoOp = nextLayout === currentLayout;

    if (isNoOp || !mirroringEnabledRef.current) {
      if (action.type === 'close_tab') unmirroredTabIdsRef.current.delete(action.tabId);
      return;
    }

    // Every `actionToOp` call below passes `activeConnections` so live
    // connection-id fields translate to `profile:<profileId>` form before
    // reaching `workspace_apply` — see persistence.ts's "Global Constraint"
    // note. `unmirroredTabIdsRef` bookkeeping below always compares against
    // the RAW action id (pre-translation, i.e. the frontend's own id space),
    // since that's the space the ref is populated and queried in throughout.
    switch (action.type) {
      case 'open_tab': {
        if (options?.tab) {
          const conn = activeConnections.find(c => c.id === options.tab!.connectionId)
            ?? disconnectedProfileConnection(options.tab.connectionId);
          const builderState = tabBuilderStateCache.current.get(options.tab.id);
          const persisted = toPersistedTab(options.tab, conn, builderState);
          if (persisted === null) unmirroredTabIdsRef.current.add(action.tabId);
          else unmirroredTabIdsRef.current.delete(action.tabId);
          // Ordered on the tab, like the close below: reopening a collection
          // reuses its id, and this must not overtake the close of the tab that
          // had it (#326 review).
          applyTabOp(
            [toProfileSpaceId(action.tabId, activeConnections)],
            actionToOp(action, persisted, activeConnections)
          );
          return;
        }
        applyTabOp(
          [toProfileSpaceId(action.tabId, activeConnections)],
          actionToOp(action, undefined, activeConnections)
        );
        return;
      }
      // Two things a close has to get right, both because tab ids are
      // deterministic: close and reopen the same collection and the id comes
      // back. A queued patch would attach to the new model, restoring an editor
      // the user closed — so it is dropped. And a write already on its way
      // would do the same, so the close is ordered behind it rather than racing
      // it, and the reopen behind the close (#326 review).
      case 'close_tab':
        cancelTabState(toProfileSpaceId(action.tabId, activeConnections));
        unmirroredTabIdsRef.current.delete(action.tabId);
        applyTabOp(
          [toProfileSpaceId(action.tabId, activeConnections)],
          actionToOp(action, undefined, activeConnections)
        );
        return;
      case 'close_many': {
        const closing = action.tabIds.map(id => toProfileSpaceId(id, activeConnections));
        cancelTabState(closing);
        action.tabIds.forEach(id => unmirroredTabIdsRef.current.delete(id));
        applyTabOp(closing, actionToOp(action, undefined, activeConnections));
        return;
      }
      // Ordered against both ids. A rename gives the tab a new id at once, so
      // its draft is mirrored under the new one while `rename_tab` is still on
      // its way: arriving first, that update finds no such tab and succeeds as
      // a no-op, and the rename then carries only the older draft — text lost
      // with nothing left pending to say so (#326 review).
      case 'rename_tab':
        // The queued patch follows the tab.
        renameTabState(
          toProfileSpaceId(action.oldId, activeConnections),
          toProfileSpaceId(action.newId, activeConnections)
        );
        if (unmirroredTabIdsRef.current.has(action.oldId)) {
          unmirroredTabIdsRef.current.delete(action.oldId);
          unmirroredTabIdsRef.current.add(action.newId);
        }
        applyTabOp(
          [
            toProfileSpaceId(action.oldId, activeConnections),
            toProfileSpaceId(action.newId, activeConnections),
          ],
          actionToOp(action, undefined, activeConnections)
        );
        return;
      default:
        workspaceApply(actionToOp(action, undefined, activeConnections));
    }
  };

  // Tab strip right-click menu (Phase 3 Task 5): detach the tab into a new
  // window, or move it straight into an already-open one. Both cross-window
  // ops are backend-authoritative (see `moveTabToWindow`'s doc comment in
  // workspaceStore.ts) — neither handler below touches `dispatchLayout`
  // directly; the eventual `workspace-changed` broadcast reconciles this
  // window (and the target window) via the existing crossWindow echo path.
  const [tabContextMenu, setTabContextMenu] = useState<{ tabId: string; x: number; y: number } | null>(null);

  const handleTabContextMenu = (tabId: string, e: React.MouseEvent) => {
    // Sole tab in this window, no other windows to move to: buildTabContextMenuItems
    // returns [] and an empty ContextMenu would render as an empty floating box.
    // Skip opening the menu entirely in that case.
    if (buildTabContextMenuItems(tabId).length === 0) return;
    setTabContextMenu({ tabId, x: e.clientX, y: e.clientY });
  };

  /** Whether this tab can change window right now, and readies it if so.
   *
   *  A save in flight blocks the move. The request belongs to this window and
   *  settles here, so it cannot travel — and `carriedDocumentEdit` drops
   *  `saving` precisely because an arriving tab must not claim a request the
   *  destination cannot finish. But that leaves the destination's Save enabled
   *  over a document that is already being written, and the clear this window
   *  sends on success is not a cross-window op, so the destination never learns
   *  the insert happened: one more click and the document is written twice
   *  (#326 review). Waiting for the save is the honest answer — it is brief,
   *  and the alternative is a duplicate.
   *
   *  Otherwise a tab that holds an edit has its pending mirror flushed, so
   *  what the destination reads is the draft as it stands rather than one
   *  debounce behind. Only then: a tab with no edit has nothing at stake here,
   *  and flushing it would put a write in front of every move that never used
   *  to be there. */
  const readyForWindowChange = async (tabId: string): Promise<boolean> => {
    if (hasQueuedOps(tabId)) {
      toast(t('toast.transactionQueued'), 'error');
      return false;
    }
    const profileId = toProfileSpaceId(tabId, activeConnections);
    // The editor holds the last keys until typing pauses; they must reach the
    // tab before it is read, and again after every await below.
    documentEditFlushRef.current?.();
    // Re-read on every pass, from the ref rather than the render closure: the
    // await below is a gap the user can type, cancel or start a save in, and a
    // check made before it describes a state the move no longer happens in
    // (#326 review). Each pass either finds nothing left to send, or sends it
    // and looks again.
    for (let pass = 0; pass < 4; pass++) {
      const edit = tabsRef.current.find(x => x.id === tabId)?.documentEdit;
      // Asked of the requests, not of the edit on screen. A save whose edit has
      // since been replaced is still a save this window cannot hand to another
      // one, and the edit that replaced it says nothing about it (#326 review).
      if (pendingSavesRef.current.some(s => s.tabId === tabId)) {
        toast(t('toast.documentSaveInProgress'), 'error');
        return false;
      }
      // Not `if (edit)`: cancelling one removes it from the tab immediately
      // while its `document_edit: null` is still queued, so at that moment the
      // tab has no edit and the backend still holds the draft the move would
      // carry — an already-inserted document among them, offered to the
      // destination to submit again.
      if (!edit && !hasPendingDocumentEdit(profileId)) return true;
      // Awaited, not merely called first. Both are separate backend commands,
      // so starting the flush buys no ordering: the move could take the store
      // first and snapshot the older draft, and the update landing afterwards
      // is not a cross-window op for the destination to reconcile.
      if (!(await flushTabState(profileId))) {
        // The write did not land, so the backend still holds the older model.
        // Moving now would carry that instead — dropping the newest draft, or
        // reviving an editor whose insert already succeeded for the destination
        // to submit a second time (#326 review).
        toast(t('toast.documentEditNotSynced'), 'error');
        return false;
      }
      if (documentEditFlushRef.current?.()) continue;
      if (!hasPendingDocumentEdit(profileId)) {
        // Settled: nothing new arrived while that was in flight.
        const still = tabsRef.current.find(x => x.id === tabId)?.documentEdit;
        if (!still?.saving) return true;
      }
    }
    // Four passes and the edit is still moving. Rather than carry a draft that
    // may already be stale again, leave the tab where it is and say so.
    toast(t('toast.documentSaveInProgress'), 'error');
    return false;
  };

  /** Freezes a tab's edit from the moment its move is dispatched.
   *
   *  The move is fire-and-forget: the backend may already have taken the tab's
   *  snapshot while this window still shows it, and it stays interactive until
   *  the reconciliation broadcast removes it. Anything typed in that window is
   *  mirrored under an id the destination no longer reconciles — text lost in
   *  front of the user — and a save started there does not travel, since
   *  `carriedDocumentEdit` drops `saving`, leaving the destination free to
   *  submit the same insert again (#326 review).
   *
   *  Released when the tab leaves, and on a timer besides: a move that never
   *  happens must not stand the editor down for the rest of the session. */
  const lockTabForWindowChange = (tabId: string) => {
    setMovingTabIds(prev => new Set(prev).add(tabId));
    window.setTimeout(() => {
      setMovingTabIds(prev => {
        if (!prev.has(tabId)) return prev;
        const next = new Set(prev);
        next.delete(tabId);
        return next;
      });
    }, WINDOW_CHANGE_LOCK_MS);
  };

  const handleDetachTab = async (tabId: string) => {
    if (!(await readyForWindowChange(tabId))) return;
    lockTabForWindowChange(tabId);
    retireUndoForTab(tabId);
    detachTabToNewWindow(toProfileSpaceId(tabId, activeConnections));
  };

  const handleMoveTab = async (tabId: string, targetWindowId: string) => {
    if (!(await readyForWindowChange(tabId))) return;
    lockTabForWindowChange(tabId);
    retireUndoForTab(tabId);
    moveTabToWindow(toProfileSpaceId(tabId, activeConnections), targetWindowId);
    // Final whole-branch review, Fix 4(b): the "Move to <window>" list is
    // built from `lastWorkspaceRef` (the last-known cross-window document),
    // which can list a window whose OS window died without a clean
    // `WindowClosed` record — a dead move target. `focus_window`'s widened
    // backend contract (windows.rs) spawns `targetWindowId` if the store
    // still remembers it but no OS window is currently open, and just
    // focuses it otherwise — fire-and-forget, same as the cross-window open
    // dedupe's own `focus_window` call above.
    invoke('focus_window', { label: targetWindowId }).catch(console.warn);
  };

  // Simplest correct rule (documented, per the task brief): "Detach to New
  // Window" is hidden unless THIS window currently holds more than one tab
  // across ALL its panes (`allTabIds(layout).length > 1`) — the same single
  // condition covers both cases the spec calls out: detaching the sole tab
  // of a secondary window is a backend no-op (`apply_detach_tab`'s
  // "already alone" guard), and detaching a main window's only tab is
  // pointless churn (destroy-and-recreate an equivalent window). "Move to
  // Window" has no such restriction — moving a window's sole tab elsewhere
  // is meaningful (it empties this window, which then closes itself via the
  // tabs-empty effect above) — it's gated only on other windows existing.
  // Unmirrored (export/import) tabs can't participate in either — the
  // backend has no record of them — so both are hidden for them, replaced
  // by a single disabled, explanatory entry.
  const buildTabContextMenuItems = (tabId: string): ContextMenuItem[] => {
    // Unmirrored (export/import/generate) tabs exist only in this renderer, so
    // anything that hands the tab to the BACKEND is unavailable to them. The
    // close group is not in that category — closing is purely local, and
    // `dispatchWorkspace` already strips unmirrored ids from what it mirrors,
    // for `close_many` as well as `close_tab`. Gating the WHOLE menu on this
    // left an export tab unable to close itself or its neighbours at all.
    const isUnmirrored = unmirroredTabIdsRef.current.has(tabId);
    const items: ContextMenuItem[] = [];

    const dupSource = tabs.find((t) => t.id === tabId && t.type === 'collection');
    if (dupSource && !isUnmirrored) {
      items.push({
        label: tShell('workspaceTabBar.contextMenu.duplicateTab'),
        icon: <Copy />,
        onClick: () => handleDuplicateTab(tabId),
      });
    }

    if (dupSource) {
      const stableTabId = toProfileSpaceId(tabId, activeConnections);
      const selected = tabColors[stableTabId];
      items.push({
        label: tShell('workspaceTabBar.contextMenu.tabColorDefault'),
        icon: <span className="size-3 rounded-full border border-current" />,
        separatorBefore: items.length > 0,
        onClick: () => setTabColors(saveTabColor(stableTabId, undefined)),
      });
      TAB_COLORS.forEach(color => {
        const colorId = color.id as TabColorId;
        items.push({
          label: tabColorLabel(tShell, colorId),
          icon: (
            <span
              className={`size-3 rounded-full ${selected === colorId ? 'ring-2 ring-ring ring-offset-1' : ''}`}
              style={{ backgroundColor: tabColorCss(colorId) }}
            />
          ),
          onClick: () => setTabColors(saveTabColor(stableTabId, colorId)),
        });
      });
    }

    if (!isUnmirrored && allTabIds(layout).length > 1) {
      items.push({
        label: tShell('workspaceTabBar.contextMenu.detachToNewWindow'),
        icon: <ExternalLink />,
        separatorBefore: items.length > 0,
        onClick: () => handleDetachTab(tabId),
      });
    }

    // Close group. Scoped to the pane holding this tab, which is what "others"
    // and "to the right" mean on a tab strip — a second pane's tabs are a
    // different strip and are left alone. `close_many` is one op rather than a
    // loop of `close_tab`, so the pane folds once and the backend sees a single
    // mirrored action.
    const paneTabIds = paneOfTab(layout.root, tabId)?.tabIds ?? [];
    const tabIndex = paneTabIds.indexOf(tabId);
    // Quick Start is the workspace's home tab, not a document: a bulk close
    // aimed at query tabs should not sweep it away as collateral. Closing it
    // deliberately still works — its own X, and Close Tab when it is the tab
    // that was right-clicked.
    const isBulkClosable = (id: string) =>
      id !== tabId && tabs.find((t) => t.id === id)?.type !== 'quickstart';
    const otherTabIds = paneTabIds.filter(isBulkClosable);
    const rightTabIds = (tabIndex >= 0 ? paneTabIds.slice(tabIndex + 1) : []).filter(isBulkClosable);

    items.push({
      label: tShell('workspaceTabBar.contextMenu.closeTab'),
      icon: <X />,
      separatorBefore: items.length > 0,
      onClick: () => closeTabById(tabId),
    });
    if (otherTabIds.length > 0) {
      items.push({
        label: tShell('workspaceTabBar.contextMenu.closeOthers'),
        icon: <XSquare />,
        onClick: () => dispatchWorkspace({ type: 'close_many', tabIds: otherTabIds }, { rememberClosed: true }),
      });
    }
    if (rightTabIds.length > 0) {
      items.push({
        label: tShell('workspaceTabBar.contextMenu.closeToTheRight'),
        icon: <ChevronsRight />,
        onClick: () => dispatchWorkspace({ type: 'close_many', tabIds: rightTabIds }, { rememberClosed: true }),
      });
    }

    const otherWindows = (lastWorkspaceRef.current?.windows ?? []).filter((w) => w.id !== windowLabel());
    const allTabs = lastWorkspaceRef.current?.tabs ?? [];
    // Separator only when there's something above to separate from (i.e. a
    // "Detach to New Window" item was actually pushed) — otherwise the
    // first "Move to" entry would render an orphan divider line at the very
    // top of the menu.
    (isUnmirrored ? [] : otherWindows).forEach((w, i) => {
      const hint = activeTabHintFor(w, allTabs, t);
      const target = hint ? `${w.id} (${hint})` : w.id;
      items.push({
        label: tShell('workspaceTabBar.contextMenu.moveToWindow', { target }),
        icon: <MoveRight />,
        separatorBefore: i === 0 && items.length > 0,
        onClick: () => handleMoveTab(tabId, w.id),
      });
    });

    // Kept as a trailing note rather than the whole menu: it now explains what
    // is ABSENT (detach/move) instead of standing in for everything.
    if (isUnmirrored) {
      const explanation = tShell('workspaceTabBar.contextMenu.unmirroredExplanation');
      items.push({
        label: explanation,
        onClick: () => {},
        disabled: true,
        title: explanation,
        separatorBefore: items.length > 0,
      });
    }

    return items;
  };

  const cycleTab = (dir: 1 | -1) => {
    const p = focusedPane;
    if (!p || p.tabIds.length < 2) return;
    const i = p.tabIds.indexOf(p.activeTabId ?? '');
    const next = p.tabIds[(i + dir + p.tabIds.length) % p.tabIds.length];
    dispatchWorkspace({ type: 'set_active', paneId: p.id, tabId: next });
  };

  // A session-restored tab is still `profile:<id>` until it reconnects; this
  // stands in for its connection so a reopen persists it under that profile.
  const disconnectedProfileConnection = (connectionId: string) => {
    if (!connectionId.startsWith('profile:')) return undefined;
    const profileId = connectionId.slice('profile:'.length);
    return { id: connectionId, profileId, name: restoredProfileNames.get(profileId) ?? '' };
  };

  const reopenClosedTab = () => {
    const { entry, history } = takeClosedTab(closedTabsRef.current, (tab) =>
      tab.type === 'settings' || tab.type === 'tasks' || tab.type === 'activity'
        || tab.connectionId.startsWith('profile:')
        || activeConnections.some(c => c.id === tab.connectionId)
    );
    closedTabsRef.current = history;
    if (!entry) return;
    const { tab: closed, builderState } = entry;
    // Its profile may have connected since it closed: come back live, not as a banner.
    const live = closed.connectionId.startsWith('profile:')
      ? activeConnections.find(c => `profile:${c.profileId}` === closed.connectionId)
      : undefined;
    const id = live ? toLiveSpaceId(closed.id, activeConnections) : closed.id;
    const connectionId = live ? live.id : closed.connectionId;
    if (tabs.some(t => t.id === id)) {
      dispatchWorkspace({ type: 'open_tab', tabId: id });
      return;
    }
    const runsQuery = closed.type === 'collection' && !connectionId.startsWith('profile:');
    // A $out/$merge pipeline stays in the builder but only runs when the user presses Run.
    const writes = detectAggregateWriteStage(closed.lastAggregate).hasWriteStage;
    const restoredBuilder = builderState
      ?? (writes ? builderStateFromQueryTab(closed.lastQuery, closed.lastAggregate, closed.lastCollation) : undefined);
    if (restoredBuilder) tabBuilderStateCache.current.set(id, restoredBuilder);
    const reopened: QueryTab = {
      ...closed,
      ...(writes && { lastAggregate: undefined, lastCollation: undefined }),
      id,
      connectionId,
      results: [],
      loading: runsQuery,
      error: null,
      explainResult: null,
    };
    setTabs(prev => [...prev, reopened]);
    dispatchWorkspace({ type: 'open_tab', tabId: id }, { tab: reopened });
    if (runsQuery) {
      void loadTabResults(id, connectionId, reopened.db, reopened.collection, lastQueryDefOf(reopened));
    }
  };

  const runTabCommand = (command: TabCommand) => {
    switch (command.type) {
      case 'close-tab':
        if (!activeTabId) return;
        // Main always falls back to Quick Start, so closing a lone Quick Start
        // would only flash it away and back.
        if (isMainWindow && tabs.length === 1 && activeTabId === QUICK_START_TAB_ID) return;
        closeTabById(activeTabId);
        return;
      case 'new-tab': {
        const active = tabs.find(t => t.id === activeTabId);
        if (active?.type === 'collection') {
          void handleSelectCollection(active.connectionId, active.db, active.collection, undefined, { newTab: true });
        } else {
          openQuickStartTab();
        }
        return;
      }
      case 'reopen-closed-tab':
        reopenClosedTab();
        return;
      case 'open-settings':
        handleOpenSettingsTab();
        return;
      default: {
        if (!focusedPane) return;
        const target = targetTabId(focusedPane.tabIds, focusedPane.activeTabId, command);
        if (target && target !== focusedPane.activeTabId) {
          dispatchWorkspace({ type: 'set_active', paneId: focusedPane.id, tabId: target });
        }
      }
    }
  };
  const runTabCommandRef = useRef(runTabCommand);
  runTabCommandRef.current = runTabCommand;

  useEffect(() => {
    const mac = isMacPlatform();
    const onKey = (e: KeyboardEvent) => {
      const command = tabCommandForKey(e, mac);
      if (!command) return;
      e.preventDefault();
      runTabCommandRef.current(command);
    };
    window.addEventListener('keydown', onKey);
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    subscribeTabCommand((payload) => {
      const command = tabCommandFromMenu(payload);
      if (command) runTabCommandRef.current(command);
    })
      .then((fn) => (cancelled ? fn() : (unlisten = fn)))
      .catch(() => {});
    return () => {
      cancelled = true;
      window.removeEventListener('keydown', onKey);
      unlisten?.();
    };
  }, []);

  const openQuickStartTab = () => {
    const alreadyOpen = tabs.some(t => t.id === QUICK_START_TAB_ID);
    if (!alreadyOpen) {
      const qs = createQuickStartTab();
      setTabs(prev => prev.some(t => t.id === QUICK_START_TAB_ID) ? prev : [...prev, qs]);
      dispatchWorkspace({ type: 'open_tab', tabId: QUICK_START_TAB_ID }, { tab: qs });
      return;
    }
    dispatchWorkspace({ type: 'open_tab', tabId: QUICK_START_TAB_ID });
  };

  // Command palette: Cmd/Ctrl+K from anywhere in the workspace.
  const [isPaletteOpen, setIsPaletteOpen] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setIsPaletteOpen(v => !v);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  // Dynamic palette items load only after the user starts searching, so opening
  // command mode does not immediately inventory every connected cluster.
  const [paletteDynamicItems, setPaletteDynamicItems] = useState<PaletteAction[]>([]);
  const [paletteQuery, setPaletteQuery] = useState('');
  const paletteDynamicLoadKey = React.useRef<string | null>(null);
  const paletteNamespaceScope = sidebarFilterQuery.trim();
  const shouldLoadPaletteDynamic =
    isPaletteOpen && (paletteQuery.trim().length >= 2 || paletteNamespaceScope.length >= 2);
  const invalidatePaletteNamespaceIndex = React.useCallback((connectionId?: string) => {
    clearNamespaceIndex(connectionId);
    paletteDynamicLoadKey.current = null;
    setPaletteDynamicItems(prev => prev.length === 0 ? prev : []);
  }, []);
  useEffect(() => {
    if (collectionMutationTrigger > 0) invalidatePaletteNamespaceIndex();
  }, [collectionMutationTrigger, invalidatePaletteNamespaceIndex]);
  useEffect(() => {
    if (!shouldLoadPaletteDynamic) {
      paletteDynamicLoadKey.current = null;
      setPaletteDynamicItems(prev => prev.length === 0 ? prev : []);
      return;
    }
    const collTabs = tabs.filter(t => t.type === 'collection');
    const loadKey = [
      activeConnections.map(c => `${c.id}:${c.name}`).join('|'),
      collTabs.map(t => `${t.id}:${t.connectionId}:${t.db}:${t.collection}`).join('|'),
      paletteNamespaceScope,
      shellI18n.language,
    ].join('::');
    if (paletteDynamicLoadKey.current === loadKey) return;
    paletteDynamicLoadKey.current = loadKey;
    let alive = true;
    (async () => {
      const items: PaletteAction[] = [];
      const namespaces = await loadNamespaceIndex(activeConnections.map(c => ({ id: c.id, name: c.name })));
      for (const ns of namespaces) {
        for (const coll of ns.collections) {
          if (!matchesNamespaceScope(paletteNamespaceScope, { connectionName: ns.connectionName, db: ns.db, collection: coll })) {
            continue;
          }
          items.push({
            id: `coll:${ns.connectionId}:${ns.db}:${coll}`,
            title: coll,
            hint: `${ns.connectionName} · ${ns.db}`,
            keywords: tShell('commandPalette.dynamic.collectionKeywords', { db: ns.db, connectionName: ns.connectionName }),
            run: () => { void handleSelectCollection(ns.connectionId, ns.db, coll); },
          });
        }
      }
      await Promise.all(collTabs.map(async (t) => {
        try {
          const connectionName = connectionNameFor(t.connectionId);
          if (!matchesNamespaceScope(paletteNamespaceScope, { connectionName, db: t.db, collection: t.collection })) {
            return;
          }
          // Keyed like every other reader of this store. The scope match above
          // stays on the display name — that is what the user typed — but the
          // load must not, or the palette lists a saved profile's queries as
          // actions bound to a trial tab and runs them there (#369 review).
          const cq = await loadCollectionQueries(
            connectionQueryKeyFor(t.connectionId),
            t.db,
            t.collection,
          );
          for (const s of cq.saved) {
            items.push({
              id: `saved:${t.id}:${s.id}`,
              title: tShell('commandPalette.dynamic.savedQueryTitle', { name: s.name }),
              hint: `${t.db}.${t.collection}`,
              keywords: tShell('commandPalette.dynamic.savedQueryKeywords', { collection: t.collection, db: t.db }),
              run: () => { void handleSelectCollection(t.connectionId, t.db, t.collection, s.query); },
            });
          }
        } catch { /* store unavailable — skip */ }
      }));
      if (alive) setPaletteDynamicItems(items);
    })();
    return () => { alive = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shouldLoadPaletteDynamic, activeConnections, tabs, paletteNamespaceScope, shellI18n.language]);

  const paletteActions: PaletteAction[] = [
    { id: 'new-connection', title: tShell('commandPalette.paletteActions.newConnection.title'), keywords: tShell('commandPalette.paletteActions.newConnection.keywords'), run: () => setIsConnectionModalOpen(true) },
    { id: 'toggle-theme', title: tShell('commandPalette.paletteActions.toggleTheme.title'), keywords: tShell('commandPalette.paletteActions.toggleTheme.keywords'), run: toggleTheme },
    { id: 'open-settings', title: tShell('commandPalette.paletteActions.openSettings.title'), keywords: tShell('commandPalette.paletteActions.openSettings.keywords'), run: handleOpenSettingsTab },
    { id: 'open-activity', title: tShell('commandPalette.paletteActions.openActivity.title'), keywords: tShell('commandPalette.paletteActions.openActivity.keywords'), run: handleOpenActivityTab },
    { id: 'open-quickstart', title: tShell('commandPalette.paletteActions.openQuickstart.title'), keywords: tShell('commandPalette.paletteActions.openQuickstart.keywords'), run: openQuickStartTab },
    { id: 'refresh-palette-index', title: tShell('commandPalette.paletteActions.refreshPaletteIndex.title'), keywords: tShell('commandPalette.paletteActions.refreshPaletteIndex.keywords'), run: () => invalidatePaletteNamespaceIndex() },
    { id: 'density-roomy', title: tShell('commandPalette.paletteActions.densityRoomy.title'), keywords: tShell('commandPalette.paletteActions.densityRoomy.keywords'), run: () => setSpacingDensity('roomy') },
    { id: 'density-cozy', title: tShell('commandPalette.paletteActions.densityCozy.title'), keywords: tShell('commandPalette.paletteActions.densityCozy.keywords'), run: () => setSpacingDensity('cozy') },
    { id: 'density-compact', title: tShell('commandPalette.paletteActions.densityCompact.title'), keywords: tShell('commandPalette.paletteActions.densityCompact.keywords'), run: () => setSpacingDensity('compact') },
    ...(activeTab && activeTab.type === 'collection' ? [
      ...(isCommandBlocked(activeTab.connectionId, 'start_mongosh_session') ? [] : [{ id: 'open-shell', title: tShell('commandPalette.paletteActions.openShell.title'), hint: `${activeTab.db}.${activeTab.collection}`, keywords: tShell('commandPalette.paletteActions.openShell.keywords'), run: () => handleOpenShell(activeTab.connectionId, activeTab.db, activeTab.collection) }]),
      ...(isCommandBlocked(activeTab.connectionId, 'start_collection_export') || isCommandBlocked(activeTab.connectionId, 'start_filtered_export') ? [] : [{ id: 'export-collection', title: tShell('commandPalette.paletteActions.exportCollection.title'), hint: `${activeTab.db}.${activeTab.collection}`, keywords: tShell('commandPalette.paletteActions.exportCollection.keywords'), run: () => handleOpenExportTab(activeTab) }]),
      ...(isCommandBlocked(activeTab.connectionId, 'analyze_schema') ? [] : [{ id: 'analyze-schema', title: tShell('commandPalette.paletteActions.analyzeSchema.title'), hint: `${activeTab.db}.${activeTab.collection}`, keywords: tShell('commandPalette.paletteActions.analyzeSchema.keywords'), run: () => handleOpenSchemaTab(activeTab.connectionId, activeTab.db, activeTab.collection) }]),
    ] : []),
    ...(activeTabId ? [{ id: 'close-tab', title: tShell('commandPalette.paletteActions.closeTab.title'), keywords: tShell('commandPalette.paletteActions.closeTab.keywords'), run: () => closeTabById(activeTabId) }] : []),
    ...(focusedPane && focusedPane.tabIds.length > 1 ? [
      { id: 'next-tab', title: tShell('commandPalette.paletteActions.nextTab.title'), keywords: tShell('commandPalette.paletteActions.nextTab.keywords'), run: () => cycleTab(1) },
      { id: 'prev-tab', title: tShell('commandPalette.paletteActions.prevTab.title'), keywords: tShell('commandPalette.paletteActions.prevTab.keywords'), run: () => cycleTab(-1) },
    ] : []),
    ...(activeTabId && focusedPane && focusedPane.tabIds.length > 1 ? [
      { id: 'workspace.split-right', title: tShell('commandPalette.paletteActions.splitRight.title'), keywords: tShell('commandPalette.paletteActions.splitRight.keywords'), run: () => dispatchWorkspace({ type: 'split_pane', paneId: focusedPane.id, dir: 'row', side: 'end', moveTabId: activeTabId }) },
      { id: 'workspace.split-down', title: tShell('commandPalette.paletteActions.splitDown.title'), keywords: tShell('commandPalette.paletteActions.splitDown.keywords'), run: () => dispatchWorkspace({ type: 'split_pane', paneId: focusedPane.id, dir: 'col', side: 'end', moveTabId: activeTabId }) },
    ] : []),
    ...(allPanes(layout.root).length > 1 ? [
      { id: 'workspace.focus-next-pane', title: tShell('commandPalette.paletteActions.focusNextPane.title'), keywords: tShell('commandPalette.paletteActions.focusNextPane.keywords'), run: () => {
        const panes = allPanes(layout.root);
        const i = panes.findIndex(p => p.id === layout.focusedPaneId);
        dispatchWorkspace({ type: 'focus_pane', paneId: panes[(i + 1) % panes.length].id });
      } },
    ] : []),
    ...activeConnections.filter(c => !MONITORING_READS.every(cmd => isCommandBlocked(c.id, cmd))).map(c => ({
      id: `monitoring:${c.id}`,
      title: tShell('commandPalette.paletteActions.openMonitoring.title', { name: c.name }),
      keywords: tShell('commandPalette.paletteActions.openMonitoring.keywords'),
      run: () => handleOpenMonitoringTab(c.id),
    })),
    ...activeConnections.filter(c => !isCommandBlocked(c.id, 'list_users')).map(c => ({
      id: `users:${c.id}`,
      title: tShell('commandPalette.paletteActions.manageUsers.title', { name: c.name }),
      keywords: tShell('commandPalette.paletteActions.manageUsers.keywords'),
      run: () => handleOpenUsersTab(c.id),
    })),
    { id: 'check-updates', title: tShell('commandPalette.paletteActions.checkUpdates.title'), keywords: tShell('commandPalette.paletteActions.checkUpdates.keywords'), run: () => window.dispatchEvent(new Event(CHECK_UPDATE_EVENT)) },
    ...paletteDynamicItems,
  ];

  const handleExecuteQuery = async (
    tab: QueryTab,
    { collation, ...query }: { filter: string; sort: string; projection: string; limit: number; skip: number; collation?: Collation },
  ) => {
    // Update the tab's loading state
    // Back to Results for a run: the user asked for rows, so show them. The
    // grid remounts while loading, and the tab now outlives that remount, so
    // without this a run started from Explain would hide its own results
    // behind the plan (#325 review).
    setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, loading: true, error: null, resultsTab: 'results' } : t));

    try {
      const loaded = rowsRequested(tab.id);
      const resultStrs = await invoke<string[]>('execute_mql_query', {
        id: tab.connectionId,
        database: tab.db,
        collection: tab.collection,
        filter: query.filter,
        sort: query.sort,
        projection: query.projection,
        limit: query.limit,
        skip: query.skip,
        ...collationArg(collation),
      });

      const parsedResults = resultStrs.map(s => JSON.parse(s));
      setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, results: parsedResults, loading: false, lastQuery: query, lastAggregate: undefined, lastCollation: collation } : t));
      loaded();
      // `lastAggregate: null` (not omitted) explicitly clears any
      // previously-mirrored aggregate on the backend tab, matching the
      // local `lastAggregate: undefined` above.
      mirrorUpdateTabState(tab.id, activeConnections, { lastQuery: query, lastAggregate: null, lastCollation: collation ?? null });
      // History is best-effort: never surface an error after a successful run.
      recordHistory(connectionQueryKeyFor(tab.connectionId), tab.db, tab.collection, {
        queryType: 'find',
        filter: JSON.parse(query.filter || '{}'),
        sort: JSON.parse(query.sort || '{}'),
        projection: JSON.parse(query.projection || '{}'),
        limit: query.limit,
        skip: query.skip,
        collation,
      }).catch(() => {});
      // Pagination count: recount only when the filter, or how it compares
      // strings, changed since the last count. A pipeline run in between left
      // its own collation on the tab.
      const sameCollation = !tab.lastAggregate && JSON.stringify(collation) === JSON.stringify(tab.lastCollation);
      if (query.filter !== tab.lastQuery?.filter || !sameCollation || tab.totalCount === undefined) {
        setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, countLoading: true } : t));
        try {
          const total = await invoke<number>('count_documents', {
            id: tab.connectionId, database: tab.db, collection: tab.collection, filter: query.filter,
            ...collationArg(collation),
          });
          setTabs(prev => prev.map(t => t.id === tab.id
            ? { ...t, totalCount: total, estimated: isEmptyFilter(query.filter), countLoading: false }
            : t));
        } catch {
          setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, countLoading: false } : t));
        }
      }
    } catch (err: any) {
      setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, error: String(err), loading: false } : t));
    }
  };

  // Records what the pager asked for so the query builder can follow it. The
  // limit/skip are stored WITH the revision in one update: bumping a bare
  // counter first let the builder see the new revision beside the not-yet
  // updated lastQuery and sync to the old page size.
  const notePagerRequest = (tabId: string, limit: number, skip: number) => {
    setTabs((prev) =>
      prev.map((t) =>
        t.id === tabId
          ? { ...t, pagerRequest: { limit, skip, revision: (t.pagerRequest?.revision ?? 0) + 1 } }
          : t
      )
    );
  };

  const handlePageChange = (tab: QueryTab, newSkip: number) => {
    if (!tab.lastQuery) return;
    const skip = Math.max(0, newSkip);
    notePagerRequest(tab.id, tab.lastQuery.limit, skip);
    handleExecuteQuery(tab, { ...tab.lastQuery, skip, collation: tab.lastCollation });
  };

  const handlePageSizeChange = (tab: QueryTab, newLimit: number) => {
    if (!tab.lastQuery) return;
    notePagerRequest(tab.id, newLimit, 0);
    handleExecuteQuery(tab, { ...tab.lastQuery, limit: newLimit, skip: 0, collation: tab.lastCollation });
  };

  const handleExecuteAggregate = async (tab: QueryTab, pipeline: Record<string, unknown>[], collation?: Collation) => {
    // #188 security review Fix 1: a $out/$merge stage writes the pipeline's
    // output into a collection ($out replaces it, $merge upserts) — on a
    // confirm_destructive (production-safeguard) connection that needs the
    // same typed-name confirmation as drop_collection/delete_many. A
    // read_only connection is backend-blocked (`execute_aggregate_impl`'s
    // guard) regardless of what's sent here; the error surfaces inline via
    // the existing `tab.error` catch below, same as every other query error.
    const mode = activeConnections.find(c => c.id === tab.connectionId)?.mode ?? 'normal';
    let confirmed = false;
    if (mode === 'confirm_destructive') {
      const writeStage = detectAggregateWriteStage(pipeline);
      if (writeStage.hasWriteStage) {
        const ok = await confirmByTypedName(prompt, {
          title: t('documents:documentViewer.dialogs.runAggregate.title'),
          kind: 'collection',
          // Fall back to a "type CONFIRM" prompt when the $out/$merge
          // target couldn't be extracted cleanly (e.g. an unrecognized
          // shape) rather than silently under-matching a name. `expectedName`
          // is compared verbatim against what the user types (see
          // `confirmByTypedName`'s doc comment) — it must stay the raw
          // collection name/`'CONFIRM'`, never a translated string.
          expectedName: writeStage.target ?? 'CONFIRM',
          message: writeStage.target
            ? t('documents:documentViewer.dialogs.runAggregate.messageWithTarget', { target: writeStage.target })
            : t('documents:documentViewer.dialogs.runAggregate.messageUnknownTarget'),
        }, t);
        if (!ok) return;
        confirmed = true;
      }
    }

    // Back to Results for a run: the user asked for rows, so show them. The
    // grid remounts while loading, and the tab now outlives that remount, so
    // without this a run started from Explain would hide its own results
    // behind the plan (#325 review).
    setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, loading: true, error: null, resultsTab: 'results' } : t));

    try {
      const loaded = rowsRequested(tab.id);
      const resultStrs = await invoke<string[]>('execute_aggregate', {
        id: tab.connectionId,
        database: tab.db,
        collection: tab.collection,
        pipeline: JSON.stringify(pipeline),
        confirmed,
        ...collationArg(collation),
      });

      const parsedResults = resultStrs.map(s => JSON.parse(s));
      setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, results: parsedResults, loading: false, lastAggregate: pipeline, lastCollation: collation } : t));
      loaded();
      mirrorUpdateTabState(tab.id, activeConnections, { lastAggregate: pipeline, lastCollation: collation ?? null });
      recordHistory(connectionQueryKeyFor(tab.connectionId), tab.db, tab.collection, {
        queryType: 'aggregate',
        pipeline,
        collation,
      }).catch(() => {});
    } catch (err: any) {
      setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, error: String(err), loading: false } : t));
    }
  };

  // A stage preview in the aggregation builder: runs the pipeline and hands the
  // rows back, leaving the tab's results, history and last query alone. The
  // builder never previews a $out/$merge stage, and MongoDB refuses one that
  // is not last, so a preview cannot write.
  const handlePreviewAggregate = async (tab: QueryTab, pipeline: Record<string, unknown>[], collation?: Collation) => {
    const rows = await invoke<string[]>('execute_aggregate', {
      id: tab.connectionId,
      database: tab.db,
      collection: tab.collection,
      pipeline: JSON.stringify(pipeline),
      confirmed: false,
      ...collationArg(collation),
    });
    return rows.map(s => JSON.parse(s));
  };

  // Re-run a tab's last query — used to refresh the grid after a document write.
  const refreshTabResults = async (tab: QueryTab) => {
    // A pipeline that ends in $out or $merge writes: only the user's Run may do that.
    if (detectAggregateWriteStage(tab.lastAggregate).hasWriteStage) return;
    try {
      // An aggregate view refreshes by re-running its pipeline; otherwise re-run the find.
      if (tab.lastAggregate) {
        const loaded = rowsRequested(tab.id);
        const resultStrs = await invoke<string[]>('execute_aggregate', {
          id: tab.connectionId,
          database: tab.db,
          collection: tab.collection,
          pipeline: JSON.stringify(tab.lastAggregate),
          ...collationArg(tab.lastCollation),
        });
        const parsedResults = resultStrs.map(s => JSON.parse(s));
        setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, results: parsedResults } : t));
        loaded();
        return;
      }
      const query = tab.lastQuery || defaultQuery();
      const loaded = rowsRequested(tab.id);
      const resultStrs = await invoke<string[]>('execute_mql_query', {
        id: tab.connectionId,
        database: tab.db,
        collection: tab.collection,
        filter: query.filter,
        sort: query.sort,
        projection: query.projection,
        limit: query.limit,
        skip: query.skip,
        ...collationArg(tab.lastCollation),
      });
      const parsedResults = resultStrs.map(s => JSON.parse(s));
      setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, results: parsedResults } : t));
      loaded();
    } catch (err: any) {
      setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, error: String(err) } : t));
    }
  };

  // Foreign-event reconciliation (Phase 3 Task 4). Two independent
  // subscriptions, symmetric setup/cleanup on every mount (the
  // `resUsage`-poll `let active = true` pattern above) — NOT a persist-
  // across-remount ref guard: React 18 StrictMode's dev double-invoke runs
  // setup→cleanup→setup, and a ref guard set permanently `true` by the
  // FIRST setup makes the SECOND setup's early-return skip subscribing
  // entirely, leaving this component with zero listeners for the rest of
  // its life (a real bug caught in review — the ref-guard idiom is only
  // safe for effects that must run their body's side effect at most once
  // ever, like `restoredRef`'s single `workspace_get`; it actively breaks
  // effects, like this one, whose job is to stay subscribed for the
  // component's lifetime). `listen`'s subscribe call is itself async
  // (`Promise<UnlistenFn>`) — `cancelled` covers the case where cleanup
  // runs before that promise resolves (StrictMode's rapid setup/cleanup),
  // unlistening immediately once it does rather than leaking a listener
  // registered after this instance was already torn down. Both listener
  // callbacks are captured ONCE per mount and never refreshed on later
  // renders of that same mount, so — like `handleBuilderStateChange`
  // above — they must read live component state exclusively through refs
  // (`activeConnectionsRef`, `tabsRef`, `layoutRef`, `lastWorkspaceRef`) or
  // through a setter's functional-update form (`setTabs(prev => ...)`),
  // never through a state variable captured directly in the closure.
  useEffect(() => {
    let cancelled = false;
    const unlistenFns: Array<() => void> = [];
    // A rejected subscription leaves this window deaf to `event` for its whole
    // life — which is what a secondary window whose label no capability
    // covered looked like: it never heard a disconnect. Log it, never swallow.
    const own = (event: string, p: Promise<() => void>) => {
      p.then((unlisten) => {
        if (cancelled) unlisten();
        else unlistenFns.push(unlisten);
      }).catch((err) => {
        console.warn(`listening for ${event} failed`, err);
        logFrontendError(`listening for ${event} failed in window ${windowLabel()}: ${String(err)}`);
      });
    };

    own(
      'workspace-changed',
      subscribeWorkspaceChanged((payload: WorkspaceChangedPayload) => {
        // Drop a replayed/out-of-order event — revisions only ever
        // increase, so anything at or below what's already applied adds
        // nothing (and applying it would risk clobbering newer local state
        // with older backend state).
        if (payload.revision <= lastSeenRevisionRef.current) return;
        lastSeenRevisionRef.current = payload.revision;
        lastWorkspaceRef.current = payload.workspace;

        // Bystander semantics (CRITICAL fix, review round 1): the backend
        // guarantees `crossWindow: false` for an op iff it changed ONLY
        // the origin window's own tree (see workspace.rs's
        // `op_is_cross_window`). That means, for every non-crossWindow
        // event regardless of origin:
        //  - if origin IS this window: it's our own optimistic dispatch
        //    echoing back — already applied locally, nothing to do.
        //  - if origin is ANOTHER window: that op provably did not touch
        //    THIS window's tree, so this window's entry in `payload` is
        //    just whatever it already was — reconciling against it is a
        //    no-op AT BEST. At worst it's actively wrong: if this window
        //    has a local optimistic change in flight whose mirror hasn't
        //    landed yet, the payload's snapshot of "this window" predates
        //    that change, and hydrating from it would silently roll the
        //    local change back — with no way to recover, since the
        //    self-origin echo that will eventually confirm the mirror is
        //    exactly the kind of event this same branch would (correctly)
        //    ignore too.
        // Only cross-window ops (move_tab_to_window/detach_tab/
        // window_closed) can touch more than one window's tree, including
        // this one's, and are the only ones ever worth reconciling against
        // — regardless of origin, since none of them ever run through this
        // window's own layout reducer even when THIS window caused them
        // (there is no frontend action for them; Task 5 fires them
        // straight at `workspace_apply`).
        if (!payload.crossWindow) return;

        const connections = activeConnectionsRef.current;
        const winEntry = payload.workspace.windows.find((w) => w.id === windowLabel());
        if (!winEntry) {
          // Another window's op (a fold-on-close, a detach, a
          // move-to-window) removed THIS window from the document — there
          // is no tree left to reconcile against. Render empty and destroy
          // the real OS window (Phase 3 Task 5): `closeWorkspaceWindow()`'s
          // `WindowClosed` apply no-ops here (the backend already removed
          // this window from the store — that's WHY `winEntry` is missing),
          // but it still destroys the OS window, which is otherwise never
          // told to close in this "closed by someone else" path.
          // `windowClosingRef` guard: `setTabs([])` right below will also
          // flip `tabs.length` to 0, which would otherwise independently
          // re-trigger the tabs-empty effect's own `closeWorkspaceWindow()`
          // call for this same close (see that effect's comment).
          windowClosingRef.current = true;
          closeWorkspaceWindow();
          // Same reasoning as the leaving branch below: this window is going
          // away, so park anything still owed to a conversation before the
          // registries go with it.
          tabsRef.current.forEach((t) => parkPendingReply(t.id));
          setTabs([]);
          tabBuilderStateCache.current.clear();
          tabChatCache.current.clear();
          resetChatRequests();
          // Not every tab here is gone from the DOCUMENT. This branch also runs
          // when the last tab of a secondary window is moved elsewhere — that
          // move is why the window disappeared — and the destination is about
          // to attach to that tab's mongosh session. Disposing it would kill
          // the process and delete the state the other window is reaching for.
          const survivors = new Set(
            payload.workspace.windows
              .flatMap((w) => allPanes(w.splitTree).flatMap((p) => p.tabIds))
              .map((id) => toLiveSpaceId(id, connections))
          );
          tabsRef.current.forEach((t) => {
            if (survivors.has(t.id)) forgetShellSession(t.id);
            else void disposeShellSession(t.id);
          });
          dispatchLayout({ type: 'hydrate', layout: createInitialLayout([], null) });
          return;
        }

        // IMPORTANT fix (review round 1): unmirrored tabs (export/import) must
        // survive a hydrate. The snapshot normally places them itself, as
        // placeholders; one whose open_tab the backend has not applied yet is
        // missing from it and is grafted back below. Captured from
        // `layoutRef.current` (the last-committed local layout — refs stay fresh across this frozen listener,
        // renders keep it current) BEFORE hydrating, so each can be grafted
        // back into the pane it occupied.
        const unmirroredPlacements = tabsRef.current
          .filter((t) => unmirroredTabIdsRef.current.has(t.id))
          .map((t) => ({ tabId: t.id, paneId: paneOfTab(layoutRef.current.root, t.id)?.id }))
          .filter((p): p is { tabId: string; paneId: string } => !!p.paneId);

        // The backend stays in profile-space always (persistence.ts's
        // Global Constraint); translate every id in the incoming tree to
        // THIS window's live space wherever it already has that
        // connection, so a foreign tab whose profile is already connected
        // here renders live immediately instead of as a `profile:` banner.
        const foreignLayout: WorkspaceLayout = { root: winEntry.splitTree, focusedPaneId: winEntry.focusedPaneId };
        // A placeholder this window no longer has (its close is still on the
        // way to the backend) has no tab to show, so it is folded out here too.
        const placedModelIds = new Set(payload.workspace.tabs.map((t) => toLiveSpaceId(t.id, connections)));
        const hydratedLayout = mapLayoutTabIds(foreignLayout, (id) => toLiveSpaceId(id, connections));
        const liveLayout = allTabIds(hydratedLayout)
          .filter((id) => !placedModelIds.has(id) && !tabsRef.current.some((t) => t.id === id))
          .reduce((l, tabId) => workspaceReducer(l, { type: 'close_tab', tabId }), hydratedLayout);
        // `{mirror:false}`-equivalent: a raw hydrate, exactly like the
        // restore effect's own dispatch — never mirrored back to the
        // backend, which is where this tree just came from.
        dispatchLayout({ type: 'hydrate', layout: liveLayout });

        // Graft local unmirrored tabs back in: the pane they occupied
        // before, if it still exists in the just-hydrated tree (checked
        // against the plain `liveLayout` value, not React state — a
        // second `dispatchLayout` in this same synchronous callback is
        // applied by the reducer strictly AFTER the hydrate above, same as
        // any other same-tick multi-dispatch burst in this file), else the
        // window's newly-focused pane. Raw `open_tab` (not mirrored: the
        // tab's own open_tab is already on its way). Skipped for a tab the
        // snapshot already places, which this would only steal focus for.
        for (const { tabId, paneId } of unmirroredPlacements) {
          if (paneOfTab(liveLayout.root, tabId)) continue;
          const targetPaneId = findPane(liveLayout.root, paneId) ? paneId : liveLayout.focusedPaneId;
          dispatchLayout({ type: 'open_tab', tabId, paneId: targetPaneId });
        }

        const foreignProfileIds = allTabIds(foreignLayout);
        const foreignLiveIds = new Set(foreignProfileIds.map((id) => toLiveSpaceId(id, connections)));
        const localIds = new Set(tabsRef.current.map((t) => t.id));

        // Leaving: local tabs this window's foreign tree no longer
        // references (moved/detached elsewhere) — EXCLUDING unmirrored
        // tabs (IMPORTANT fix above: a snapshot taken before their open_tab
        // landed lacks them, and nothing but this window can close them).
        // `hydrate` above already replaced the whole tree (grafting unmirrored tabs back
        // in), so there's nothing left to fold in the layout for the
        // REST of this set — just drop their now-orphaned entries from
        // `tabs[]` and the builder cache. Never mirrored: this window
        // didn't cause the change, the window that DID already mirrored
        // it.
        const leaving = tabsRef.current.filter(
          (t) => !foreignLiveIds.has(t.id) && !unmirroredTabIdsRef.current.has(t.id)
        );
        if (leaving.length > 0) {
          const leavingIds = new Set(leaving.map((t) => t.id));
          // "Leaving" means gone from THIS window's tree — which includes a tab
          // that was merely moved or detached to another window. Those are still
          // in the document, and killing their mongosh child would either strand
          // the destination with a dead session id or lose the REPL state it is
          // supposed to carry across. Only dispose tabs that left the workspace
          // entirely.
          // Translated to live space, exactly like `foreignLiveIds` above: the
          // workspace stores profile-space ids, `leavingIds` holds live ones, so
          // an untranslated comparison would report every rebound tab as gone
          // from the document and kill the session the move was meant to carry.
          const stillInWorkspace = new Set(
            payload.workspace.windows
              .flatMap((w) => allPanes(w.splitTree).flatMap((p) => p.tabIds))
              .map((id) => toLiveSpaceId(id, connections))
          );
          leavingIds.forEach((id) => {
            retireUndoForTab(id);
            tabBuilderStateCache.current.delete(id);
            parkPendingReply(id);
            tabChatCache.current.delete(id);
            clearChatRequest(id);
            releaseChatsForTab(id);
            // Gone from the document: end the session. Merely moved to another
            // window: that window owns the child now, so it must keep running —
            // but this renderer's cached copy has to go, or moving the tab back
            // would seed it from a snapshot predating everything the other
            // window did, and a command still in flight here would mirror its
            // stale transcript over the newer one.
            // The tail is keyed globally by tab id and belongs to the tab, not
            // to this window. Stopping it on a move would either strand the
            // destination — which then starts from the current oplog position
            // and loses the buffered history — or, if it has already adopted
            // the stream, tear the adopted one out from under it and leave it
            // polling an id nothing is filling.
            if (stillInWorkspace.has(id)) forgetShellSession(id);
            else {
              void disposeShellSession(id);
              void stopChangeStream(id);
            }
            unmirroredTabIdsRef.current.delete(id);
          });
          setTabs((prev) => prev.filter((t) => !leavingIds.has(t.id)));
        }

        // Arriving: tabs newly referenced by this window's foreign tree.
        // Looked up in `payload.workspace.tabs` (the flat, profile-space
        // backend tab list) by the RAW (pre-translation) id, since that's
        // the space wire `TabModel`s are keyed in.
        const toRefresh: QueryTab[] = [];
        for (const profileId of foreignProfileIds) {
          const liveId = toLiveSpaceId(profileId, connections);
          if (localIds.has(liveId)) continue; // already open here
          const tabModel = payload.workspace.tabs.find((t) => t.id === profileId);
          if (!tabModel) continue; // defensive: tree referenced an unknown tab
          const { tab: arrivingTab, isLive } = materializeArrivingTab(tabModel, connections);
          setTabs((prev) => (prev.some((t) => t.id === arrivingTab.id) ? prev : [...prev, arrivingTab as QueryTab]));
          if (tabModel.builderState != null) {
            tabBuilderStateCache.current.set(arrivingTab.id, tabModel.builderState as BuilderState);
          }
          if (tabModel.profileId) {
            const label = tabModel.profileName || tabModel.profileId;
            setRestoredProfileNames((prev) =>
              prev.get(tabModel.profileId) === label ? prev : new Map(prev).set(tabModel.profileId, label)
            );
          }
          if (isLive && arrivingTab.type === 'collection') toRefresh.push(arrivingTab as QueryTab);
        }
        // Sequential — reuses `refreshTabResults`, the same revive path
        // `handleReconnectProfile` uses below, and for the same reason:
        // don't burst concurrent queries at a connection that may just
        // have finished dialing.
        (async () => {
          for (const tab of toRefresh) {
            await refreshTabResults(tab);
          }
        })();
      })
    );

    own(
      'connections-changed',
      subscribeConnectionsChanged((payload: ConnectionsChangedPayload) => {
        // Connection-id keyed, NOT profileId keyed (final fix wave,
        // agent-connection visibility): a profile can now legitimately have
        // TWO live rows locally — a human connection plus a `viaMcp` one
        // (see `addActiveConnection`'s doc comment) — so "is this profile
        // still live" is no longer the same question as "is this SPECIFIC
        // local connection still live". Keying removal off profileId alone
        // would mean the agent's row (or the human's) could never be torn
        // down by a broadcast as long as the OTHER row for the same profile
        // remained live.
        const liveConnectionIds = new Set(payload.connections.map((c) => c.id));

        // Additions: a profile now has a live id we didn't know about —
        // another window connected it. `applyConnectionsAdditions`
        // (`addActiveConnection`/`rebindProfileTabs`, same two calls
        // `handleQuickConnect`/`handleReconnectProfile` make after their
        // own `connect_db`) also marks every entry's OWN id here as SEEN
        // (`seenConnectionIdsRef` — Fix 3, connection-id-keyed per the
        // closing review; read by the removal loop below); the
        // payload carries no `uri` by design (Task 3 — connection strings
        // never ride an event), so any UI reading `activeConnections[].uri`
        // (the status bar's username display) degrades to '' for a
        // connection registered this way rather than crash.
        applyConnectionsAdditions(payload.connections);
        noteServerConnections(payload.connections);

        // Phase 3 Task 6 (LEDGER MANDATE) considered — and deliberately does
        // NOT implement — a self-healing cleanup for "stale" backend
        // `connection_meta` entries: an id present in `payload.connections`
        // that is NOT this window's local id for that profile, while THIS
        // window already has a DIFFERENT, live id for the same profileId
        // (`localByProfile.has(entry.profileId) && localByProfile.get(entry.profileId)!.id !== entry.id`).
        // The backend never prunes `connection_meta` on anything but an
        // explicit `disconnect_db` (see `set_connection_meta_impl`/
        // `connection_list_impl`), so a truly-orphaned id (this window's own
        // past reconnect that never disconnected its predecessor) really
        // would sit there forever without one.
        //
        // The blocker: that same shape is indistinguishable from a genuine
        // race where ANOTHER window is fresh-connecting the same profile
        // concurrently. `handleReconnectProfile`'s fresh-connect branch runs
        // whenever a window's OWN `activeConnections` lacks the profile —
        // nothing stops two windows from independently reconnecting the same
        // profile before either's `connections-changed` broadcast reaches
        // the other (the addition loop above only reconciles a profile ONCE
        // a window has learned about it; until then, both windows call
        // `connect_db` and mint their own id). If that race lands here, BOTH
        // windows would see "an id for my profile that isn't mine" and BOTH
        // would call `disconnect_db` on what is, from the other window's
        // point of view, its own live connection — tearing down a
        // still-in-use connection instead of an orphan. There is no signal
        // in the payload (no origin/window id) to tell the two cases apart.
        // Per the task's own safety rule — "a lingering meta entry is
        // cosmetic; killing a live connection is not" — this cleanup is
        // skipped entirely. The cost is a harmless extra row in another
        // window's `connections-changed` payload for an id nothing
        // references anymore, invisible in the UI (no local `activeConnections`
        // entry ever points at it) until that window reconnects/restarts.

        // Removals: a profile we thought was live is gone from the
        // broadcast — another window disconnected it. Mirrors Sidebar's
        // `onDisconnect` teardown (activeConnections + tabs[] + layout)
        // MINUS the two things that window already did: calling
        // `disconnect_db` itself, and mirroring the `close_many` (mirroring
        // it again here would double-apply the same close backend-side —
        // see the who-mirrors-what note in the task report).
        //
        // Final whole-branch review, Fix 3: gated on `seenConnectionIdsRef`
        // — absence from THIS broadcast alone is not enough to tear down. A
        // connection THIS window just opened can legitimately be missing
        // from an UNRELATED broadcast that races ahead of its own
        // `set_connection_meta` landing backend-side (e.g. some other
        // window connecting/disconnecting something else — OR, per the
        // closing review, an agent/second window connecting a DIFFERENT
        // connection for the SAME profile — in between); that shape is
        // indistinguishable from a real removal by `liveConnectionIds`
        // alone. Only tear down a connection whose own id was previously
        // SEEN live in some earlier broadcast (or the boot `connection_list`
        // seed) and is NOW absent — see `seenConnectionIdsRef`'s own doc
        // comment. A local connection whose id was NEVER seen is instead
        // self-healed by re-announcing it via `setConnectionMeta`, so the
        // backend's `connection_meta` map (and hence the next broadcast)
        // catches up instead of this window silently killing its own live
        // tabs. Keyed by connection id, NOT profileId (the pre-closing-review
        // shape): a profileId-keyed gate would have this exact local
        // connection's OWN profile marked "seen" by the unrelated broadcast
        // row that raced it, and tear it down anyway — the residual bug this
        // fix closes.
        for (const local of activeConnectionsRef.current) {
          if (liveConnectionIds.has(local.id)) continue;
          if (!seenConnectionIdsRef.current.has(local.id)) {
            setConnectionMeta(local.id, local.profileId, local.name, local.mode ?? 'normal');
            continue;
          }
          setActiveConnections((prev) => prev.filter((c) => c.id !== local.id));
          const removed = tabsRef.current.filter((t) => t.connectionId === local.id).map((t) => t.id);
          if (removed.length === 0) continue;
          const removedIds = new Set(removed);
          // The window that disconnected closed its own tabs only, and nobody
          // else knows this window's placeholders exist (#370).
          const placeholders = removed.filter((id) => unmirroredTabIdsRef.current.has(id));
          if (placeholders.length > 0) {
            const connections = activeConnectionsRef.current;
            applyTabOp(
              placeholders.map((id) => toProfileSpaceId(id, connections)),
              actionToOp({ type: 'close_many', tabIds: placeholders }, undefined, connections)
            );
          }
          removedIds.forEach((id) => {
            tabBuilderStateCache.current.delete(id);
            tabChatCache.current.delete(id);
            clearChatRequest(id);
            // These tabs are going away with their connection. Panels do not
            // release their conversation on unmount, so without this the chats
            // stay claimed by tabs that no longer exist and read as open
            // elsewhere until the window closes.
            releaseChatsForTab(id);
            void stopChangeStream(id);
            void disposeShellSession(id);
            unmirroredTabIdsRef.current.delete(id);
          });
          setTabs((prev) => prev.filter((t) => !removedIds.has(t.id)));
          dispatchLayout({ type: 'close_many', tabIds: removed });
        }
      })
    );

    return () => {
      cancelled = true;
      unlistenFns.forEach((unlisten) => unlisten());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Reconnect flow for a ReconnectBanner (Phase 2 Task 6). One click revives
  // EVERY restored tab for this profile — not just the tab whose banner was
  // clicked — since they share the same `profile:<profileId>` prefix and the
  // same underlying connection.
  const handleReconnectProfile = async (profileId: string, profileName: string) => {
    // Synchronous check-and-set on a ref, not `reconnectState` (React state
    // reads/writes are render-batched — two banners for the same profile, or
    // a fast double-click, can both observe `busy: false` before either's
    // `setReconnectState` commits). This is the actual guard; `reconnectState`
    // stays purely for the UI's busy/error display.
    if (reconnectBusyRef.current.has(profileId)) return;
    reconnectBusyRef.current.add(profileId);
    patchReconnectState(profileId, { busy: true, error: null });
    try {
      // Already connected — via quick-connect or the ConnectionManager,
      // whose banners now clear themselves on a normal connect (Fix 1
      // above), but a banner click racing that rebind, or a session from
      // before this fix, can still land here with a live connection already
      // in `activeConnections`. Reuse it instead of minting a duplicate:
      // `addActiveConnection` dedupes by profileId, so a second `connect_db`
      // here would produce an id that never lands in `activeConnections` —
      // every tab rebound to it would be unreachable, and no profile lookup
      // (`load_connection_profiles`) is needed to reuse it either.
      const existing = activeConnections.find((c) => c.profileId === profileId);
      let newId: string;
      const server = parseServerProfileId(profileId);
      if (existing) {
        newId = existing.id;
      } else if (server) {
        // Opened in the mode the accounts file holds for it, as the connect
        // itself reads it.
        const connected = await connectToServer(server.accountId, server.remoteId);
        const mode = connected.mode;
        newId = connected.id;
        addActiveConnection(newId, profileName, '', profileId, undefined, undefined, mode);
        setConnectionMeta(newId, profileId, profileName, mode);
      } else {
        const profiles = await invoke<ConnectionProfile[]>('load_connection_profiles');
        const profile = profiles.find((p) => p.id === profileId);
        if (!profile) {
          patchReconnectState(profileId, { busy: false, error: t('shell:reconnectBanner.profileMissing') });
          return;
        }

        const uri = await askMissingPassword(profile);
        if (uri === null) {
          patchReconnectState(profileId, { busy: false });
          return;
        }
        newId = await invoke<string>('connect_db', { uri, ssh: profile.ssh ?? null, oidc: profile.oidc ?? null, profileId: profile.id, savedUri: profile.uri });
        addActiveConnection(newId, profileName, profile.uri, profile.id, profile.color_tag ?? undefined, undefined, profile.connection_mode ?? 'normal');
        // Announce this fresh id to every other window (Phase 3 Task 6) —
        // see `setConnectionMeta`'s doc comment. Deliberately NOT called on
        // the `existing` (reuse) branch above: that id's meta was already
        // set the first time it connected.
        setConnectionMeta(newId, profile.id, profileName, profile.connection_mode ?? 'normal');
      }

      // Captured before any state updates below — `tabs`/`layout` in this
      // closure still reflect the profile: id space this reconnect started
      // from, which is exactly what `rebindProfileTabs`/oldTabsSnapshot need.
      const oldTabsSnapshot = tabs;
      const activeOldIds = new Set(
        allPanes(layout.root)
          .map((p) => p.activeTabId)
          .filter((id): id is string => !!id)
      );

      const { idMap } = rebindProfileTabs(profileId, newId);

      patchReconnectState(profileId, { busy: false, error: null });

      // Eagerly reload every revived collection tab's last query/aggregate so
      // the grid isn't left empty post-reconnect (index/shell/etc. tabs have
      // no query to re-run). Sequential, not Promise.all — a burst of
      // concurrent queries against a connection that just finished dialing is
      // unfriendly; whichever tab was visible (its pane's active tab) before
      // the reconnect goes first, since that's what the user is looking at.
      const revived = oldTabsSnapshot
        .filter((t) => idMap.has(t.id) && t.type === 'collection')
        .map((t) => ({ oldId: t.id, tab: { ...t, id: idMap.get(t.id)!, connectionId: newId } }));
      revived.sort((a, b) => Number(activeOldIds.has(b.oldId)) - Number(activeOldIds.has(a.oldId)));
      for (const { tab } of revived) {
        await refreshTabResults(tab);
      }
    } catch (err: any) {
      patchReconnectState(profileId, { busy: false, error: describeConnectError(err, t) });
    } finally {
      reconnectBusyRef.current.delete(profileId);
    }
  };

  // When a tracked import OR generate task (started from the Import tab, or
  // #91's Generate tab) is observed completed by the task poll, refresh the
  // matching open collection tab so newly-written documents show up without
  // a manual re-run.
  useEffect(() => {
    const pending = pendingImportRefreshRef.current;
    if (pending.size === 0) return;
    for (const task of exportTasks) {
      if ((task.kind !== 'import' && task.kind !== 'generate') || task.status !== 'completed') continue;
      const info = pending.get(task.id);
      if (!info) continue;
      pending.delete(task.id);
      const matches = collectionTabsMatching(tabs, {
        connectionId: info.connectionId,
        db: info.db,
        collection: info.collection,
      });
      for (const match of matches) refreshTabResults(match);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [exportTasks]);

  // The target of each sync still running. It counts as a write to all of the
  // collection, as an Update Many does, from before it is sent until the open
  // tabs are refreshed after it. One missing from the task list has ended too:
  // finished tasks can be cleared.
  const syncTargetsRef = useRef(new Map<string, Pick<QueryTab, 'connectionId' | 'db' | 'collection'>>());
  const trackSync: React.ComponentProps<typeof CompareView>['trackSync'] = async (target, start) => {
    const written = bulkKey(target);
    undoTokensRef.current.retire();
    beginWrite(written);
    try {
      await undoWriteRef.current;
      const task = await start();
      insertExportTasks([task]);
      syncTargetsRef.current.set(task.id, target);
      return task;
    } catch (e) {
      endWrite(written);
      throw e;
    }
  };
  useEffect(() => {
    for (const [taskId, target] of syncTargetsRef.current) {
      if (exportTasks.find((task) => task.id === taskId)?.status === 'running') continue;
      syncTargetsRef.current.delete(taskId);
      const written = bulkKey(target);
      writeLanded(written);
      void Promise.allSettled(collectionTabsMatching(tabsRef.current, target).map((tab) => refreshTabResults(tab))).then(() => endWrite(written));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [exportTasks]);

  // Only the active tab's edit is rendered, so opening one no longer replaces
  // another tab's work — each tab keeps its own until it is saved or closed.
  // Replacing the whole object is what starts a new edit, so nothing has to
  // remember to clear the last one's error or pending save.
  // Mirrored to the backend as it changes, because a tab moved to another
  // window is rebuilt there from the backend's copy — an edit that never
  // reached it is an edit the move discards (#326 review). `updateTabState`
  // debounces, so a keystroke is not a round trip. `carriedDocumentEdit`
  // decides what travels; `null` on close, since an absent key means
  // "untouched" and would leave a finished draft on the model.
  const openDocumentEdit = (
    tab: QueryTab,
    edit: Omit<DocumentEdit, 'id' | 'draft' | 'error' | 'saving'>
  ) => {
    // Frozen tabs take no new edit either. The dialog being non-modal is what
    // makes this reachable — drag it aside and Insert again — and a replacement
    // started now is mirrored after the move may already have taken its
    // snapshot, so it goes nowhere and dies with the source tab (#326 review).
    if (movingTabIds.has(tab.id)) return;
    const opened: DocumentEdit = {
      ...edit,
      id: newEditId(),
      draft: edit.initialJson,
      error: null,
      saving: false,
    };
    writesAtOpenRef.current.set(
      opened.id,
      writtenSince(tab, edit.targetDoc, rowsLoadedAtRef.current.get(tab.id)) ? null : writeSeqRef.current
    );
    setTabs(prev => prev.map(t => (t.id === tab.id ? { ...t, documentEdit: opened } : t)));
  };
  /** Ends whatever edit this tab has open — the user's own Cancel, where what
   *  is on screen is exactly what they meant to close. A save that finished
   *  uses `closeEditById` instead, since by then the edit may have moved on. */
  const closeDocumentEdit = (tabId: string) =>
    setTabs(prev => prev.map(t => (t.id === tabId ? { ...t, documentEdit: undefined } : t)));
  /** Updates one edit, found by its own id — wherever its tab has got to.
   *
   *  Matching on the tab was not enough twice over. The dialog is non-modal, so
   *  the user can drag it aside and start another edit on the same tab while
   *  the first save is in flight — and those controls include renaming the
   *  collection, which preserves the edit but replaces the tab id. A completion
   *  that named a tab therefore either landed on the wrong edit or on nothing
   *  at all, leaving the renamed tab's dialog disabled for good with its
   *  failure never shown (#326 review).
   *
   *  The edit's id survives both, so completions use it alone: they find the
   *  edit that asked, or nothing, and never something else. */
  const patchDocumentEdit = (editId: string, patch: Partial<DocumentEdit>) =>
    setTabs(prev =>
      prev.map(t =>
        t.documentEdit?.id === editId ? { ...t, documentEdit: { ...t.documentEdit, ...patch } } : t
      )
    );
  /** The tab currently holding this edit, read live so a rename during a
   *  request is followed rather than missed. */
  const tabHoldingEdit = (editId: string): QueryTab | undefined =>
    tabsRef.current.find(t => t.documentEdit?.id === editId);
  /** Ends the edit with this id, wherever it is. Used by a save that finished;
   *  the user's own Cancel closes what is on screen instead. */
  const closeEditById = (editId: string) =>
    setTabs(prev =>
      prev.map(t => (t.documentEdit?.id === editId ? { ...t, documentEdit: undefined } : t))
    );
  const setDocumentDraft = (tabId: string, draft: string) => {
    // Frozen: this tab is on its way to another window, and anything accepted
    // here would be mirrored under an id the destination no longer reconciles.
    // The dialog is read-only meanwhile; this is the same answer for anything
    // that reaches the handler another way.
    if (movingTabIds.has(tabId)) return;
    const edit = tabs.find(t => t.id === tabId)?.documentEdit;
    if (!edit) return;
    patchDocumentEdit(edit.id, { draft });
  };

  // The freeze ends when reconciliation takes the tab, which is the event it
  // was waiting for. The timer in  only matters if that
  // never comes.
  useEffect(() => {
    setMovingTabIds(prev => {
      if (prev.size === 0) return prev;
      const stillHere = [...prev].filter(id => tabs.some(t => t.id === id));
      return stillHere.length === prev.size ? prev : new Set(stillHere);
    });
  }, [tabs]);

  // The backend's copy of each tab's edit, kept level with state from one place
  // rather than announced by whoever changed it.
  //
  // Every handler above tried to predict its own mirror, and predicting is what
  // went wrong: a `setTabs` updater runs when React chooses, so `closeDocumentEdit`
  // decided whether to send the clear before knowing whether it had closed
  // anything — and a close that sent nothing left an earlier debounced draft
  // standing on the backend, ready for the next move to revive an edit the user
  // had already finished with (#326 review). Reading committed state instead
  // cannot be wrong about what happened, because it runs after it happened.
  //
  // The comparison is against what was last sent, so a re-render that leaves an
  // edit untouched sends nothing, and a keystroke sends once. `updateTabState`
  // debounces the rest.
  const mirroredEditsRef = useRef<Map<string, string>>(new Map());
  useEffect(() => {
    const open = new Set<string>();
    for (const tab of tabs) {
      if (!tab.documentEdit) continue;
      open.add(tab.id);
      const carried = JSON.stringify(carriedDocumentEdit(tab.documentEdit));
      if (mirroredEditsRef.current.get(tab.id) === carried) continue;
      mirroredEditsRef.current.set(tab.id, carried);
      mirrorUpdateTabState(tab.id, activeConnectionsRef.current, {
        documentEdit: JSON.parse(carried),
      });
    }
    for (const tabId of [...mirroredEditsRef.current.keys()]) {
      if (open.has(tabId)) continue;
      mirroredEditsRef.current.delete(tabId);
      // Only a tab still open HERE gets the clear. A tab that has left this
      // window's `tabs` needs none either way, and sending one is wrong: if it
      // was closed, the backend dropped the whole model with it, and if it
      // merely moved, the model is alive in another window and this would race
      // the destination's own write to erase a draft that is still open
      // (#326 review). Absence says the tab left, never that the edit ended.
      if (!tabs.some(t => t.id === tabId)) continue;
      // Explicitly null, not absent: absent means "untouched" and would leave a
      // finished draft on the model for the next move to carry.
      mirrorUpdateTabState(tabId, activeConnectionsRef.current, { documentEdit: null });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabs]);

  const handleInsertDocument = (tab: QueryTab) => {
    openDocumentEdit(tab, { mode: 'insert', initialJson: "{\n  \n}", targetDoc: null });
  };

  const handleExportForTab = async (
    targetTab: QueryTab | null,
    format: ExportFormat,
    scope: 'current' | 'full' | 'filtered' = 'current',
    options: ExportOptions = DEFAULT_EXPORT_OPTIONS,
    query?: FilteredExportQuery
  ) => {
    if (!targetTab || (targetTab.type !== 'collection' && targetTab.type !== 'export')) return;
    const docs = targetTab.type === 'collection' ? targetTab.results || [] : [];
    if (scope === 'current' && docs.length === 0) return;
    if (scope === 'filtered' && !query) {
      toast(t('toast.noQueryToExport'), 'error');
      return;
    }
    try {
      const suffix = scope === 'full' ? '.full' : scope === 'filtered' ? '.filtered' : '';
      // NDJSON conventionally uses the .jsonl extension; the rest match the format.
      const ext = format === 'ndjson' ? 'jsonl' : format;
      const path = await save({
        defaultPath: `${targetTab.collection}${suffix}.${ext}`,
        filters: [{ name: format.toUpperCase(), extensions: [ext] }],
      });
      if (!path) return; // cancelled
      if (scope === 'full') {
        const task = await invoke<ExportTaskInfo>('start_collection_export', {
          id: targetTab.connectionId,
          database: targetTab.db,
          collection: targetTab.collection,
          format,
          path,
          options,
        });
        insertExportTasks([task]);
        handleOpenTasksTab();
        await loadExportTasks();
        return;
      }
      if (scope === 'filtered' && query) {
        const isAgg = query.kind === 'aggregate';
        const task = await invoke<ExportTaskInfo>('start_filtered_export', {
          id: targetTab.connectionId,
          database: targetTab.db,
          collection: targetTab.collection,
          format,
          path,
          filter: isAgg ? '{}' : query.filter || '{}',
          sort: isAgg ? '{}' : query.sort || '{}',
          projection: isAgg ? '{}' : query.projection || '{}',
          pipeline: isAgg ? query.pipeline : '',
          skip: !isAgg && query.skip > 0 ? query.skip : null,
          limit: !isAgg && query.limit > 0 ? query.limit : null,
          options: { ...options, ...collationArg(query.collation) },
        });
        insertExportTasks([task]);
        handleOpenTasksTab();
        await loadExportTasks();
        return;
      }

      // Current-results export: the backend's single formatter handles every
      // format (including bson/xlsx binary output) so the frontend just forwards
      // the in-memory docs and lets it write the file.
      await invoke('format_current_docs', { docs, format, options, path });
      toast(t('toast.exportedDocuments', { count: docs.length, path }), 'success');
    } catch (err: any) {
      toast(t('toast.exportFailed', { detail: err?.message || err }), 'error');
    }
  };

  // All three take the rendered export `tab` (not activeTab / focused-pane state) so
  // that every per-pane ExportView instance acts on its own pane's collection, even
  // when a different pane is focused (see renderTabContent's export branch).
  const handleCopyCurrentExport = async (
    tab: QueryTab,
    format: 'json' | 'ndjson' | 'csv',
    options: ExportOptions
  ) => {
    const sourceTab = deriveExportSourceTab(tab);
    if (!sourceTab?.results?.length) return;
    try {
      const text = await invoke<string | null>('format_current_docs', {
        docs: sourceTab.results,
        format,
        options,
        path: null,
      });
      if (text) await navigator.clipboard.writeText(text);
      toast(t('toast.copiedDocumentsAs', { count: sourceTab.results.length, format: format.toUpperCase() }), 'success');
    } catch (err: any) {
      toast(t('toast.copyFailed', { detail: err?.message || err }), 'error');
    }
  };

  const handleScanExportFields = (tab: QueryTab, query?: FilteredExportQuery) =>
    invoke<string[]>('sample_export_fields', {
      id: tab.connectionId,
      database: tab.db,
      collection: tab.collection,
      filter: query?.kind === 'find' ? query.filter : '{}',
      pipeline: query?.kind === 'aggregate' ? query.pipeline : '',
      ...collationArg(query?.collation),
    });

  const handlePreviewExport = async (
    tab: QueryTab,
    format: ExportFormat,
    scope: 'current' | 'full' | 'filtered',
    options: ExportOptions,
    query?: FilteredExportQuery
  ): Promise<string> => {
    if (scope === 'current') {
      const sourceTab = deriveExportSourceTab(tab);
      const docs = (sourceTab?.results ?? []).slice(0, 5);
      return (
        (await invoke<string | null>('format_current_docs', { docs, format, options, path: null })) ?? ''
      );
    }
    return invoke<string>('preview_export', {
      id: tab.connectionId,
      database: tab.db,
      collection: tab.collection,
      format,
      filter: query?.kind === 'find' ? query.filter : '{}',
      sort: query?.kind === 'find' ? query.sort : '{}',
      projection: query?.kind === 'find' ? query.projection : '{}',
      pipeline: query?.kind === 'aggregate' ? query.pipeline : '',
      options: { ...options, ...collationArg(query?.collation) },
    });
  };

  // Top-level field names from a tab's loaded documents, for the export query editors'
  // autocomplete (the export tab itself has no results, so derive from the source tab).
  const fieldsFromResults = (results?: any[]): string[] => {
    if (!results || results.length === 0) return ['_id'];
    const keys = new Set<string>();
    results.forEach((doc) => {
      if (doc && typeof doc === 'object') Object.keys(doc).forEach((k) => keys.add(k));
    });
    keys.add('_id');
    return Array.from(keys).sort((a, b) => {
      if (a === '_id') return -1;
      if (b === '_id') return 1;
      return a.localeCompare(b);
    });
  };

  // Seed the Export view's editable Filtered card from the source tab's last run.
  const buildFilteredExportSeed = (tab: QueryTab | null): FilteredExportSeed => {
    if (tab?.lastAggregate) {
      return { kind: 'aggregate', pipeline: JSON.stringify(tab.lastAggregate, null, 2), collation: tab.lastCollation };
    }
    return {
      kind: 'find',
      filter: tab?.lastQuery?.filter || '{}',
      sort: tab?.lastQuery?.sort || '{}',
      projection: tab?.lastQuery?.projection || '{}',
      collation: tab?.lastCollation,
      matchCount: typeof tab?.totalCount === 'number' ? tab.totalCount : null,
    };
  };

  const handleImport = (tab: QueryTab) => {
    if (tab.type !== 'collection') return;
    handleOpenImportTab(tab);
  };

  const handleEditDocument = (tab: QueryTab, doc: Record<string, any>) => {
    openDocumentEdit(tab, { mode: 'edit', initialJson: docToShell(doc), targetDoc: doc });
  };

  // Duplicate: open the insert modal pre-filled with the document minus its _id.
  const handleDuplicateDocument = (tab: QueryTab, doc: Record<string, any>) => {
    const { _id, ...rest } = doc;
    openDocumentEdit(tab, { mode: 'insert', initialJson: docToShell(rest), targetDoc: null });
  };

  const handleDeleteDocument = async (tab: QueryTab, doc: Record<string, any>) => {
    if (doc._id === undefined) {
      toast(t('toast.cannotDeleteNoId'), 'error');
      return;
    }
    if (
      !(await confirm({
        title: t('documents:dataGrid.actions.deleteDocument'),
        message: t('documents:dataGrid.dialogs.deleteDocument.body'),
        confirmLabel: t('documents:dataGrid.dialogs.deleteDocument.confirmLabel'),
        destructive: true,
      }))
    )
      return;
    try {
      const { count: deleted, before } = await invoke<DocumentWrite>('delete_document', { // as in writeDocumentUpdate
        id: tab.connectionId,
        database: tab.db,
        collection: tab.collection,
        filter: JSON.stringify({ _id: doc._id }),
      });
      if (deleted > 0 && before !== null) {
        await recordWriteHistory(historyKeyFor(tab.connectionId), tab.db, tab.collection, {
          op: 'delete',
          id: JSON.stringify(doc._id),
          doc: before,
        });
      }
      // A document inserted since with the same _id and the saved values would
      // match that document's Undo: deleting it retires the Undo.
      if (undoDocsRef.current.get(latestUndoRef.current) === docKey(tab, doc)) undoTokensRef.current.retire();
      await refreshTabResults(tab);
      toast(t('toast.documentDeletedFrom', { collection: tab.collection }), 'success', { title: t('toast.deletedTitle') });
    } catch (err: any) {
      toast(t('toast.failedToDeleteDocument', { detail: err }), 'error');
    }
  };

  /** The key a collection's History is kept under: none for the sample
   *  connection, which drops every write while reporting some done. */
  const historyKeyFor = (connectionId: string): string => {
    const uri = activeConnections.find((c) => c.id === connectionId)?.uri ?? '';
    return connectionId.startsWith('mock') || uri.startsWith('mongodb://mock') ? '' : connectionQueryKeyFor(connectionId);
  };

  // A collection's History, opened from its sidebar menu.
  const [historyTarget, setHistoryTarget] = useState<HistoryTarget | null>(null);
  const handleOpenHistory = (connectionId: string, db: string, collection: string) =>
    setHistoryTarget({ connectionId, db, collection, connectionName: historyKeyFor(connectionId) });

  /** History's Restore: confirmed, then written as an Undo is (see
   *  undoEditAction), guarded by `plan` against the document the diff showed. */
  const restoreFromHistory = async (ns: HistoryTarget, entry: WriteHistoryEntry, plan: RestorePlan) => {
    if (plan.kind !== 'insert' && plan.kind !== 'update') return;
    const confirmed = await confirm({
      title: t('documents:history.confirm.title'),
      message: t('documents:history.confirm.body', { id: docToShell(JSON.parse(entry.id)), collection: ns.collection }),
      confirmLabel: t('documents:history.restore'),
    });
    if (!confirmed) return;
    // An Undo offered before this would write its values over the restored ones.
    undoTokensRef.current.retire();
    // Registered like a save, through the refresh, so the namespace is not
    // renamed or dropped while the write is out.
    const editId = `restore:${crypto.randomUUID()}`;
    setPendingSaves(prev => [...prev, { editId, tabId: '', connectionId: ns.connectionId, db: ns.db, collection: ns.collection }]);
    // As docKey names this document.
    const written = `${ns.connectionId}\u0000${ns.db}\u0000${ns.collection}\u0000${entry.id}`;
    beginWrite(written);
    try {
      await undoWriteRef.current;
      let modified = 1;
      if (plan.kind === 'insert') {
        await invoke('insert_document', { id: ns.connectionId, database: ns.db, collection: ns.collection, document: plan.document })
          .finally(() => writeLanded(written));
        // A re-insert has no document from before it.
        await recordWriteHistory(ns.connectionName, ns.db, ns.collection, { op: 'restore', id: entry.id, doc: null });
      } else {
        // The _id as the entry names it, as the grid does: the read document
        // has it in canonical form ({"$numberInt": "7"}), which would track and
        // record this write under another name.
        modified = await writeDocumentUpdate(ns, { _id: JSON.parse(entry.id) }, plan.edited, plan.condition, 'restore', plan.original)
          .finally(() => writeLanded(written));
      }
      for (const tab of collectionTabsMatching(tabsRef.current, ns)) await refreshTabResults(tab);
      if (modified === 0) toast(t('toast.restoreChanged'), 'info');
      else toast(t('toast.restoredIn', { collection: ns.collection }), 'success', { title: t('toast.restoredTitle') });
    } catch (err: any) {
      toast(t('toast.restoreFailed', { detail: err?.message || err }), 'error');
    } finally {
      endWrite(written);
      setPendingSaves(prev => prev.filter(p => p.editId !== editId));
    }
  };

  // M7: bulk operations on a collection tab's current query filter.
  const bulkFilter = (tab: QueryTab) => tab.lastQuery?.filter?.trim() || '{}';
  // ponytail: after a pipeline ran, the earlier find's collation is gone, so a
  // bulk write there compares exactly. Its confirmation counts and says the
  // same; keep one collation per query if that turns out to surprise.
  const bulkCollation = (tab: QueryTab) => (tab.lastAggregate ? undefined : tab.lastCollation);
  const isEmptyFilterStr = (f: string) => {
    try { return Object.keys(JSON.parse(f)).length === 0; } catch { return false; }
  };
  const describeFilter = (filter: string, collation?: Collation) =>
    collation && !isEmptyFilterStr(filter)
      ? t('documents:collation.filterWith', { filter, summary: collationSummary(collation) })
      : filter;
  // Each action gets its own complete-sentence catalog key
  // (documents:dataGrid.dialogs.<action>.body), interpolated with count/filter,
  // rather than splicing an English verb phrase (e.g. 'Delete', 'Apply this
  // update to') into a shared template: German verb placement differs from
  // English, so a fragment-concatenation approach can't produce correct
  // German no matter how the fragments are translated. The "affects ALL"
  // warning is a separate, independent sentence appended after a blank line
  // (not glued mid-sentence), so it's safe to keep as its own shared key.
  const bulkConfirmMessage = (action: 'delete' | 'update', count: number, rawFilter: string, collation?: Collation) => {
    const filter = describeFilter(rawFilter, collation);
    const base = action === 'delete'
      ? t('documents:dataGrid.dialogs.deleteMany.body', { count, filter })
      : t('documents:dataGrid.dialogs.updateMany.body', { count, filter });
    return isEmptyFilterStr(rawFilter)
      ? `${base}${t('documents:dataGrid.dialogs.bulkAllWarning', { count })}`
      : base;
  };

  const handleDeleteMany = async (tab: QueryTab) => {
    if (tab.type !== 'collection') return;
    const filter = bulkFilter(tab);
    const collation = bulkCollation(tab);
    // #188 Task 3: on a confirm_destructive connection, delete_many requires
    // a typed-name match before `confirmed: true` is sent — see
    // `confirmByTypedName`'s doc comment. Read from `activeConnections`
    // (populated at connect time — see `addActiveConnection`'s doc comment);
    // defaults to 'normal' both when the connection carries no mode (a
    // normal/sample connection) and pre-Task-5 for any connection this
    // window learned about via `connections-changed` rather than connecting
    // itself.
    const mode = activeConnections.find((c) => c.id === tab.connectionId)?.mode ?? 'normal';
    try {
      const count = await invoke<number>('count_documents', {
        id: tab.connectionId,
        database: tab.db,
        collection: tab.collection,
        filter,
        ...collationArg(collation),
      });
      let confirmed = false;
      if (mode === 'confirm_destructive') {
        const ok = await confirmByTypedName(prompt, {
          title: t('documents:dataGrid.dialogs.deleteMany.title'),
          kind: 'collection',
          // Raw collection name — compared verbatim against the user's
          // typed input by confirmByTypedName, never a translated string.
          expectedName: tab.collection,
          message: `${bulkConfirmMessage('delete', count, filter, collation)}${t('documents:dataGrid.dialogs.typeCollectionNameSuffix')}`,
        }, t);
        if (!ok) return;
        confirmed = true;
      } else if (
        !(await confirm({
          title: t('documents:dataGrid.dialogs.deleteMany.title'),
          message: bulkConfirmMessage('delete', count, filter, collation),
          confirmLabel: t('documents:dataGrid.dialogs.deleteMany.confirmLabel'),
          destructive: true,
        }))
      ) {
        return;
      }
      const deleted = await invoke<number>('delete_many', {
        id: tab.connectionId,
        database: tab.db,
        collection: tab.collection,
        filter,
        confirmed,
        ...collationArg(collation),
      });
      // Listed without its documents: there could be any number of them.
      await recordWriteHistory(historyKeyFor(tab.connectionId), tab.db, tab.collection, {
        op: 'deleteMany',
        id: '',
        doc: null,
        filter,
      });
      // As in handleDeleteDocument, for any document of this collection.
      if (undoDocsRef.current.get(latestUndoRef.current)?.startsWith(`${bulkKey(tab)}\u0000`)) undoTokensRef.current.retire();
      await refreshTabResults(tab);
      toast(t('toast.deletedDocuments', { count: deleted }), 'success', { title: t('toast.deletedTitle') });
    } catch (err: any) {
      toast(t('toast.deleteFailed', { detail: err?.message || err }), 'error');
    }
  };

  // Update Many counts first, then opens UpdateManyModal, which names the
  // filter and the count, so submitting it is the confirmation. It belongs to
  // the tab it was opened from and shows only while that tab does, since it
  // does not name the collection it writes to (#550 review).
  const [updateManyTarget, setUpdateManyTarget] = useState<{ tab: QueryTab; filter: string; collation?: Collation; count: number; openedAt: number } | null>(null);

  const handleUpdateMany = async (tab: QueryTab) => {
    if (tab.type !== 'collection') return;
    const filter = bulkFilter(tab);
    const collation = bulkCollation(tab);
    try {
      const count = await invoke<number>('count_documents', {
        id: tab.connectionId,
        database: tab.db,
        collection: tab.collection,
        filter,
        ...collationArg(collation),
      });
      setUpdateManyTarget({ tab, filter, collation, count, openedAt: Date.now() });
    } catch (err: any) {
      toast(t('toast.updateFailed', { detail: err?.message || err }), 'error');
    }
  };

  /** `update` is Extended JSON from UpdateManyModal. */
  const runUpdateMany = async (update: string) => {
    if (!updateManyTarget) return;
    const { tab, filter, collation, count } = updateManyTarget;
    setUpdateManyTarget(null);
    // #188 Task 3: see handleDeleteMany's comment on this same lookup.
    const mode = activeConnections.find((c) => c.id === tab.connectionId)?.mode ?? 'normal';
    try {
      let confirmed = false;
      if (mode === 'confirm_destructive') {
        const ok = await confirmByTypedName(prompt, {
          title: t('documents:dataGrid.dialogs.updateMany.title'),
          kind: 'collection',
          // Raw collection name — compared verbatim against the user's
          // typed input by confirmByTypedName, never a translated string.
          expectedName: tab.collection,
          message: `${bulkConfirmMessage('update', count, filter, collation)}${t('documents:dataGrid.dialogs.typeCollectionNameSuffix')}`,
        }, t);
        if (!ok) return;
        confirmed = true;
      }
      // An update can change what an Undo would write back by `_id`, so it
      // retires the Undo, and lands after an undo still being written.
      // Not given back if the update fails: a bulk update is not atomic, and
      // may have written some documents before it stopped.
      undoTokensRef.current.retire();
      const written = bulkKey(tab);
      beginWrite(written);
      try {
        await undoWriteRef.current;
        const modified = await invoke<number>('update_many', {
          id: tab.connectionId,
          database: tab.db,
          collection: tab.collection,
          filter,
          update,
          confirmed,
          ...collationArg(collation),
        }).finally(() => writeLanded(written));
        // As Delete Many is.
        await recordWriteHistory(historyKeyFor(tab.connectionId), tab.db, tab.collection, {
          op: 'updateMany',
          id: '',
          doc: null,
          filter,
        });
        await refreshTabResults(tab);
        toast(t('toast.modifiedDocuments', { count: modified }), 'success', { title: t('toast.updatedTitle') });
      } finally {
        endWrite(written);
      }
    } catch (err: any) {
      toast(t('toast.updateFailed', { detail: err?.message || err }), 'error');
    }
  };

  /** Runs a save and files its outcome against the edit that asked for it.
   *
   *  `tab.id` is captured before the request, not read from `activeTab` after
   *  it, so a rejection that settles once the user has moved on is still
   *  recorded on its own edit rather than on whichever one is now showing —
   *  and is waiting there when they come back (#326 review). */
  const handleSaveDocument = async (json: string) => {
    const tab = activeTab;
    const edit = tab?.documentEdit;
    if (!tab || !edit) return;
    // A save started after the move was dispatched does not travel — the
    // destination is handed an edit with no save on it and would let the same
    // insert be submitted again (#326 review).
    if (movingTabIds.has(tab.id)) return;
    // Captured before the request: every line below names the edit that asked,
    // so a result arriving after the user has moved on — to another tab, or to
    // a different edit on this one — reaches that edit or nothing at all.
    const editId = edit.id;
    patchDocumentEdit(editId, { saving: true, error: null });
    // Recorded against the request, not the edit. The edit can be replaced
    // while this runs — starting another one on the same tab is what the
    // non-modal dialog is for — and everything that asks "is a save running
    // here" would then be told no while the write was still out (#326 review).
    setPendingSaves(prev => [
      ...prev,
      { editId, tabId: tab.id, connectionId: tab.connectionId, db: tab.db, collection: tab.collection },
    ]);
    try {
      await saveDocument(tab, edit, json);
    } catch (err: any) {
      patchDocumentEdit(editId, { error: String(err?.message || err) });
    } finally {
      patchDocumentEdit(editId, { saving: false });
      setPendingSaves(prev => prev.filter(s => s.editId !== editId));
    }
  };

  const saveDocument = async (tab: QueryTab, edit: DocumentEdit, json: string) => {
    const collection = tab.collection;
    if (edit.mode === 'insert') {
      await invoke('insert_document', {
        id: tab.connectionId,
        database: tab.db,
        collection,
        document: json,
      });
      // Resolved BEFORE the close, and from the ref: a rename during the
      // request moved this edit to a tab with a new id and namespace, and the
      // captured one would refresh the collection this tab no longer is (#326
      // review).
      const insertedInto = tabHoldingEdit(edit.id) ?? tab;
      closeEditById(edit.id);
      await refreshTabResults(insertedInto);
      toast(t('toast.documentInsertedInto', { collection }), 'success', { title: t('toast.insertedTitle') });
      return;
    }

    const undo = beginUndoableSave(tab.id);
    const writesAtOpen = writesAtOpenRef.current.get(edit.id);
    const racedUndo = undoInFlightRef.current > 0 || writtenSince(tab, edit.targetDoc, writesAtOpen);
    await undoWriteRef.current;
    let savedIn = tab;
    const written = docKey(tab, edit.targetDoc);
    beginWrite(written);
    try {
      try {
        await writeDocumentUpdate(tab, edit.targetDoc, json).finally(() => writeLanded(written));
      } catch (err) {
        undo.refused();
        throw err;
      }
      savedIn = tabHoldingEdit(edit.id) ?? tab;
      closeEditById(edit.id);
      await refreshTabResults(savedIn);
    } finally {
      endWrite(written);
    }
    toast(t('toast.documentSavedIn', { collection }), 'success', {
      title: t('toast.savedTitle'),
      action: racedUndo ? undefined : undoEditAction(undo.token, tab, savedIn.id, edit.targetDoc, json),
    });
  };

  /** Saves one value edited in place in the results grid. Rejects, after a
   *  toast, so the grid keeps the cell editor open with the value typed. */
  const handleEditField = async (tab: QueryTab, doc: Record<string, any>, edited: Record<string, any>) => {
    // A tab on its way to another window is frozen; the edit goes with it.
    if (movingTabIds.has(tab.id)) throw new Error(t('toast.tabMoving'));
    // Registered like a dialog save, through the refresh, so the tab is not
    // moved and its namespace not dropped or renamed while the write is out.
    const editId = `cell:${crypto.randomUUID()}`;
    setPendingSaves(prev => [
      ...prev,
      { editId, tabId: tab.id, connectionId: tab.connectionId, db: tab.db, collection: tab.collection },
    ]);
    const undo = beginUndoableSave(tab.id);
    // Or while another write to it is out: the row shown is from before it.
    const racedUndo = undoInFlightRef.current > 0 || writtenSince(tab, doc, rowsLoadedAtRef.current.get(tab.id));
    const written = docKey(tab, doc);
    beginWrite(written);
    try {
      try {
        await undoWriteRef.current;
        await writeDocumentUpdate(tab, doc, shellToEjson(docToShell(edited))).finally(() => writeLanded(written));
      } catch (err: any) {
        undo.refused();
        toast(t('toast.updateFailed', { detail: err?.message || err }), 'error');
        throw err;
      }
      await refreshTabResults(tab);
      toast(t('toast.documentSavedIn', { collection: tab.collection }), 'success', {
        title: t('toast.savedTitle'),
        action: racedUndo ? undefined : undoEditAction(undo.token, tab, tab.id, doc, shellToEjson(docToShell(edited))),
      });
    } finally {
      endWrite(written);
      setPendingSaves(prev => prev.filter(s => s.editId !== editId));
    }
  };

  /** The Undo button on a saved edit's toast. It runs the same field-level
   *  write backwards: what was saved is the original, and the document as it
   *  was loaded is the edit, so changed fields go back, added ones are removed
   *  and removed ones return.
   *
   *  - The write uses `tab`, the one the save itself was written with, so its
   *    projection is the one the edit was made under. The refresh uses the tab
   *    with `liveTabId` as it is now, so a query run since then is the one
   *    re-run.
   *  - One step only: `token` is taken when a save starts, so a later save
   *    retires every earlier Undo as soon as it is sent, before it lands.
   *    Otherwise an older Undo would write its old values over the newer save.
   *    The undo's own toast has no Undo. */
  /** Retires every earlier Undo as the save is sent. A save the server
   *  refuses changed nothing, so it gives the Undo before it back, past any
   *  other refused save, unless another save has started since. */
  const beginUndoableSave = (tabId: string) => {
    const save = undoTokensRef.current.begin();
    undoTabsRef.current.set(save.token, tabId);
    return save;
  };

  const undoEditAction = (
    token: number,
    tab: QueryTab,
    liveTabId: string,
    before: Record<string, any> | null | undefined,
    savedJson: string
  ) => {
    // Only while the saved values are still there: anything else that changed
    // them since, which this window may not have seen (another window or
    // client, a delete, a drop), leaves the write matching nothing, rather
    // than old values written over newer ones. A change a filter cannot guard
    // gets no Undo.
    const restored = shellToEjson(docToShell(before));
    const saved = JSON.parse(savedJson);
    const condition = undoCondition(saved, JSON.parse(restored));
    if (condition === null) return undefined;
    undoDocsRef.current.set(token, docKey(tab, before));
    return {
      label: t('toast.undo'),
      onClick: async () => {
        if (token !== latestUndoRef.current || !undoTabsRef.current.has(token)) {
          toast(t('toast.undoSuperseded'), 'info');
          return;
        }
        undoTokensRef.current.retire();
        // Registered like a save, through the refresh, so the namespace is
        // not renamed or dropped while the write is out.
        const editId = `undo:${crypto.randomUUID()}`;
        setPendingSaves(prev => [
          ...prev,
          { editId, tabId: liveTabId, connectionId: tab.connectionId, db: tab.db, collection: tab.collection },
        ]);
        undoInFlightRef.current++;
        const written = docKey(tab, before);
        beginWrite(written);
        try {
          const write = writeDocumentUpdate(tab, undoBaseline(saved, before ?? {}), restored, condition, 'undo').finally(
            () => writeLanded(written)
          );
          undoWriteRef.current = write.catch(() => {});
          const modified = await write;
          const live = tabsRef.current.find((x) => x.id === liveTabId);
          if (live) await refreshTabResults(live);
          if (modified === 0) toast(t('toast.undoSuperseded'), 'info');
          else toast(t('toast.editUndoneIn', { collection: tab.collection }), 'success', { title: t('toast.undoneTitle') });
        } catch (err: any) {
          toast(t('toast.undoFailed', { detail: err?.message || err }), 'error');
        } finally {
          endWrite(written);
          undoInFlightRef.current--;
          setPendingSaves(prev => prev.filter(p => p.editId !== editId));
        }
      },
    };
  };

  /** Resolves to how many documents changed. `condition` narrows the `_id` filter.
   *  A write that changed the document goes in its collection's History, as
   *  `op`, with the whole document as it was just before. */
  const writeDocumentUpdate = async (
    tab: Pick<QueryTab, 'connectionId' | 'db' | 'collection' | 'lastQuery' | 'lastAggregate'>,
    target: Record<string, any> | null | undefined,
    json: string,
    condition: Record<string, unknown> = {},
    op: WriteOp = 'edit',
    // Restore's: the current document exactly as `read_document` returned it,
    // the same form as `json`. Converting it would turn an unchanged 2.0 into
    // 2 on this side only, and the backend would write that field unguarded.
    originalJson?: string
  ): Promise<number> => {
    if (!target || target._id === undefined) {
      // A row shown without its `_id` would update by an empty filter. The
      // message is user-facing: the document dialog shows it in its error
      // banner, and the cell editor in its tooltip.
      throw new Error(t('documents:editModal.errors.noId'));
    }
    // Send the document as loaded *and* as edited so the backend can apply only
    // the fields that changed. The grid may be showing a projection, and saving
    // that partial view as a replacement deleted everything else (#275).
    // `docToShell` on both sides means they go through the identical parse path.
    // The write returns the document it replaced, for History: a read beside it
    // could see another client's version instead.
    const { count: modified, before } = await invoke<DocumentWrite>('update_document', {
      id: tab.connectionId,
      database: tab.db,
      collection: tab.collection,
      filter: JSON.stringify({ _id: target._id, ...condition }),
      // Must be EJSON, not shell text: the backend parses both sides with strict
      // `serde_json`, and DocumentEditModal already converts the editor contents
      // with `shellToEjson` before calling onSave — so sending shell here failed
      // on any document with an ObjectId `_id`. Running the original through the
      // same docToShell → shellToEjson pipeline also makes an unedited save
      // produce byte-identical sides, so the diff cannot report a change that came
      // from serialization rather than from the user.
      original: originalJson ?? shellToEjson(docToShell(target)),
      edited: json,
      // The projection the row came back under, so the backend knows which parts
      // of `original` are complete: `{"address": 1}` includes the whole
      // sub-document, `{"address.city": 1}` does not (see ProjectionShape).
      //
      // `null` when the rows came from a pipeline that reshapes them: `lastQuery`
      // is left intact by handleExecuteAggregate and would be stale, and a row's
      // `_id` may be a group key rather than a document id. The backend refuses
      // to write in that case. A pipeline of only $match/$sort/$limit/$skip
      // passes documents through untouched, so those rows are whole documents.
      projection: tab.lastAggregate
        ? (pipelineYieldsWholeDocuments(tab.lastAggregate) ? '{}' : null)
        : (tab.lastQuery?.projection ?? '{}'),
    });
    if (modified > 0 && before !== null) {
      await recordWriteHistory(historyKeyFor(tab.connectionId), tab.db, tab.collection, {
        op,
        id: JSON.stringify(target._id),
        doc: before,
      });
    }
    return modified;
  };

  const handleExplainQuery = async (tab: QueryTab, filter: string, collation?: Collation): Promise<string> => {
    const plan = await invoke<string>('explain_mql_query', {
      id: tab.connectionId,
      database: tab.db,
      collection: tab.collection,
      filter,
      ...collationArg(collation),
    });
    setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, explainResult: plan } : t));
    return plan;
  };

  // M1: explain the full aggregation pipeline (not just its $match stage).
  const handleExplainAggregate = async (tab: QueryTab, pipeline: string, collation?: Collation): Promise<string> => {
    const plan = await invoke<string>('explain_aggregate_query', {
      id: tab.connectionId,
      database: tab.db,
      collection: tab.collection,
      pipeline,
      ...collationArg(collation),
    });
    setTabs(prev => prev.map(t => t.id === tab.id ? { ...t, explainResult: plan } : t));
    return plan;
  };

  // Renders the content pane for a single tab. Parameterized by `tab` (not the
  // module-level `activeTab`) so multiple panes can each render their own tab
  // simultaneously.
  const renderTabContent = (tabId: string): React.ReactNode => {
    const tab = tabs.find(t => t.id === tabId);
    if (!tab) return null;
    // A restored-but-not-yet-reconnected tab (see the session-restore effect
    // above) still carries its `profile:<profileId>` connectionId — render
    // the Reconnect banner INSTEAD of the tab's normal content, for every
    // tab type (collection, index, shell, ...), checked before the type
    // switch below so no branch there ever sees a `profile:` connectionId.
    if (tab.connectionId.startsWith('profile:')) {
      const profileId = tab.connectionId.slice('profile:'.length);
      const profileName = restoredProfileNames.get(profileId) || profileId;
      const namespace = [tab.db, tab.collection, tab.indexName].filter(Boolean).join('.');
      const state = reconnectState.get(profileId);
      return (
        <ReconnectBanner
          profileName={profileName}
          namespace={namespace}
          busy={!!state?.busy}
          error={state?.error ?? null}
          onReconnect={() => handleReconnectProfile(profileId, profileName)}
          onSignIn={
            parseServerProfileId(profileId)
              ? () => {
                  setConnectionModalServer(true);
                  setIsConnectionModalOpen(true);
                }
              : undefined
          }
        />
      );
    }
    // Per-tab mode banner (#188 Task 5) — the connection's read-only /
    // confirm-destructive safeguard, if any, read straight off
    // `activeConnections` (populated at connect time, see `addActiveConnection`
    // and `applyConnectionsAdditions`). Rendered ABOVE the tab's normal
    // content (not instead of it, unlike the ReconnectBanner above) for every
    // tab type that operates on a connection; `settings`/`quickstart`/`tasks`
    // have no connection to badge.
    // A tab whose work a server connection cannot do (one restored from an
    // earlier session, say) says so rather than running it.
    const tabCommand = TAB_COMMANDS[tab.type];
    if (tabCommand && isCommandBlocked(tab.connectionId, tabCommand)) {
      return (
        <div className="flex h-full items-center justify-center p-8 text-center text-xs text-muted-foreground">{isBlockedByRole(tab.connectionId, tabCommand) ? t('notForRole') : t('notOnServer')}</div>
      );
    }
    const connMode = activeConnections.find((c) => c.id === tab.connectionId)?.mode;
    const showModeBanner = !!connMode && connMode !== 'normal' && CONNECTION_TAB_TYPES.has(tab.type);
    const body = (
      <>
        {tab.type === 'index' && (
          <IndexViewer
            connectionId={tab.connectionId}
            databaseName={tab.db}
            collectionName={tab.collection}
            indexName={tab.indexName || ''}
            refreshKey={indexMutationTrigger}
            onEditIndex={isCommandBlocked(tab.connectionId, 'create_index') || isCommandBlocked(tab.connectionId, 'delete_index') ? undefined : (spec) =>
              handleOpenIndexModalForEdit(tab.connectionId, tab.db, tab.collection, spec)
            }
            onDeleteIndex={isCommandBlocked(tab.connectionId, 'delete_index') ? undefined : (indexName) =>
              handleDeleteIndex(
                tab.connectionId,
                tab.db,
                tab.collection,
                indexName
              )
            }
            onSetIndexOption={isCommandBlocked(tab.connectionId, 'set_index_option') ? undefined : (option, value) =>
              handleSetIndexOption(tab.connectionId, tab.db, tab.collection, tab.indexName || '', option, value)
            }
            onConvertToUnique={isCommandBlocked(tab.connectionId, 'set_index_option') ? undefined : () =>
              handleConvertToUnique(tab.connectionId, tab.db, tab.collection, tab.indexName || '')
            }
          />
        )}
        {tab.type === 'indexes' && (
          <CollectionIndexes
            connectionId={tab.connectionId}
            databaseName={tab.db}
            collectionName={tab.collection}
            refreshKey={indexMutationTrigger}
            onOpenIndex={(indexName) => handleSelectIndex(tab.connectionId, tab.db, tab.collection, indexName)}
            onCreateIndex={isCommandBlocked(tab.connectionId, 'create_index') ? undefined : () =>
              handleOpenIndexModalForCreate(tab.connectionId, tab.db, tab.collection)
            }
            onEditIndex={isCommandBlocked(tab.connectionId, 'create_index') || isCommandBlocked(tab.connectionId, 'delete_index') ? undefined : (spec) =>
              handleOpenIndexModalForEdit(tab.connectionId, tab.db, tab.collection, spec)
            }
            onDeleteIndex={isCommandBlocked(tab.connectionId, 'delete_index') ? undefined : (indexName) =>
              handleDeleteIndex(tab.connectionId, tab.db, tab.collection, indexName)
            }
          />
        )}
        {tab.type === 'collection' && (() => {
          const activeConnection = activeConnections.find(c => c.id === tab.connectionId);
          const connectionName = activeConnection ? activeConnection.name : 'cmi-dev';
          const connectionUser = activeConnection ? usernameFromUri(activeConnection.uri) : '';
          return (
            <DocumentViewer
              key={`${tab.id}:${tab.builderSeed ?? 0}`}
              connectionId={tab.connectionId}
              connectionName={connectionName}
              queryStoreKey={connectionQueryKeyFor(tab.connectionId)}
              ephemeral={isEphemeralConnection(tab.connectionId)}
              connectionUser={connectionUser}
              databaseName={tab.db}
              collectionName={tab.collection}
              initialBuilderState={
                blankEmptyQueryFields(tabBuilderStateCache.current.get(tab.id))
                ?? builderStateFromQueryTab(tab.lastQuery, tab.lastAggregate, tab.lastCollation)
              }
              onBuilderStateChange={(state) => handleBuilderStateChange(tab.id, state)}
              pagerRequest={tab.pagerRequest}
              chatSessionKey={tab.id}
              initialChatMessages={tabChatCache.current.get(tab.id)?.messages ?? []}
              onChatMessagesChange={(messages) => handleChatMessagesChange(tab.id, messages)}
              initialAIHelperOpen={tabChatCache.current.get(tab.id)?.isOpen}
              onAIHelperOpenChange={(isOpen) => handleAIHelperOpenChange(tab.id, isOpen)}
              aiChatId={tabChatCache.current.get(tab.id)?.chatId}
              onAIChatIdChange={(chatId) => handleAIChatIdChange(tab.id, chatId)}
              onExecute={q => handleExecuteQuery(tab, q)}
              onExecuteAggregate={isCommandBlocked(tab.connectionId, 'execute_aggregate') ? undefined : (pipeline, collation) => handleExecuteAggregate(tab, pipeline, collation)}
              onPreviewAggregate={isCommandBlocked(tab.connectionId, 'execute_aggregate') ? undefined : (pipeline, collation) => handlePreviewAggregate(tab, pipeline, collation)}
              aggregateBlocked={isCommandBlocked(tab.connectionId, 'execute_aggregate')}
              collationBlocked={serverConnections.has(tab.connectionId)}
              onExplain={(filter, collation) => handleExplainQuery(tab, filter, collation)}
              onExplainAggregate={(pipeline, collation) => handleExplainAggregate(tab, pipeline, collation)}
              onOpenShell={isCommandBlocked(tab.connectionId, 'start_mongosh_session') ? undefined : (command) => handleOpenShell(tab.connectionId, tab.db, tab.collection, command)}
              onOpenExport={isCommandBlocked(tab.connectionId, 'start_collection_export') || isCommandBlocked(tab.connectionId, 'start_filtered_export') ? undefined : () => handleOpenExportTab(tab)}
              onImport={isCommandBlocked(tab.connectionId, 'start_import_task') ? undefined : () => handleImport(tab)}
              explainBlocked={isCommandBlocked(tab.connectionId, 'explain_mql_query') || isCommandBlocked(tab.connectionId, 'explain_aggregate_query')}
              loading={tab.loading}
              availableFields={fieldsFromResults(tab.results)}
            >
              <div className="flex min-h-0 flex-1 flex-col min-w-0 overflow-hidden">
                {tab.error && (
                  <div className="p-3 bg-destructive/10 border-b border-border text-destructive font-mono text-xs select-text flex items-start gap-2">
                    <span className="flex-grow">{t('documents:errors.loadingDataset', { detail: tab.error })}</span>
                    <Button
                      variant="outline"
                      size="sm"
                      className="shrink-0"
                      title={t('documents:dataGrid.dialogs.copyErrorMessage')}
                      onClick={() => { try { navigator.clipboard?.writeText(String(tab.error)); } catch { /* clipboard unavailable */ } }}
                    >
                      <Copy size={11} />
                      Copy
                    </Button>
                  </div>
                )}
                {/* Always mounted: a run shows as an overlay inside the grid,
                    so re-running a query no longer throws away the folds, the
                    find bar, the scroll position and the rest (#344). */}
                <DataGrid
                    loading={tab.loading}
                    documents={tab.results}
                    density={density}
                    explainResult={tab.explainResult}
                    querySpec={buildTabQuerySpec(tab)}
                    onInsertDocument={() => handleInsertDocument(tab)}
                    onEditDocument={rowsAreStoredDocuments(tab) ? (doc => handleEditDocument(tab, doc)) : undefined}
                    onEditField={rowsAreStoredDocuments(tab) ? ((doc, edited) => handleEditField(tab, doc, edited)) : undefined}
                    onDuplicateDocument={doc => handleDuplicateDocument(tab, doc)}
                    onDeleteDocument={rowsAreStoredDocuments(tab) ? (doc => handleDeleteDocument(tab, doc)) : undefined}
                    onAnalyzeSchema={isCommandBlocked(tab.connectionId, 'analyze_schema') ? undefined : () => handleOpenSchemaTab(tab.connectionId, tab.db, tab.collection)}
                    onUpdateMany={() => handleUpdateMany(tab)}
                    onDeleteMany={() => handleDeleteMany(tab)}
                    connectionMode={connMode}
                    blockedCommands={serverConnections.get(tab.connectionId)?.blockedCommands}
                    totalCount={tab.totalCount}
                    estimated={tab.estimated}
                    countLoading={tab.countLoading}
                    skip={tab.lastQuery?.skip ?? 0}
                    limit={tab.lastQuery?.limit ?? getBehaviorSettings().pageSize}
                    viewMode={tab.viewMode ?? defaultViewMode}
                    onViewModeChange={(mode) => handleViewModeChange(tab.id, mode)}
                    activeTab={tab.resultsTab ?? 'results'}
                    onActiveTabChange={(t) => handleResultsTabChange(tab.id, t)}
                    columnWidths={tab.columnWidths ?? EMPTY_COLUMN_WIDTHS}
                    onColumnWidthsChange={(w) => handleColumnWidthsChange(tab.id, w)}
                    columnLayout={tab.columnLayout ?? EMPTY_COLUMN_LAYOUT}
                    onColumnLayoutChange={(l) => handleColumnLayoutChange(tab.id, l)}
                    onCreateSuggestedIndex={s => handleCreateSuggestedIndex(tab, s)}
                    {...(!tab.lastAggregate ? {
                      onPageChange: (newSkip: number) => handlePageChange(tab, newSkip),
                      onPageSizeChange: (newLimit: number) => handlePageSizeChange(tab, newLimit),
                    } : {})}
                  />
              </div>
            </DocumentViewer>
          );
        })()}
        {tab.type === 'schema' && (
          <SchemaView
            connectionId={tab.connectionId}
            databaseName={tab.db}
            collectionName={tab.collection}
            onValidatorApplied={() => setCollectionMutationTrigger(prev => prev + 1)}
            validationBlocked={isCommandBlocked(tab.connectionId, 'set_validator')}
          />
        )}
        {tab.type === 'transaction' && (
          <TransactionView
            tabId={tab.id}
            connectionId={tab.connectionId}
            databaseName={tab.db}
            connectionMode={activeConnections.find((c) => c.id === tab.connectionId)?.mode}
          />
        )}
        {tab.type === 'create-view' && (
          <CreateViewView
            connectionId={tab.connectionId}
            databaseName={tab.db}
            onCreated={(viewName) => {
              setCollectionMutationTrigger(prev => prev + 1);
              handleSelectCollection(tab.connectionId, tab.db, viewName);
            }}
          />
        )}
        {tab.type === 'compare' && (
          <CompareView
            connectionId={tab.connectionId}
            database={tab.db}
            collection={tab.collection}
            connections={activeConnections.filter((c) => !isCommandBlocked(c.id, 'start_compare') && !c.id.startsWith('mock') && !c.uri.startsWith('mongodb://mock'))}
            tasks={exportTasks}
            onTaskStarted={(task) => insertExportTasks([task])}
            onCancel={(id) => void handleCancelTask(id)}
            trackSync={trackSync}
          />
        )}
        {tab.type === 'validation' && (
          <ValidationRulesView
            connectionId={tab.connectionId}
            databaseName={tab.db}
            collectionName={tab.collection}
            onApplied={() => setCollectionMutationTrigger(prev => prev + 1)}
            canSample={!isCommandBlocked(tab.connectionId, 'analyze_schema')}
          />
        )}
        {tab.type === 'generate' && (
          <GenerateView
            key={tab.id}
            connectionId={tab.connectionId}
            database={tab.db}
            collection={tab.collection || undefined}
            task={(() => {
              const taskId = generateTaskIdsRef.current.get(tab.id);
              return taskId ? exportTasks.find((t) => t.id === taskId) : undefined;
            })()}
            onRun={(template, count, seed, collection) => handleRunGenerate(tab, template, count, seed, collection)}
            onOpenTasks={handleOpenTasksTab}
            onCancel={handleCancelTask}
          />
        )}
        {tab.type === 'gridfs' && (
          <GridFsView
            connectionId={tab.connectionId}
            databaseName={tab.db}
            bucket={tab.collection}
            onNamespaceMutated={() => setCollectionMutationTrigger((prev) => prev + 1)}
          />
        )}
        {tab.type === 'monitoring' && (
          <MonitoringView connectionId={tab.connectionId} blockedCommands={serverConnections.get(tab.connectionId)?.blockedCommands} roleBlockedCommands={serverConnections.get(tab.connectionId)?.roleBlockedCommands} />
        )}
        {tab.type === 'users' && (
          <UserManagementView connectionId={tab.connectionId} database={tab.db || undefined} blockedCommands={serverConnections.get(tab.connectionId)?.blockedCommands} />
        )}
        {tab.type === 'export' && (() => {
          const activeConnection = activeConnections.find(c => c.id === tab.connectionId);
          const connectionName = activeConnection ? activeConnection.name : tab.connectionId;
          const sourceTab = deriveExportSourceTab(tab);
          return (
            <ExportView
              key={`export:${tab.connectionId}:${tab.db}:${tab.collection}`}
              connectionId={tab.connectionId}
              connectionName={connectionName}
              databaseName={tab.db}
              collectionName={tab.collection}
              currentResultCount={sourceTab?.results.length || 0}
              availableFields={fieldsFromResults(sourceTab?.results)}
              filtered={buildFilteredExportSeed(sourceTab)}
              onExport={(format, scope, options, query) =>
                handleExportForTab(sourceTab || tab, format, scope, options, query)
              }
              collationBlocked={serverConnections.has(tab.connectionId)}
              onCountFilter={(filter, collation) =>
                invoke<number>('count_documents', {
                  id: tab.connectionId,
                  database: tab.db,
                  collection: tab.collection,
                  filter,
                  ...collationArg(collation),
                })
              }
              onOpenTasks={handleOpenTasksTab}
              onScanFields={(query) => handleScanExportFields(tab, query)}
              onCopyCurrent={(format, options) => handleCopyCurrentExport(tab, format, options)}
              onPreview={(format, scope, options, query) => handlePreviewExport(tab, format, scope, options, query)}
            />
          );
        })()}
        {tab.type === 'import' && (() => {
          const activeConnection = activeConnections.find(c => c.id === tab.connectionId);
          const connectionName = activeConnection ? activeConnection.name : tab.connectionId;
          return (
            <ImportView
              key={`import:${tab.connectionId}:${tab.db}:${tab.collection}`}
              connectionName={connectionName}
              databaseName={tab.db}
              collectionName={tab.collection}
              onOpenTasks={handleOpenTasksTab}
              onPickFile={async () => {
                const p = await open({
                  multiple: false,
                  // Display label for the native OS file-type filter dropdown
                  // only (Tauri's dialog plugin) — not an identifier compared
                  // or dispatched anywhere, so safe to translate.
                  filters: [{ name: t('transfer:importView.source.fileFilterName'), extensions: ['json', 'jsonl', 'ndjson', 'csv', 'bson'] }],
                });
                return typeof p === 'string' ? p : null;
              }}
              onPreview={(source, format, csvOptions) =>
                invoke<ImportPreviewData>('preview_import', { source, format, csvOptions, limit: 20 })
              }
              onRunImport={async (source, format, csvOptions, mode) => {
                try {
                  const task = await invoke<ExportTaskInfo>('start_import_task', {
                    id: tab.connectionId,
                    database: tab.db,
                    collection: tab.collection,
                    source,
                    format,
                    csvOptions,
                    mode,
                  });
                  pendingImportRefreshRef.current.set(task.id, {
                    connectionId: tab.connectionId,
                    db: tab.db,
                    collection: tab.collection,
                  });
                  insertExportTasks([task]);
                  handleOpenTasksTab();
                  await loadExportTasks();
                } catch (err: any) {
                  toast(t('toast.importFailedToStart', { detail: err?.message || err }), 'error');
                }
              }}
            />
          );
        })()}
        {tab.type === 'dump' && (() => {
          const activeConnection = activeConnections.find(c => c.id === tab.connectionId);
          const connectionName = activeConnection ? activeConnection.name : tab.connectionId;
          const initialScope: DumpScopeUi = tab.collection
            ? { kind: 'collection', db: tab.db, coll: tab.collection }
            : tab.db
              ? { kind: 'db', db: tab.db }
              : { kind: 'server' };
          return (
            <DumpView
              key={tab.id}
              connectionName={connectionName}
              databases={dumpDbTrees[tab.connectionId] ?? []}
              initialScope={initialScope}
              tools={mongoTools}
              serverHost={serverHostOf(tab.connectionId)}
              onOpenSettings={handleOpenToolsSettings}
              onInstallTools={handleOpenToolSetup}
              onPickFolder={async () => {
                const p = await open({ directory: true });
                return typeof p === 'string' ? p : null;
              }}
              onPickArchiveFile={async (defaultName) => {
                const p = await save({ defaultPath: defaultName });
                return p ?? null;
              }}
              onPreviewCommand={serverHostOf(tab.connectionId) ? undefined : (options) =>
                invoke<string>('preview_dump_command', {
                  id: tab.connectionId,
                  toolPath: mongoTools?.mongodump?.path ?? '',
                  options,
                })
              }
              onRunDump={(options) => handleRunDump(tab, options)}
              onOpenTasks={handleOpenTasksTab}
            />
          );
        })()}
        {tab.type === 'restore' && (() => {
          const activeConnection = activeConnections.find(c => c.id === tab.connectionId);
          const connectionName = activeConnection ? activeConnection.name : tab.connectionId;
          return (
            <RestoreView
              key={tab.id}
              connectionName={connectionName}
              tools={mongoTools}
              serverHost={serverHostOf(tab.connectionId)}
              onOpenSettings={handleOpenToolsSettings}
              onInstallTools={handleOpenToolSetup}
              onPickFolder={async () => {
                const p = await open({ directory: true });
                return typeof p === 'string' ? p : null;
              }}
              onPickArchiveFile={async () => {
                const p = await open({ multiple: false });
                return typeof p === 'string' ? p : null;
              }}
              onBrowseFolder={(path) => invoke<DumpTreeUi>('browse_dump_folder', { path })}
              onPreviewCommand={serverHostOf(tab.connectionId) ? undefined : (options) =>
                invoke<string>('preview_restore_command', {
                  id: tab.connectionId,
                  toolPath: mongoTools?.mongorestore?.path ?? '',
                  options,
                })
              }
              onRunRestore={(options) => handleRunRestore(tab, options)}
              onOpenTasks={handleOpenTasksTab}
            />
          );
        })()}
        {tab.type === 'tasks' && (
          <div className="flex h-full flex-col overflow-auto p-4" data-testid="tasks-view">
            <header className="mb-3">
              <h2 className="text-sm font-semibold text-foreground">{tShell('taskManager.header.title')}</h2>
              <p className="mt-0.5 text-xs text-muted-foreground">
                {tShell('taskManager.header.subtitle')}
              </p>
            </header>
            <TaskManager
              tasks={exportTasks}
              onRefresh={loadExportTasks}
              onClearFinished={handleClearFinishedTasks}
              onCancel={handleCancelTask}
              variant="embedded"
            />
          </div>
        )}
        {tab.type === 'activity' && (
          <div className="h-full" data-testid="activity-view">
            <ActivityPanel />
          </div>
        )}
        {tab.type === 'watch' && (
          <WatchPanel
            connectionId={tab.connectionId}
            // `|| undefined`, not the raw value: a deployment watch stores an
            // empty db on the tab, and an empty NAME is not the same as no
            // name — it reaches the driver as `client.database("")` and the
            // server rejects the namespace `.$cmd.aggregate`.
            databaseName={tab.db || undefined}
            collectionName={tab.collection || undefined}
            streamId={tab.id}
          />
        )}
        {tab.type === 'shell' && isCommandBlocked(tab.connectionId, 'start_mongosh_session') && (
          <div className="flex h-full items-center justify-center p-8 text-center text-xs text-muted-foreground">
            {isBlockedByRole(tab.connectionId, 'start_mongosh_session') ? t('notForRole') : tShell('shellNotOnServer')}
          </div>
        )}
        {tab.type === 'shell' && !isCommandBlocked(tab.connectionId, 'start_mongosh_session') && (() => {
          const activeConnection = activeConnections.find(c => c.id === tab.connectionId);
          const connectionName = activeConnection ? activeConnection.name : tab.connectionId;
          return (
            <MongoShell
              key={`${tab.id}:${tab.initialShellCommand || ''}`}
              connectionId={tab.connectionId}
              connectionName={connectionName}
              scopeKey={connectionQueryKeyFor(tab.connectionId)}
              connectionUri={activeConnection?.uri || ''}
              server={serverConnections.has(tab.connectionId)}
              databaseName={tab.db}
              collectionName={tab.collection || undefined}
              initialCommand={tab.initialShellCommand}
              density={density}
              onOpenSettings={handleOpenToolsSettings}
              onInstallTools={handleOpenToolSetup}
              reconnectSignal={shellReconnectNonce}
              sessionKey={tab.id}
            />
          );
        })()}
        {tab.type === 'settings' && (
          <SettingsView
            initialTab={settingsInitialTab}
            onInstallTools={handleOpenToolSetup}
            toolStatusRefreshNonce={toolStatusRefreshNonce}
          />
        )}
        {tab.type === 'quickstart' && (
          <QuickStart
            onConnect={() => setIsConnectionModalOpen(true)}
            onOpenSettings={handleOpenSettingsTab}
            onOpenShortcuts={handleOpenShortcutsReference}
            onQuickConnect={async (profile) => {
              await handleQuickConnect(profile);
            }}
            onLoadSampleData={handleLoadSampleData}
            activeConnections={activeConnections}
            profilesRefreshKey={profilesRefreshKey}
          />
        )}
      </>
    );

    if (!showModeBanner) return body;

    const bannerIsReadOnly = connMode === 'read_only';
    return (
      <div className="flex h-full min-h-0 flex-col">
        <div
          data-testid="connection-mode-banner"
          data-mode={connMode}
          className={cn(
            'flex shrink-0 items-center gap-1.5 border-b px-3 py-1.5 text-xs font-medium',
            bannerIsReadOnly
              ? 'border-destructive/30 bg-destructive/10 text-destructive'
              : 'border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-400'
          )}
        >
          {bannerIsReadOnly ? <Lock size={12} className="shrink-0" /> : <ShieldAlert size={12} className="shrink-0" />}
          <span>
            {bannerIsReadOnly
              ? tShell('connectionModeBanner.readOnly')
              : tShell('connectionModeBanner.guarded')}
          </span>
        </div>
        <div className="min-h-0 flex-1">{body}</div>
      </div>
    );
  };

  const renderEmptyPane = () => (
    /* Empty/Welcome Dashboard Panel */
    <div className="flex h-full flex-col items-center justify-center gap-4 bg-background p-8 text-center">
      <div className="flex h-16 w-16 items-center justify-center rounded-2xl bg-primary/10">
        <img src={logoMark} alt="" className="h-10 w-10 animate-pulse" />
      </div>
      <h1 className="text-2xl font-semibold text-foreground">MQLens</h1>
      <p className="max-w-md text-sm text-muted-foreground">
        {tShell('emptyWorkspace.noConnection')}
      </p>

      <Button onClick={() => setIsConnectionModalOpen(true)}>
        <Play size={14} className="mr-1.5" fill="currentColor" />
        {tShell('emptyWorkspace.connectButton')}
      </Button>
    </div>
  );

  return (
    <AppShell
      sidebar={
        <Sidebar
          onSelectCollection={handleSelectCollection}
          isCommandBlocked={isCommandBlocked}
          isBlockedByRole={isBlockedByRole}
          serverAccountFor={(id) => serverConnections.get(id)?.accountName}
          pendingSaves={pendingSaves}
          isCollectionOpen={(connectionId, db, collection) =>
            collectionTabsMatching(tabs, { connectionId, db, collection }).length > 0
          }
          onSelectIndex={handleSelectIndex}
          onCreateIndex={handleOpenIndexModalForCreate}
          onDeleteIndex={handleDeleteIndex}
          onOpenIndexes={handleOpenIndexesTab}
          onOpenHistory={handleOpenHistory}
          onOpenShell={handleOpenShell}
          onWatchCollection={handleOpenWatch}
          onOpenMonitoring={handleOpenMonitoringTab}
          onOpenUsers={handleOpenUsersTab}
          onAnalyzeSchema={handleOpenSchemaTab}
          onEditValidation={(...where) => handleOpenCollectionToolTab('validation', ...where)}
          onCompare={(...where) => handleOpenCollectionToolTab('compare', ...where)}
          onCreateView={(connectionId, db) => handleOpenDatabaseTab('create-view', connectionId, db)}
          onNewTransaction={(connectionId, db) => handleOpenDatabaseTab('transaction', connectionId, db)}
          onOpenGridfs={handleOpenGridfsTab}
          onOpenDump={handleOpenDumpTab}
          onOpenRestore={handleOpenRestoreTab}
          onOpenGenerate={handleOpenGenerateTab}
          collectionMutationTrigger={collectionMutationTrigger}
          onCollectionRenamed={handleCollectionRenamed}
          onDatabaseDropped={handleDatabaseDropped}
          onDatabaseRenamed={handleDatabaseRenamed}
          onNamespaceMutated={invalidatePaletteNamespaceIndex}
          onFilterQueryChange={setSidebarFilterQuery}
          indexMutationTrigger={indexMutationTrigger}
          activeCollection={activeTab ? { connectionId: activeTab.connectionId, db: activeTab.db, collection: activeTab.collection, indexName: activeTab.indexName } : null}
          activeConnections={activeConnections}
          onOpenConnectionManager={() => setIsConnectionModalOpen(true)}
          onConnectProfile={handleQuickConnect}
          profilesRefreshKey={profilesRefreshKey}
          onDisconnect={async (connId) => {
            try {
              await invoke('disconnect_db', { id: connId });
            } catch (err) {}
            setActiveConnections(prev => prev.filter(c => c.id !== connId));
            const removed = tabs.filter(t => t.connectionId === connId).map(t => t.id);
            setTabs(prev => prev.filter(t => t.connectionId !== connId));
            dispatchWorkspace({ type: 'close_many', tabIds: removed });
          }}
          onOpenSettings={handleOpenSettingsTab}
          onCopyCollections={handleCopyCollections}
          onCopyDatabase={handleCopyDatabase}
          onCopyToClipboard={handleCopyToClipboard}
          onPasteInto={handlePasteInto}
          canPaste={!!copyClipboard}
          refreshTarget={copyRefresh}
          refreshTargetNonce={copyRefreshNonce}
        />
      }
      sidebarWidth={sidebarWidth}
      onResizeStart={startResizing}
      tabBar={null}
      statusBar={
        <StatusBar
          cpu={resUsage ? `${resUsage.cpu_percent.toFixed(0)}%` : undefined}
          memory={resUsage ? formatBytes(resUsage.memory_bytes) : undefined}
          mongoVersion={mongoVersion ?? undefined}
          appVersion={appVersion ? `v${appVersion}` : undefined}
          zoomPercent={Math.round(config.uiZoom * 100)}
          onZoomReset={resetZoom}
          onOpenTasks={handleOpenTasksTab}
          onOpenActivity={handleOpenActivityTab}
          runningTasks={exportTasks.filter((t) => t.status === 'running').length}
        />
      }
      overlays={
        <>
          <CommandPalette
            open={isPaletteOpen}
            onClose={() => {
              setIsPaletteOpen(false);
              setPaletteQuery('');
            }}
            actions={paletteActions}
            scopeLabel={paletteNamespaceScope}
            onQueryChange={setPaletteQuery}
          />

          <ConnectionManager
            isOpen={isConnectionModalOpen}
            onClose={() => { setIsConnectionModalOpen(false); setConnectionModalServer(false); setProfilesRefreshKey((k) => k + 1); }}
            showServerAccounts={connectionModalServer}
            onConnect={(id, name, uri, profileId, colorTag, connectionMode) => {
              addActiveConnection(id, name, uri, profileId, colorTag ?? undefined, undefined, connectionMode ?? 'normal');
              // Announce this fresh id to every other window (Phase 3 Task 6)
              // — see `setConnectionMeta`'s doc comment.
              setConnectionMeta(id, profileId, name, connectionMode ?? 'normal');
              // Clear any ReconnectBanner this profile still has showing
              // (#97 phase 2 final review Fix 1) — see `rebindProfileTabs`'s
              // doc comment.
              rebindProfileTabs(profileId, id);
              setIsConnectionModalOpen(false);
              setConnectionModalServer(false);
              setProfilesRefreshKey((k) => k + 1);
            }}
            activeConnections={activeConnections}
          />

          <IndexModal
            isOpen={isIndexModalOpen}
            onClose={() => {
              setIsIndexModalOpen(false);
              setIndexModalTarget(null);
            }}
            onSave={handleSaveIndex}
            connectionId={indexModalTarget?.connectionId}
            databaseName={indexModalTarget?.db}
            collectionName={indexModalTarget?.collection}
            availableFields={fieldsFromResults(activeTab?.results)}
            initialData={indexModalTarget?.initialData}
            allowCommitQuorum={!serverConnections.has(indexModalTarget?.connectionId ?? '')}
            saving={isSavingIndex}
            prefill={indexModalTarget?.prefill}
          />

          {/* Driven by the ACTIVE tab: switching away hides the edit and
              switching back restores it, because the text lives on the tab
              rather than in the dialog (#277). */}
          <DocumentEditModal
            // One instance per edit: queued keys leave with the edit they were typed into.
            key={activeTab?.documentEdit?.id ?? 'none'}
            flushHandleRef={documentEditFlushRef}
            isOpen={activeTab?.documentEdit !== undefined}
            mode={activeTab?.documentEdit?.mode || 'insert'}
            initialJson={activeTab?.documentEdit?.initialJson || '{}'}
            json={activeTab?.documentEdit?.draft ?? ''}
            error={activeTab?.documentEdit?.error ?? null}
            saving={activeTab?.documentEdit?.saving ?? false}
            frozen={activeTab ? movingTabIds.has(activeTab.id) : false}
            onJsonChange={(draft) => activeTab && setDocumentDraft(activeTab.id, draft)}
            onClose={() => activeTab && closeDocumentEdit(activeTab.id)}
            onSave={handleSaveDocument}
          />

          <UpdateManyModal
            // A fresh draft per Update Many; hiding it on another tab keeps the draft.
            key={updateManyTarget?.openedAt ?? 'none'}
            isOpen={updateManyTarget !== null && updateManyTarget.tab.id === activeTab?.id}
            filter={describeFilter(updateManyTarget?.filter ?? '{}', updateManyTarget?.collation)}
            count={updateManyTarget?.count ?? 0}
            onClose={() => setUpdateManyTarget(null)}
            onSubmit={runUpdateMany}
          />

          {historyTarget && (
            <CollectionHistoryDialog
              target={historyTarget}
              onClose={() => setHistoryTarget(null)}
              onRestore={(entry, plan) => restoreFromHistory(historyTarget, entry, plan)}
            />
          )}

          <UpdatePrompt />
          <WhatsNew version={appVersion} />

          {/* A write no conversation asked for — an external MCP client's —
              is confirmed here rather than in a chat panel, which is not on
              screen when the user is anywhere but a chat (#352 review). */}
          <McpWriteConfirm />

          <ToolSetupDialog
            open={toolSetupOpen}
            onOpenChange={handleToolSetupOpenChange}
            statuses={managedToolStatuses}
            installTask={toolInstallTask}
            onInstall={handleInstallTools}
            onCancel={handleCancelToolInstall}
            onDone={handleToolSetupDone}
          />

          {copyDialog && (
            <CopyToDialog
              open={!!copyDialog}
              onOpenChange={(o) => !o && setCopyDialog(null)}
              source={copyDialog.source}
              presetTargetId={copyDialog.target?.connectionId}
              presetTargetDb={copyDialog.target?.db}
              activeConnections={activeConnections.map((c) => ({ id: c.id, name: c.name, uri: c.uri }))}
              listDatabases={(id) => invoke<string[]>('list_databases', { id })}
              listCollections={(id, db) =>
                invoke<{ name: string }[]>('list_collections', { id, db }).then((cs) => cs.map((c) => c.name))
              }
              preflight={(req) =>
                invoke('preflight_copy', {
                  sourceId: req.sourceId,
                  sourceDb: req.sourceDb,
                  sourceCollections: req.sourceCollections,
                  targets: req.targets,
                })
              }
              onConfirm={async (req) => {
                handleOpenTasksTab();
                // Surface the destination right away and expand it; the periodic
                // effect keeps it fresh while the copy runs.
                triggerCopyRefresh({ connectionId: req.targetId, db: req.targetDb }, true);
                let task: ExportTaskInfo;
                if (req.type === 'database') {
                  task = await invoke<ExportTaskInfo>('start_database_copy', {
                    sourceId: req.sourceId, sourceDb: req.sourceDb,
                    targetId: req.targetId, targetDb: req.targetDb,
                    collections: req.collections, includeIndexes: req.includeIndexes,
                    includeViews: req.includeViews, conflictMode: req.conflictMode,
                  });
                } else if (req.type === 'collections') {
                  // Copy each selected collection as its own task (same target db, same name).
                  const tasks = await Promise.all(req.collections.map((name) =>
                    invoke<ExportTaskInfo>('start_collection_copy', {
                      sourceId: req.sourceId, sourceDb: req.sourceDb, sourceCollection: name,
                      targetId: req.targetId, targetDb: req.targetDb, targetCollection: name,
                      filter: null, includeIndexes: req.includeIndexes, conflictMode: req.conflictMode,
                    })));
                  insertExportTasks(tasks);
                  await loadExportTasks();
                  return;
                } else {
                  task = await invoke<ExportTaskInfo>('start_collection_copy', {
                    sourceId: req.sourceId, sourceDb: req.sourceDb, sourceCollection: req.sourceCollection,
                    targetId: req.targetId, targetDb: req.targetDb, targetCollection: req.targetCollection,
                    filter: req.filter ?? null, includeIndexes: req.includeIndexes, conflictMode: req.conflictMode,
                  });
                }
                insertExportTasks([task]);
                await loadExportTasks();
              }}
            />
          )}
        </>
      }
    >
      <WorkspaceRoot
        layout={layout}
        dispatch={dispatchWorkspace}
        tabsFor={pane =>
          pane.tabIds
            .map(id => tabs.find(t => t.id === id))
            .filter((t): t is QueryTab => !!t)
            .map(tab => ({
              id: tab.id,
              label: tabLabelFor(tab, connectionNameFor, t, tabs),
              tooltip: tabTooltipFor(tab, connectionNameFor),
              accentColor: (() => {
                const color = tabColors[toProfileSpaceId(tab.id, activeConnections)];
                return color ? tabColorCss(color) : undefined;
              })(),
              icon: tabIconFor(tab, tab.id === pane.activeTabId),
              kind: tab.type,
            }))
        }
        renderTabContent={renderTabContent}
        renderEmptyPane={renderEmptyPane}
        onTabContextMenu={handleTabContextMenu}
      />
      {tabContextMenu && (
        <ContextMenu
          x={tabContextMenu.x}
          y={tabContextMenu.y}
          items={buildTabContextMenuItems(tabContextMenu.tabId)}
          onClose={() => setTabContextMenu(null)}
        />
      )}
    </AppShell>
  );
}

function App() {
  return (
    <DialogProvider>
      <Toaster />
      <VaultGate>
        <Workspace />
      </VaultGate>
    </DialogProvider>
  );
}

export default App;
