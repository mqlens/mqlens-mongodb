import React, { useState, useMemo, useEffect, useContext } from 'react';
import { useTranslation, Trans } from 'react-i18next';
import { DocumentViewerContext } from './DocumentViewer';
import { List } from 'react-window';
import { Table, Braces, ChevronRight, ChevronDown, ListFilter, Copy, Check, Edit, Trash2, Plus, PencilLine, Table2, BarChart3, MapPin, Lightbulb, GitCompareArrows, AlertTriangle, ArrowUp, ArrowDown, EyeOff, Eye, ArrowLeft, ArrowRight, Filter, FilterX, Columns3, ArrowUpNarrowWide, ArrowDownWideNarrow } from 'lucide-react';
import { ChartView } from './ChartView';
import { MapView } from './MapView';
import { geoFields } from '../lib/geo';
import { ContextMenu, type ContextMenuItem } from './ContextMenu';
import { DocumentDiffModal } from './DocumentDiffModal';
import Editor from '@monaco-editor/react';
import { generateQueryCode, CODE_LANGUAGES, CODE_LANGUAGE_MONACO_IDS, type CodeLanguage, type QueryCodeSpec } from '../lib/queryCodeGen';
import { suggestESRIndex, type IndexSuggestion } from '../lib/indexSuggestions';
import { useMonacoTheme, useMonacoFontSize } from '../lib/useMonacoTheme';
import { EJSON } from 'bson';
import { toPlainJson } from '../lib/plainJson';
import { copyValueToText } from '../lib/copyValue';
import { isFilterableValue } from '../lib/queryFromCell';
import { docToShell, parseShellJson } from '../lib/shellDoc';
import { addField, fieldNameError, fieldValue, removeField, renameField, FIELD_TYPES, FIELD_VALUE_EXAMPLES, VALUELESS_TYPES, type FieldType } from '../lib/fieldOps';
import { formatShortcutChord } from '../lib/shortcuts';
import { useDialogsOptional } from './dialogs/DialogProvider';
import { ResultsFindBar } from './ResultsFindBar';
import {
  isTextEntryContext,
  registerResultsFindTarget,
  resultsPaneElementForEvent,
} from '../lib/resultsFindShortcut';
import { findMatches, isMatchAt, stepMatch, type FindCell } from '../lib/resultsFind';
import { compareBsonValues } from '../lib/tableSort';
import {
  bsonCallOf,
  bsonInstanceTypeLabel,
  bsonValueText,
  isBsonInstance,
  isEjsonWrapper,
  jsonStringLiteral,
  plainBsonShape,
  tableValueText,
  type DateDisplayTimezone,
} from '../lib/bsonDisplay';
import type { ListImperativeAPI } from 'react-window';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { useThemeOptional } from '@/hooks/use-theme';
import { getScaledRowHeight } from '@/lib/themes/ui-scale';
import { cn } from '@/lib/utils';
import { useTabVisible } from '@/workspace/tabVisibility';
import type { SpacingDensity } from '@/lib/themes/schema';
import { getBehaviorSettings, PAGE_SIZE_OPTIONS } from '@/lib/behaviorSettings';

/** A document's identity for comparing result sets, tolerant of any `_id` shape. */
function stableDocId(doc: Record<string, any>): string {
  try {
    return JSON.stringify(doc?._id ?? null);
  } catch {
    return '';
  }
}

/** The table view's column arrangement. `order` lists columns to put first,
 *  in that order; columns it does not name follow in first-seen order. The sort
 *  orders the loaded page only. */
export interface ColumnLayout {
  order?: string[];
  hidden?: string[];
  sort?: { column: string; direction: 1 | -1 };
}

interface DataGridProps {
  documents: Array<Record<string, any>>;
  /** A run is in flight. The grid stays mounted and keeps showing the previous
   *  results under a loading overlay, rather than being replaced by a spinner
   *  — which unmounted it on every run and threw away its folds, its find bar,
   *  its scroll position and everything else it holds (#344). */
  loading?: boolean;
  density?: 'roomy' | 'cozy' | 'compact';
  explainResult?: string | null;
  // The query that produced these results, rendered as runnable driver code
  // (per selected language) in the "Query Code" tab. Null before any run.
  querySpec?: QueryCodeSpec | null;
  onInsertDocument?: () => void;
  onEditDocument?: (doc: Record<string, any>) => void;
  /** Saves one value edited in place in the Table or Tree view. `edited` is a
   *  copy of `doc` with that one value replaced, both in Extended JSON; the
   *  promise rejects to keep the cell editor open. Omit to make cells read-only. */
  onEditField?: (doc: Record<string, any>, edited: Record<string, any>) => Promise<void>;
  onDuplicateDocument?: (doc: Record<string, any>) => void;
  onDeleteDocument?: (doc: Record<string, any>) => void;
  onAnalyzeSchema?: () => void;
  onUpdateMany?: () => void;
  onDeleteMany?: () => void;
  totalCount?: number;
  estimated?: boolean;
  countLoading?: boolean;
  skip?: number;
  limit?: number;
  onPageChange?: (newSkip: number) => void;
  onPageSizeChange?: (newLimit: number) => void;
  /** Results view mode, owned by the caller so it survives this grid being
   *  unmounted. The results pane used to render
   *  `{loading ? <spinner/> : <DataGrid/>}`, remounting the grid on every run;
   *  that is gone (#344), but switching tabs can still unmount the whole
   *  DocumentViewer subtree, so the mode stays lifted. Omit both props to keep
   *  the self-managed behaviour (MongoShell does). */
  viewMode?: ViewMode;
  onViewModeChange?: (mode: ViewMode) => void;
  /** Which results tab is showing. Owned by the caller for the same reason as
   *  viewMode above — the grid remounts on every run, so a tab kept here is a
   *  choice the user loses (#281). Omit both to self-manage. */
  activeTab?: ResultsTab;
  onActiveTabChange?: (tab: ResultsTab) => void;
  /** Table column widths, owned by the caller for the same reason as the two
   *  above: the grid remounts on every run, so widths kept here are widths the
   *  user re-drags after every query (#268). Keyed by column name. Omit both to
   *  self-manage. */
  columnWidths?: Record<string, number>;
  onColumnWidthsChange?: (widths: Record<string, number>) => void;
  /** Table column order, hidden columns and sort, owned by the caller for the
   *  same reason as the widths. Omit both to self-manage. */
  columnLayout?: ColumnLayout;
  onColumnLayoutChange?: (layout: ColumnLayout) => void;
  /**
   * Drop the control bar — the Results/Explain tabs, the view-mode switcher and
   * the row actions — and render the documents alone.
   *
   * For callers showing ONE document that did not come from a query: a change
   * event has no explain plan, no chart worth drawing and nothing to page
   * through, so offering those reads as broken rather than empty. The JSON
   * rendering itself is the part worth sharing.
   */
  chromeless?: boolean;
  // Fired when the user accepts the COLLSCAN suggestion banner's "Create Index" CTA.
  onCreateSuggestedIndex?: (suggestion: IndexSuggestion) => void;
  // The owning connection's write-safeguard mode (#188). 'read_only' disables
  // every write action in this grid (buttons + row actions + context-menu
  // items) with a tooltip, since the backend write_guard would otherwise just
  // bounce the request with a toast. 'confirm_destructive' is intentionally
  // NOT handled here — those writes stay enabled; the typed-name confirm
  // modal (Task 3) gates the actually-destructive ones. Undefined/'normal'
  // behaves exactly as before this feature existed.
  connectionMode?: 'normal' | 'read_only' | 'confirm_destructive';
  /** Commands this connection cannot run (a server connection). Blocked writes make the grid read-only. */
  blockedCommands?: readonly string[];
}

const WRITE_COMMANDS = ['insert_document', 'update_document', 'update_many', 'delete_document', 'delete_many'];

export type ViewMode = 'table' | 'tree' | 'json' | 'chart' | 'map';

/** Which pane of the results area is showing. */
export type ResultsTab = 'results' | 'explain' | 'query';

interface ExplainStats {
  nReturned?: number;
  docsExamined?: number;
  keysExamined?: number;
  ms?: number;
}

interface ExplainNode {
  name: string;
  type: 'result' | 'stage' | 'collection' | 'index';
  detail?: string;
  children?: ExplainNode[];
  stats?: ExplainStats;
}

// executionStats spells the same counters differently per level: a plan stage
// carries docsExamined/executionTimeMillisEstimate, the totals block
// totalDocsExamined/executionTimeMillis.
const STAGE_STAT_KEYS: [keyof ExplainStats, string][] = [
  ['nReturned', 'nReturned'],
  ['docsExamined', 'docsExamined'],
  ['keysExamined', 'keysExamined'],
  ['ms', 'executionTimeMillisEstimate'],
];
const TOTAL_STAT_KEYS: [keyof ExplainStats, string][] = [
  ['nReturned', 'nReturned'],
  ['docsExamined', 'totalDocsExamined'],
  ['keysExamined', 'totalKeysExamined'],
  ['ms', 'executionTimeMillis'],
];

const pickStats = (src: any, keys: [keyof ExplainStats, string][]): ExplainStats | undefined => {
  const stats: ExplainStats = {};
  for (const [to, from] of keys) {
    if (typeof src?.[from] === 'number') stats[to] = src[from];
  }
  return Object.keys(stats).length > 0 ? stats : undefined;
};

const GridIcon = () => (
  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" className="text-primary">
    <rect x="3" y="3" width="18" height="18" rx="2" />
    <path d="M3 9h18M3 15h18M9 3v18M15 3v18" />
  </svg>
);

const ResultIcon = () => (
  <div className="relative flex h-8 w-8 items-center justify-center rounded-lg border border-success/20 bg-success/10">
    <GridIcon />
    <span className="absolute -bottom-1 -right-1 flex h-4 w-4 items-center justify-center rounded-full border border-card bg-success text-[8px] font-bold text-primary-foreground shadow">
      ✓
    </span>
  </div>
);

const ScanIcon = () => (
  <div className="relative flex h-8 w-8 items-center justify-center rounded-lg border border-primary/20 bg-primary/10">
    <GridIcon />
    <span className="absolute -bottom-1 -right-1 flex h-4 w-4 items-center justify-center rounded-full border border-card bg-primary text-[8px] font-bold text-primary-foreground shadow">
      ↓
    </span>
  </div>
);

const IndexIcon = () => (
  <div className="relative flex h-8 w-8 items-center justify-center rounded-lg border border-chart-4/20 bg-chart-4/10">
    <GridIcon />
    <span className="absolute -bottom-1 -right-1 flex h-4 w-4 items-center justify-center rounded-full border border-card bg-chart-4 text-[8px] font-bold text-primary-foreground shadow">
      🔑
    </span>
  </div>
);

const CollectionIcon = () => (
  <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-accent">
    <GridIcon />
  </div>
);

// getStageNameLabel / makeParseStage / getExplainTree are pure, module-scope
// functions (getExplainTree is exported and covered directly by a unit test
// that calls it with a single argument — see DataGrid.test.tsx), so they
// can't call the useTranslation hook. Instead they accept an optional `t`
// (defaulting to a no-i18next stand-in that just resolves each call's
// `defaultValue`, with the same {{var}} interpolation react-i18next does).
// The component passes its real `t` in; direct callers (like the test) fall
// back to the English defaults, so behavior is unchanged when `t` is omitted.
type ExplainTFunc = (key: string, options?: Record<string, any>) => string;

const interpolateDefault = (template: string, vars: Record<string, any>): string =>
  template.replace(/\{\{(\w+)\}\}/g, (_, k) => (k in vars ? String(vars[k]) : `{{${k}}}`));

const defaultExplainT: ExplainTFunc = (key, options) => {
  const { defaultValue, ...vars } = options ?? {};
  return interpolateDefault(defaultValue ?? key, vars);
};

const getStageNameLabel = (stage: string, t: ExplainTFunc = defaultExplainT): string => {
  const s = stage.toUpperCase();
  if (s === 'COLLSCAN') return t('documents:dataGrid.explain.stage.collectionScan', { defaultValue: 'Collection scan' });
  if (s === 'IXSCAN') return t('documents:dataGrid.explain.stage.indexScan', { defaultValue: 'Index scan' });
  if (s === 'FETCH') return t('documents:dataGrid.explain.stage.fetchDocuments', { defaultValue: 'Fetch documents' });
  if (s === 'PROJECTION_SIMPLE' || s === 'PROJECTION') return t('documents:dataGrid.explain.stage.projection', { defaultValue: 'Projection' });
  if (s === 'SORT') return t('documents:dataGrid.explain.stage.sort', { defaultValue: 'Sort' });
  if (s === 'SKIP') return t('documents:dataGrid.explain.stage.skip', { defaultValue: 'Skip' });
  if (s === 'LIMIT') return t('documents:dataGrid.explain.stage.limit', { defaultValue: 'Limit' });
  if (s === 'OR') return t('documents:dataGrid.explain.stage.orMerge', { defaultValue: 'OR Merge' });
  if (s === 'AND_HASH' || s === 'AND_SORTED') return t('documents:dataGrid.explain.stage.indexIntersection', { defaultValue: 'Index Intersection' });
  return stage.charAt(0).toUpperCase() + stage.slice(1).toLowerCase();
};

// Build a parseStage bound to a namespace (the find winningPlan walker).
// `execObj` is the matching node of executionStats.executionStages, walked in
// step with the plan. Stats attach only where the stage names agree, so a plan
// the executor reshapes (the SBE engine) gets no misattributed numbers.
const makeParseStage = (namespace: string, t: ExplainTFunc = defaultExplainT) => {
  const parseStage = (stageObj: any, execObj?: any): ExplainNode => {
    const stageName = stageObj?.stage || "STAGE";
    const name = getStageNameLabel(stageName, t);
    const children: ExplainNode[] = [];
    const exec = execObj && execObj.stage === stageObj?.stage ? execObj : undefined;

    if (stageObj?.inputStage) {
      children.push(parseStage(stageObj.inputStage, exec?.inputStage));
    }
    if (Array.isArray(stageObj?.inputStages)) {
      stageObj.inputStages.forEach((sub: any, i: number) => {
        if (sub) children.push(parseStage(sub, exec?.inputStages?.[i]));
      });
    }

    if (children.length === 0) {
      if (stageName === 'IXSCAN') {
        children.push({
          name: t('documents:dataGrid.explain.labels.indexNode', {
            indexName: stageObj.indexName || "category_1",
            defaultValue: 'Index: {{indexName}}',
          }),
          type: 'index',
          detail: stageObj.keyPattern ? JSON.stringify(stageObj.keyPattern) : undefined
        });
      } else {
        children.push({
          name: t('documents:dataGrid.explain.labels.collectionNode', {
            namespace,
            defaultValue: 'Collection\n{{namespace}}',
          }),
          type: 'collection',
          detail: namespace
        });
      }
    }

    return {
      name,
      type: 'stage',
      detail: stageName + (stageObj.indexName ? ` (${stageObj.indexName})` : ''),
      children: children.length > 0 ? children : undefined,
      stats: pickStats(exec, STAGE_STAT_KEYS),
    };
  };
  return parseStage;
};

export const getExplainTree = (explainStr: string, t: ExplainTFunc = defaultExplainT): ExplainNode => {
  try {
    const explainJson = JSON.parse(explainStr);

    // Aggregate explain (M1): a `stages` array in execution order. The `$cursor`
    // stage carries the real queryPlanner; the rest are pipeline stages. Build a
    // chain Result -> last stage -> ... -> $cursor -> winningPlan -> collection.
    if (Array.isArray(explainJson?.stages)) {
      const stages = explainJson.stages;
      const cursorStage = stages.find((s: any) => s && s.$cursor);
      const cursorQP = cursorStage?.$cursor?.queryPlanner;
      const namespace = cursorQP?.namespace || "collection";
      const parseStage = makeParseStage(namespace, t);
      const cursorChild: ExplainNode = cursorQP?.winningPlan
        ? parseStage(cursorQP.winningPlan, cursorStage.$cursor.executionStats?.executionStages)
        : {
            name: t('documents:dataGrid.explain.labels.collectionNode', { namespace, defaultValue: 'Collection\n{{namespace}}' }),
            type: 'collection',
            detail: namespace,
          };

      let current: ExplainNode | null = null;
      stages.forEach((stageObj: any) => {
        const key = stageObj && Object.keys(stageObj)[0];
        if (!key) return;
        if (key === '$cursor') {
          current = {
            name: '$cursor',
            type: 'stage',
            detail: t('documents:dataGrid.explain.labels.documentsFromCollection', { defaultValue: 'Documents from collection' }),
            children: [cursorChild],
            stats: pickStats(stageObj, STAGE_STAT_KEYS),
          };
        } else {
          current = {
            name: key,
            type: 'stage',
            detail: key,
            children: current ? [current] : undefined,
            stats: pickStats(stageObj, STAGE_STAT_KEYS),
          };
        }
      });
      return { name: t('documents:dataGrid.explain.stage.result', { defaultValue: 'Result' }), type: "result", children: current ? [current] : [] };
    }

    const queryPlanner = explainJson?.queryPlanner || {};
    const namespace = queryPlanner?.namespace || "collection";
    const winningPlan = queryPlanner?.winningPlan;
    const executionStats = explainJson?.executionStats;

    if (!winningPlan) return planUnavailable(t);

    return {
      name: t('documents:dataGrid.explain.stage.result', { defaultValue: 'Result' }),
      type: "result",
      children: [makeParseStage(namespace, t)(winningPlan, executionStats?.executionStages)],
      stats: pickStats(executionStats, TOTAL_STAT_KEYS),
    };

  } catch (e) {
    console.error("Failed to parse explain tree", e);
    return planUnavailable(t);
  }
};

// Said plainly rather than drawn as a COLLSCAN the server never reported.
const planUnavailable = (t: ExplainTFunc): ExplainNode => ({
  name: t('documents:dataGrid.explain.stage.result', { defaultValue: 'Result' }),
  type: 'result',
  detail: t('documents:dataGrid.explain.labels.planUnavailable', { defaultValue: 'Plan unavailable' }),
});

const explainNodeHover: Record<ExplainNode['type'], string> = {
  result: 'hover:border-success/40',
  stage: 'hover:border-primary/40',
  collection: 'hover:border-border',
  index: 'hover:border-warning/40',
};

// Numbers follow the UI language, not the OS locale, so they match the labels.
const formatExplainStats = (stats: ExplainStats, t: ExplainTFunc, language: string): string => {
  const n = (v: number) => v.toLocaleString(language);
  const parts: string[] = [];
  if (stats.nReturned !== undefined) parts.push(t('documents:dataGrid.explain.stats.returned', { n: n(stats.nReturned), defaultValue: '{{n}} returned' }));
  if (stats.docsExamined !== undefined) parts.push(t('documents:dataGrid.explain.stats.docsExamined', { n: n(stats.docsExamined), defaultValue: '{{n}} docs examined' }));
  if (stats.keysExamined !== undefined) parts.push(t('documents:dataGrid.explain.stats.keysExamined', { n: n(stats.keysExamined), defaultValue: '{{n}} keys examined' }));
  if (stats.ms !== undefined) parts.push(t('documents:dataGrid.explain.stats.ms', { n: n(stats.ms), defaultValue: '{{n}} ms' }));
  return parts.join(' · ');
};

const RenderTreeNode: React.FC<{ node: ExplainNode }> = ({ node }) => {
  const { t, i18n } = useTranslation('documents');
  return (
    <div className="flex w-full flex-col items-center">
      <div
        className={cn(
          'relative flex w-full shrink-0 items-stretch gap-3.5 rounded-[10px] border border-border bg-card px-4 py-3.5 shadow-sm transition-all hover:-translate-y-px hover:shadow-md',
          explainNodeHover[node.type]
        )}
      >
        <div className="flex items-start pt-0.5">
          <div className="flex h-9 w-9 items-center justify-center rounded-lg border border-border">
            {node.type === 'result' && <ResultIcon />}
            {node.type === 'stage' && <ScanIcon />}
            {node.type === 'collection' && <CollectionIcon />}
            {node.type === 'index' && <IndexIcon />}
          </div>
        </div>

        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <div className="flex items-center gap-2">
            <span className="text-sm font-semibold text-foreground">{node.name}</span>
          </div>
          {node.type === 'stage' && node.detail && (
            <Badge variant="secondary" className="w-fit font-mono text-[10px]">
              {node.detail.split(' ')[0]}
            </Badge>
          )}
          {node.type !== 'stage' && node.detail && (
            <span className="font-mono text-[11px] text-muted-foreground">{node.detail}</span>
          )}
          {node.stats && (
            <span data-testid="explain-node-stats" className="text-[11px] tabular-nums text-muted-foreground">
              {formatExplainStats(node.stats, t, i18n.language)}
            </span>
          )}
        </div>
      </div>

      {node.children && node.children.length > 0 && (
        <div className="flex w-full flex-col items-center">
          <div className="flex flex-col items-center py-1">
            <div className="h-4 w-px bg-border" />
            <ChevronDown size={10} className="text-border" />
          </div>

          <div className="flex w-full flex-col items-center gap-4">
            {node.children.map((child, idx) => (
              <RenderTreeNode key={idx} node={child} />
            ))}
          </div>
        </div>
      )}
    </div>
  );
};

// Lightweight, data-only descriptor for one rendered JSON line (no React nodes,
// so building thousands of them stays cheap; content is rendered lazily per row).
/** One end of a selection: the row it sits on and how far into that row. */
interface JsonEndpoint {
  row: number;
  offset: number;
}

/**
 * The dotted query path of the value under key `key` of a container at
 * `parent` ('' for the document itself). Array indexes are left out, so a
 * value inside an array gets the path that matches it in any element. Null
 * when a query cannot name the value: a key that contains a dot reads as a
 * nested path, one that starts with `$` as an operator, and a path does not
 * reach into an array that is itself an element of an array.
 */
function childQueryPath(
  parent: string | null,
  key: string,
  parentIsArray: boolean,
  parentIsArrayElement = false,
): string | null {
  if (parent === null) return null;
  if (parentIsArray) return parentIsArrayElement ? null : parent;
  if (key.includes('.') || key.startsWith('$')) return null;
  return parent ? `${parent}.${key}` : key;
}

interface JsonLine {
  num: number;
  depth: number;
  kind: 'scalar' | 'open' | 'close' | 'empty';
  keyName: string | null;
  value?: any;
  /** Dotted query path of the value this line starts (see `childQueryPath`). */
  queryPath?: string;
  bracket?: string; // open/close bracket char
  brackets?: string; // empty '{}' / '[]'
  hasComma: boolean;
  ancestors: number[];
  docIndex: number;
  foldId?: number;
  closeChar?: string;
  isDocRoot?: boolean;
  doc?: Record<string, any>;
}

const jsonPunct = (text: string) => <span className="text-muted-foreground">{text}</span>;
const jsonKeyNode = (k: string) => (
  <>
    <span className="text-syntax-key">{jsonStringLiteral(k)}</span>
    {jsonPunct(' : ')}
  </>
);
const printableJsonString = jsonStringLiteral;

// Row index for the table's header band. It is on screen and its field names are
// searchable, but it is not a row in the virtualized list, so it addresses no
// index there — stepping to it scrolls horizontally only.
const TABLE_HEADER_ROW_INDEX = -1;

// Width of the table's row-number gutter, ahead of the first data column.
// Shared by the header, the rows, the body's minWidth and find's horizontal
// scrolling, all of which have to agree on where a column starts.
const TABLE_ROW_NUMBER_WIDTH_PX = 48;

// One row of the tree-table view (Key | Value | Type), data-only for cheap virtualization.
interface TreeRow {
  num: number;
  depth: number;
  keyName: string;
  /** Keys from the document root down to this value; empty for the root. */
  path: string[];
  /** `path` as a dotted query path (see `childQueryPath`); undefined when a
   *  query cannot name this value, and for the document root. */
  queryPath?: string;
  /** Inside an array, which the backend writes back whole: not edited in place,
   *  so a save cannot overwrite another element changed since the results loaded. */
  underArray?: boolean;
  kind: 'scalar' | 'object' | 'array';
  value?: any; // scalar value
  childCount: number; // for object/array containers
  type: string; // BSON type label
  ancestors: number[];
  docIndex: number;
  foldId?: number; // present when expandable
  isDocRoot?: boolean;
  doc?: Record<string, any>;
}

// Extra (per-render) data handed to the JSON view's virtualized rows.
interface JsonRowExtra {
  lines: JsonLine[];
  collapsedFolds: Set<number>;
  /** Highlight class for a matched line, or undefined. Module-scope row, so
   *  the lookup is passed in rather than closed over. */
  findHighlightClass: (rowId: number) => string | undefined;
  toggleFold: (id: number) => void;
  documents: Array<Record<string, any>>;
  openCtxMenu: (
    e: React.MouseEvent,
    doc: Record<string, any> | undefined,
    field?: string,
    value?: any,
    queryPath?: string,
    /** The tree row clicked, for the field operations. */
    row?: TreeRow,
  ) => void;
  renderContent: (line: JsonLine) => React.ReactNode;
  hasRowActions: boolean;
  rowActions: RowActionsContext;
  t: (key: string) => string;
}

/** What the per-row controls need from DataGrid, passed in as props. */
interface RowActionsContext {
  t: (key: string) => string;
  onCopy: (doc: Record<string, any>) => void;
  onEditDocument?: (doc: Record<string, any>) => void;
  onDeleteDocument?: (doc: Record<string, any>) => void;
  isReadOnly: boolean;
}

// One-click "Copy JSON" for a single document, with a brief "Copied"
// confirmation. Copies the pretty-printed (2-space) document, matching the
// "Copy document (JSON)" context-menu action.
//
// This and RowActions live at module scope so their identity is stable: when
// they were defined inside DataGrid, every grid re-render made a new component
// type, React remounted them, and the "Copied" state vanished early.
const CopyDocButton = ({ doc, t, onCopy }: { doc: Record<string, any> } & Pick<RowActionsContext, 't' | 'onCopy'>) => {
  const [copied, setCopied] = useState(false);
  const handleCopy = (e: React.MouseEvent) => {
    e.stopPropagation();
    onCopy(doc);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };
  return (
    <button
      onClick={handleCopy}
      className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-primary"
      title={copied ? t('documents:dataGrid.tooltips.copied') : t('documents:dataGrid.actions.copyDocumentJson')}
      aria-label={copied ? t('documents:dataGrid.tooltips.copied') : t('documents:dataGrid.tooltips.copyDocument')}
      data-testid="copy-doc-btn"
    >
      {copied ? <Check size={12} className="text-success" /> : <Copy size={12} />}
    </button>
  );
};

// Per-row copy/edit/delete controls, shared across all view modes.
const RowActions = ({ doc, t, onCopy, onEditDocument, onDeleteDocument, isReadOnly }: { doc: Record<string, any> } & RowActionsContext) => {
  return (
    <div className="flex items-center gap-1 flex-shrink-0">
      <CopyDocButton doc={doc} t={t} onCopy={onCopy} />
      {onEditDocument && (
        <button
          onClick={(e) => {
            e.stopPropagation();
            onEditDocument(doc);
          }}
          disabled={isReadOnly}
          className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-primary disabled:pointer-events-none disabled:opacity-50"
          title={isReadOnly ? t('documents:dataGrid.tooltips.readOnly') : t('documents:dataGrid.tooltips.editDocument')}
          data-testid="edit-doc-btn"
        >
          <Edit size={12} />
        </button>
      )}
      {onDeleteDocument && (
        <button
          onClick={(e) => {
            e.stopPropagation();
            onDeleteDocument(doc);
          }}
          disabled={isReadOnly}
          className="rounded p-1 text-muted-foreground hover:bg-destructive/10 hover:text-destructive disabled:pointer-events-none disabled:opacity-50"
          title={isReadOnly ? t('documents:dataGrid.tooltips.readOnly') : t('documents:dataGrid.tooltips.deleteDocument')}
          data-testid="delete-doc-btn"
        >
          <Trash2 size={12} />
        </button>
      )}
    </div>
  );
};

// Virtualized row for the JSON view (one descriptor per row).
//
// Defined at module scope on purpose: react-window remounts every row whenever
// the `rowComponent` reference changes, and a remount replaces the row's DOM —
// which silently wipes out any active text selection. When this lived inline in
// DataGrid it was a brand-new function on each render, so any unrelated
// re-render dropped the user's selection mid-copy. A stable identity lets
// re-renders reconcile in place, so the selection survives. Per-render data is
// passed through `rowProps` instead of closures.
const JsonRow = ({
  index,
  style,
  lines,
  collapsedFolds,
  findHighlightClass,
  toggleFold,
  documents,
  openCtxMenu,
  renderContent,
  hasRowActions,
  rowActions,
  t,
}: { index: number; style: React.CSSProperties } & JsonRowExtra) => {
  const line = lines[index];
  if (!line) return null;
  const folded = line.foldId !== undefined && collapsedFolds.has(line.foldId);
  return (
    <div
      style={style}
      className={cn(
        'flex items-center whitespace-pre hover:bg-accent',
        line.docIndex % 2 === 0 ? 'bg-background' : 'bg-card',
        line.isDocRoot && line.docIndex > 0 && 'border-t border-border',
        findHighlightClass(line.num)
      )}
      // Lets a copy reconstruct the selected range from the line data even
      // after virtualization has unmounted the rows it started on (#311).
      data-json-line={index}
      data-doc-even={line.docIndex % 2 === 0}
      onContextMenu={(e) => openCtxMenu(e, documents[line.docIndex], line.kind === 'scalar' ? line.keyName ?? undefined : undefined, line.value, line.queryPath)}
    >
      <span
        className="json-view-gutter sticky left-0 w-[52px] shrink-0 select-none bg-inherit pr-3 text-right text-[10px] text-muted-foreground before:content-[attr(data-num)]"
        data-num={line.num}
        aria-hidden="true"
      />
      <span className="sticky left-[52px] flex w-4 shrink-0 items-center justify-center bg-inherit text-muted-foreground">
        {line.foldId !== undefined && (
          <button
            type="button"
            onClick={() => toggleFold(line.foldId!)}
            className="flex cursor-pointer items-center justify-center rounded-sm hover:bg-accent hover:text-foreground"
            data-testid="json-fold-btn"
            aria-label={folded ? t('documents:dataGrid.tooltips.expand') : t('documents:dataGrid.tooltips.collapse')}
          >
            {folded ? <ChevronRight size={11} /> : <ChevronDown size={11} />}
          </button>
        )}
      </span>
      {/* `select-text` re-enables selection against the app-wide
          `body { user-select: none }`, and everything inside inherits it —
          which is why the blanket `[&_*]:select-text` that used to sit here is
          gone. It was not adding reach, it was overriding the row actions'
          `select-none` below and dragging three empty buttons into every copy
          (#329). */}
      <span
        className="flex-1 whitespace-pre pr-4 text-foreground select-text"
        style={{ paddingLeft: line.depth * 18 }}
      >
        {renderContent(line)}
        {folded && (
          <span className="text-muted-foreground">
            {' … '}
            {line.closeChar}
            {line.hasComma ? ',' : ''}
          </span>
        )}
        {/* Controls, not content. They live inside the text span so they sit
            next to the document they act on, but a selection that runs over
            them must not pick them up: they carry no text, so the browser
            serialised each button as its own empty block and a copied document
            arrived with three blank lines under its opening brace (#329). */}
        {line.isDocRoot && hasRowActions && line.doc && (
          <span className="ml-2.5 inline-flex select-none align-middle opacity-0 group-hover:opacity-100 [.flex:hover>&]:opacity-100">
            <RowActions doc={line.doc} {...rowActions} />
          </span>
        )}
      </span>
    </div>
  );
};

// A sub-document the table's "Embedded fields" opens into columns: not an
// array, and not one typed value such as `{ $date: … }` or an ObjectId.
const isEmbeddedDoc = (v: unknown): v is Record<string, any> =>
  v !== null && typeof v === 'object' && !Array.isArray(v) && !isBsonInstance(v)
  && Object.keys(v).length > 0 && !isEjsonWrapper(v as Record<string, unknown>);

/** The cell open in the in-place editor: a document and the path to one value. */
interface CellEdit {
  docIndex: number;
  path: string[];
}

const isCellEditing = (edit: CellEdit | null, docIndex: number, path: string[]): boolean =>
  !!edit && edit.docIndex === docIndex && edit.path.length === path.length
  && edit.path.every((k, i) => k === path[i]);

// `_id` cannot be changed by an update, so it is never edited in place.
const isEditablePath = (path: string[]): boolean => path.length > 0 && path[0] !== '_id';

const valueAtPath = (doc: any, path: string[]): any => path.reduce((v, k) => v?.[k], doc);

// A one-line editor over a Table or Tree cell, in shell syntax so a value keeps
// or changes its type the way it is written: `"42"`, `42`, `ISODate("…")`.
// Holds its own text so typing does not re-render the grid. Enter saves;
// Escape or leaving the field cancels, so a stray click never writes.
const InlineCellEditor = ({
  initial,
  hint,
  onCommit,
  onCancel,
}: {
  initial: string;
  hint: string;
  onCommit: (text: string) => Promise<void>;
  onCancel: () => void;
}) => {
  const [text, setText] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const commit = async () => {
    setSaving(true);
    try {
      await onCommit(text);
    } catch (err: any) {
      setError(String(err?.message ?? err));
    } finally {
      setSaving(false);
    }
  };
  return (
    <input
      autoFocus
      data-testid="cell-editor"
      value={text}
      // Not `disabled`: disabling the focused field would blur it, and a blur cancels.
      readOnly={saving}
      spellCheck={false}
      aria-invalid={error ? true : undefined}
      title={error ?? hint}
      onFocus={(e) => e.currentTarget.select()}
      onChange={(e) => {
        setText(e.target.value);
        setError(null);
      }}
      onKeyDown={(e) => {
        // The grid's own shortcuts must not see keys typed into a value.
        e.stopPropagation();
        if (e.key === 'Escape') {
          e.preventDefault();
          onCancel();
        } else if (e.key === 'Enter' && !saving && !e.nativeEvent.isComposing) {
          // An Enter that confirms an IME candidate is still typing, not a save.
          e.preventDefault();
          void commit();
        }
      }}
      onBlur={() => {
        if (!saving) onCancel();
      }}
      onDoubleClick={(e) => e.stopPropagation()}
      className={cn(
        'h-full w-full min-w-0 select-text bg-background px-1 font-mono text-xs text-foreground outline-none ring-1 ring-inset',
        error ? 'ring-destructive' : 'ring-primary'
      )}
    />
  );
};

// Extra (per-render) data handed to the table view's virtualized rows.
interface TableRowExtra {
  documents: Array<Record<string, any>>;
  /** Row position -> index into `documents`; differs from identity when sorted. */
  rowOrder: number[];
  columns: string[];
  colWidth: (col: string) => number;
  findHighlightClass: (rowId: number, columnKey?: string) => string | undefined;
  openCtxMenu: JsonRowExtra['openCtxMenu'];
  renderCell: (val: any) => React.ReactNode;
  /** The column's value in a document; undefined when the field is missing. */
  cellValue: (doc: Record<string, any>, col: string) => any;
  /** The column's path into a document: `['address', 'city']` for `address.city`. */
  cellPath: (col: string) => string[];
  cellEdit: CellEdit | null;
  /** Undefined when this grid cannot write. */
  startCellEdit?: (edit: CellEdit) => void;
  renderCellEditor: () => React.ReactNode;
  hasRowActions: boolean;
  rowActions: RowActionsContext;
  /** Every column side by side, so a row's border and hover span them all. */
  rowWidthPx: number;
}

// Virtualized row for the table view. Module scope for the same reason as
// JsonRow: an inline component remounts every row on each DataGrid render.
const TableRow = ({
  index,
  style,
  documents,
  rowOrder,
  columns,
  colWidth,
  findHighlightClass,
  openCtxMenu,
  renderCell,
  cellValue,
  cellPath,
  cellEdit,
  startCellEdit,
  renderCellEditor,
  hasRowActions,
  rowActions,
  rowWidthPx,
}: { index: number; style: React.CSSProperties } & TableRowExtra) => {
  // `index` is the row's place on screen; edits address the document itself.
  const docIndex = rowOrder[index] ?? index;
  const rawDoc = documents[docIndex];
  if (!rawDoc) return null;
  // One stored value: a sub-document or an array goes through the document editor.
  const editable = (col: string) => {
    const v = cellValue(rawDoc, col);
    return isEditablePath(cellPath(col)) && v !== undefined && !Array.isArray(v) && !isEmbeddedDoc(v);
  };

  return (
    <div
      style={{ ...style, minWidth: `${rowWidthPx}px` }}
      className="flex items-center border-b border-border font-mono text-xs hover:bg-accent"
      onContextMenu={(e) => openCtxMenu(e, rawDoc)}
    >
      <div
        className="flex h-full shrink-0 select-none items-center justify-center border-r border-border text-[10px] text-muted-foreground"
        style={{ width: `${TABLE_ROW_NUMBER_WIDTH_PX}px` }}
      >
        {index + 1}
      </div>
      {columns.map((col) => (
        <div
          key={col}
          className={cn(
            'flex h-full items-center truncate border-r border-border px-3 text-foreground',
            findHighlightClass(index, col)
          )}
          style={{ width: `${colWidth(col)}px`, flexShrink: 0 }}
          onContextMenu={(e) => openCtxMenu(e, rawDoc, col, cellValue(rawDoc, col), cellPath(col).reduce<string | null>((path, key) => childQueryPath(path, key, false), '') || undefined)}
          onDoubleClick={startCellEdit && editable(col) ? () => startCellEdit({ docIndex, path: cellPath(col) }) : undefined}
        >
          {isCellEditing(cellEdit, docIndex, cellPath(col)) ? renderCellEditor() : renderCell(cellValue(rawDoc, col))}
        </div>
      ))}
      {hasRowActions && (
        <div className="flex h-full w-[72px] shrink-0 items-center justify-center px-2">
          <RowActions doc={rawDoc} {...rowActions} />
        </div>
      )}
    </div>
  );
};

// Extra (per-render) data handed to the tree-table view's virtualized rows.
interface TreeRowExtra {
  rows: TreeRow[];
  collapsedFolds: Set<number>;
  findHighlightClass: (rowId: number) => string | undefined;
  toggleFold: (id: number) => void;
  documents: Array<Record<string, any>>;
  openCtxMenu: JsonRowExtra['openCtxMenu'];
  keyWidth: number;
  renderValue: (row: TreeRow) => React.ReactNode;
  cellEdit: CellEdit | null;
  startCellEdit?: (edit: CellEdit) => void;
  renderCellEditor: () => React.ReactNode;
  hasRowActions: boolean;
  rowActions: RowActionsContext;
  t: (key: string) => string;
  /** Rename, add and remove from a focused row. Undefined when this grid cannot write. */
  onFieldKey?: (e: React.KeyboardEvent, row: TreeRow) => void;
}

// Virtualized row for the tree-table view (Key | Value | Type). Module scope
// for the same reason as JsonRow.
const TreeRowComponent = ({
  index,
  style,
  rows,
  collapsedFolds,
  findHighlightClass,
  toggleFold,
  documents,
  openCtxMenu,
  keyWidth,
  renderValue,
  cellEdit,
  startCellEdit,
  renderCellEditor,
  hasRowActions,
  rowActions,
  t,
  onFieldKey,
}: { index: number; style: React.CSSProperties } & TreeRowExtra) => {
  const row = rows[index];
  if (!row) return null;
  const collapsed = row.foldId !== undefined && collapsedFolds.has(row.foldId);
  const editing = isCellEditing(cellEdit, row.docIndex, row.path);
  const editable = startCellEdit && row.kind === 'scalar' && !row.underArray && isEditablePath(row.path);
  return (
    <div
      style={style}
      className={cn(
        'flex items-center border-b border-border font-mono text-[11.5px] hover:bg-accent',
        row.docIndex % 2 === 0 ? 'bg-background' : 'bg-card',
        row.isDocRoot && row.docIndex > 0 && 'border-t border-border',
        findHighlightClass(row.num),
        onFieldKey && 'focus:bg-accent focus:outline-none'
      )}
      data-doc-even={row.docIndex % 2 === 0}
      tabIndex={onFieldKey ? -1 : undefined}
      onKeyDown={onFieldKey ? (e) => onFieldKey(e, row) : undefined}
      onContextMenu={(e) => openCtxMenu(e, documents[row.docIndex], row.kind === 'scalar' ? row.keyName : undefined, row.value, row.queryPath, row)}
    >
      <div className="flex min-w-0 items-center border-r border-border" style={{ width: keyWidth, paddingLeft: 6 + row.depth * 14 }}>
        {row.foldId !== undefined ? (
          <button
            type="button"
            onClick={() => toggleFold(row.foldId!)}
            className="mr-1 flex shrink-0 items-center text-muted-foreground hover:text-foreground"
            data-testid="tree-fold-btn"
            aria-label={collapsed ? t('documents:dataGrid.tooltips.expand') : t('documents:dataGrid.tooltips.collapse')}
          >
            {collapsed ? <ChevronRight size={11} /> : <ChevronDown size={11} />}
          </button>
        ) : (
          <span className="mr-1 inline-block w-[11px] shrink-0" />
        )}
        <span className="truncate text-syntax-key" title={row.keyName}>{row.keyName}</span>
      </div>
      <div
        className="flex min-w-0 flex-1 items-center gap-2 border-r border-border px-3"
        onDoubleClick={editable ? () => startCellEdit({ docIndex: row.docIndex, path: row.path }) : undefined}
      >
        {editing ? renderCellEditor() : <span className="truncate">{renderValue(row)}</span>}
        {row.isDocRoot && hasRowActions && row.doc && (
          <span className="ml-auto inline-flex opacity-0 group-hover:opacity-100 [.flex:hover>&]:opacity-100">
            <RowActions doc={row.doc} {...rowActions} />
          </span>
        )}
      </div>
      <div className="w-28 shrink-0 px-3 text-muted-foreground">{row.type}</div>
    </div>
  );
};

export const DataGrid: React.FC<DataGridProps> = ({
  documents,
  loading = false,
  density: densityProp,
  explainResult = null,
  querySpec = null,
  onInsertDocument,
  onEditDocument,
  onEditField,
  onDuplicateDocument,
  onDeleteDocument,
  onAnalyzeSchema,
  onUpdateMany,
  onDeleteMany,
  totalCount,
  estimated,
  countLoading,
  skip,
  limit,
  onPageChange,
  onPageSizeChange,
  viewMode: controlledViewMode,
  activeTab: controlledActiveTab,
  onActiveTabChange,
  columnWidths: controlledColWidths,
  onColumnWidthsChange,
  columnLayout: controlledColumnLayout,
  onColumnLayoutChange,
  onViewModeChange,
  onCreateSuggestedIndex,
  connectionMode,
  blockedCommands,
  chromeless = false,
}) => {
  const { t } = useTranslation('documents');
  const themeCtx = useThemeOptional();
  const density: SpacingDensity =
    densityProp ?? themeCtx?.config.spacingDensity ?? 'cozy';

  // #188: read_only disables writes in this grid; confirm_destructive does
  // NOT (see the connectionMode doc comment on DataGridProps above).
  const isReadOnly = connectionMode === 'read_only' || WRITE_COMMANDS.some((c) => blockedCommands?.includes(c));

  // ESR-rule suggestion derived from the current explain plan (null unless it's a COLLSCAN).
  const indexSuggestion = useMemo(
    () => (explainResult ? suggestESRIndex(explainResult) : null),
    [explainResult]
  );

  // Right-click context menu shared by all result views (Table / Tree / JSON).
  // A run in flight takes the grid out of reach: the overlay covers it, and
  // `inert` takes the controls under it out of the tab order too, so a stale
  // row cannot be acted on by keyboard either. An open context menu is
  // portaled outside that subtree, so it is closed rather than covered.
  useEffect(() => {
    if (loading) setCtxMenu(null);
  }, [loading]);

  const [ctxMenu, setCtxMenu] = useState<
    { x: number; y: number; doc: Record<string, any>; field?: string; value?: any; queryPath?: string; row?: TreeRow } | null
  >(null);

  // Two-step "Compare with…" flow: the first pick is held here as the armed
  // source; the second pick (a different document) opens the diff modal.
  const [pendingCompare, setPendingCompare] = useState<Record<string, any> | null>(null);
  const [diffPair, setDiffPair] = useState<{ a: Record<string, any>; b: Record<string, any> } | null>(null);

  // A new result set invalidates any armed compare source: the armed doc may
  // no longer exist (or may differ) in the fresh documents array, and matching
  // is by reference — silently diffing a stale doc would mislead. An OPEN diff
  // modal is deliberately left alone: it deep-copied its two docs and stays
  // valid regardless of what the grid refreshes to underneath it.
  useEffect(() => {
    setPendingCompare(null);
  }, [documents]);

  // The Table or Tree cell open in the in-place editor. Closed by new results
  // (its document index may now point elsewhere) and by a view switch.
  const [cellEdit, setCellEdit] = useState<CellEdit | null>(null);
  // A save and the refresh after it are in flight. No other cell opens until
  // they settle: either one would close it and drop what was typed there.
  const [cellSaving, setCellSaving] = useState(false);

  const [plainJson, setPlainJson] = useState(false);
  const [embeddedFields, setEmbeddedFields] = useState(false);
  const plainDocument = (doc: Record<string, any>) => {
    try {
      // Canonical parsing retains large integers until conversion to strings.
      return toPlainJson(EJSON.parse(JSON.stringify(doc), { relaxed: false }));
    } catch {
      // Match the BSON view's fallback for malformed Extended JSON.
      return toPlainJson(doc);
    }
  };
  const documentCopyText = (doc: Record<string, any>) => JSON.stringify(
    usePlainJson ? plainDocument(doc) : doc, null, 2,
  );

  const writeClipboard = (text: string) => {
    try { navigator.clipboard?.writeText(text); } catch { /* clipboard unavailable */ }
  };
  const openCtxMenu = (
    e: React.MouseEvent,
    doc: Record<string, any> | undefined,
    field?: string,
    value?: any,
    queryPath?: string,
    row?: TreeRow,
  ) => {
    if (!doc) return;
    e.preventDefault();
    e.stopPropagation();
    setCtxMenu({ x: e.clientX, y: e.clientY, doc, field, value, queryPath, row });
  };
  const buildCtxItems = (m: NonNullable<typeof ctxMenu>): ContextMenuItem[] => {
    const items: ContextMenuItem[] = [];
    if (onEditDocument) items.push({ label: t('dataGrid.actions.editDocument'), icon: <Edit size={13} />, onClick: () => onEditDocument(m.doc), disabled: isReadOnly, title: isReadOnly ? t('dataGrid.tooltips.readOnly') : undefined });
    if (onDuplicateDocument) items.push({ label: t('dataGrid.actions.duplicateDocument'), icon: <Plus size={13} />, onClick: () => onDuplicateDocument(m.doc), disabled: isReadOnly, title: isReadOnly ? t('dataGrid.tooltips.readOnly') : undefined });
    items.push({ label: t('dataGrid.actions.copyDocumentJson'), icon: <Copy size={13} />, onClick: () => writeClipboard(documentCopyText(m.doc)) });
    if (!pendingCompare) {
      items.push({
        label: t('dataGrid.actions.compareWith'),
        icon: <GitCompareArrows size={13} />,
        separatorBefore: true,
        onClick: () => setPendingCompare(m.doc),
      });
    } else if (pendingCompare === m.doc) {
      items.push({
        label: t('dataGrid.actions.cancelCompareSelection'),
        icon: <GitCompareArrows size={13} />,
        separatorBefore: true,
        onClick: () => setPendingCompare(null),
      });
    } else {
      items.push({
        label: t('dataGrid.actions.compareWithSelected'),
        icon: <GitCompareArrows size={13} />,
        separatorBefore: true,
        onClick: () => {
          setDiffPair({ a: pendingCompare, b: m.doc });
          setPendingCompare(null);
        },
      });
      items.push({
        label: t('dataGrid.actions.compareWithReplaceSelection'),
        icon: <GitCompareArrows size={13} />,
        onClick: () => setPendingCompare(m.doc),
      });
    }
    if (m.field) {
      items.push({ label: t('dataGrid.actions.copyValue'), icon: <Copy size={13} />, separatorBefore: true, onClick: () => writeClipboard(copyValueToText(m.value)) });
      items.push({ label: t('dataGrid.actions.copyFieldName'), icon: <Copy size={13} />, onClick: () => writeClipboard(m.field!) });
    }
    // Send the cell to the find query bar. Only inside a collection tab in
    // find mode (the shell and an aggregation have no such fields to fill).
    const addCellToQuery = docViewerContext?.addCellToQuery;
    if (addCellToQuery && m.queryPath) {
      const field = m.queryPath;
      let first = true;
      const add = (label: string, icon: React.ReactNode, onClick: () => void) => {
        items.push({ label, icon, onClick, separatorBefore: first });
        first = false;
      };
      // Plain JSON shows typed values as bare strings and numbers, so a value
      // taken from that view would no longer match what is stored.
      if (isFilterableValue(m.value) && !usePlainJson) {
        add(t('dataGrid.actions.filterByValue'), <Filter size={13} />, () => addCellToQuery({ kind: 'filter', field, value: m.value }));
        add(t('dataGrid.actions.excludeValue'), <FilterX size={13} />, () => addCellToQuery({ kind: 'exclude', field, value: m.value }));
      }
      add(t('dataGrid.actions.addToProjection'), <Columns3 size={13} />, () => addCellToQuery({ kind: 'project', field }));
      add(t('dataGrid.actions.sortAscending'), <ArrowUpNarrowWide size={13} />, () => addCellToQuery({ kind: 'sortAsc', field }));
      add(t('dataGrid.actions.sortDescending'), <ArrowDownWideNarrow size={13} />, () => addCellToQuery({ kind: 'sortDesc', field }));
    }
    const ops = m.row && fieldOps(m.row);
    if (ops) {
      const fieldItems: ContextMenuItem[] = [];
      if (ops.rename) fieldItems.push({ label: t('dataGrid.fieldOps.renameField'), icon: <PencilLine size={13} />, shortcut: formatShortcutChord({ shift: true, key: 'F2' }), onClick: ops.rename });
      if (ops.add) fieldItems.push({ label: t('dataGrid.fieldOps.addField'), icon: <Plus size={13} />, shortcut: formatShortcutChord({ mod: true, key: 'K' }), onClick: ops.add });
      if (ops.remove) fieldItems.push({ label: t('dataGrid.fieldOps.removeField'), icon: <Trash2 size={13} />, shortcut: formatShortcutChord({ key: 'Del' }), danger: true, onClick: ops.remove });
      fieldItems.forEach((it, i) => items.push({
        ...it,
        separatorBefore: i === 0,
        disabled: isReadOnly || cellSaving,
        title: isReadOnly ? t('dataGrid.tooltips.readOnly') : undefined,
      }));
    }
    if (onDeleteDocument) items.push({ label: t('dataGrid.actions.deleteDocument'), icon: <Trash2 size={13} />, danger: true, separatorBefore: true, onClick: () => onDeleteDocument(m.doc), disabled: isReadOnly, title: isReadOnly ? t('dataGrid.tooltips.readOnly') : undefined });
    return items;
  };
  const docViewerContext = useContext(DocumentViewerContext);
  const [uncontrolledViewMode, setUncontrolledViewMode] = useState<ViewMode>(() => getBehaviorSettings().defaultViewMode);
  // Chromeless has no switcher, so JSON is the only mode reachable — and the
  // right one for a single document nobody queried for.
  const viewMode = chromeless ? 'json' : (controlledViewMode ?? uncontrolledViewMode);
  const usePlainJson = viewMode === 'json' && plainJson;
  useEffect(() => setCellEdit(null), [documents, viewMode]);
  const setViewMode = (mode: ViewMode) => {
    setUncontrolledViewMode(mode);
    onViewModeChange?.(mode);
  };
  // Which results tab is showing, owned by the caller for the same reason
  // `viewMode` is: the grid remounts on every run, so state kept here is state
  // the user loses. Left uncontrolled it behaves as before, for callers with
  // nothing to persist it to.
  const [uncontrolledActiveTab, setUncontrolledActiveTab] =
    useState<ResultsTab>('results');
  const activeTab = controlledActiveTab ?? uncontrolledActiveTab;
  const setActiveTab = (tab: ResultsTab) => {
    setUncontrolledActiveTab(tab);
    onActiveTabChange?.(tab);
  };
  // Chromeless callers have no tabs to switch and no explain plan to show.
  const effectiveTab = chromeless ? 'results' : activeTab;

  // Column resize: table view keeps per-column widths, owned by the caller for
  // the same reason `viewMode` and `activeTab` are. Held here they died with
  // every run — the grid remounts, the widths came back as {}, and a column
  // widened to read a field snapped back to 180px (#268).
  const [uncontrolledColWidths, setUncontrolledColWidths] = useState<Record<string, number>>({});
  const colWidths = controlledColWidths ?? uncontrolledColWidths;
  const setColWidths = (update: (prev: Record<string, number>) => Record<string, number>) => {
    setUncontrolledColWidths(update);
    // Computed from the widths on screen rather than from the uncontrolled copy,
    // which a controlled caller never updates and which would otherwise send
    // every drag as though it were the first.
    onColumnWidthsChange?.(update(colWidths));
  };
  const colWidth = (col: string) => colWidths[col] ?? 180;
  // The table header and the virtualized body are separate boxes: only the body
  // scrolls. Once resized columns overflow the viewport the header would stay
  // put and its cells would sit at a different x-offset than the rows, so mirror
  // the body's horizontal scroll onto the header.
  const tableHeaderRef = React.useRef<HTMLDivElement>(null);
  const tableBodyRef = React.useRef<HTMLDivElement | null>(null);
  // The body only exists while there are rows to show, so it can appear long
  // after mount (a tab that opens straight into table view is still loading).
  // Tracking the element itself re-runs the scroll sync whenever it does.
  const [tableBodyEl, setTableBodyEl] = useState<HTMLDivElement | null>(null);
  const attachTableBody = React.useCallback((el: HTMLDivElement | null) => {
    tableBodyRef.current = el;
    setTableBodyEl(el);
  }, []);
  // The JSON view's horizontal scroller is the overflow-auto wrapper around its
  // list, not the list element: the list is widened to `jsonMaxWidthPx`, so the
  // wrapper is what carries scrollLeft.
  const jsonScrollRef = React.useRef<HTMLDivElement>(null);
  useEffect(() => {
    const body = tableBodyEl;
    if (!body) return;
    // Scroll events don't bubble, but they DO propagate during the capture
    // phase, so listening here in capture catches the virtualized List, which
    // is the box that scrolls. Only a box that can actually scroll
    // horizontally drives the header, so nothing narrower resets it to 0.
    const onScroll = (e: Event) => {
      const target = e.target as HTMLElement | null;
      const header = tableHeaderRef.current;
      if (!header || !target || !(target instanceof HTMLElement)) return;
      if (target.scrollWidth > target.clientWidth) header.scrollLeft = target.scrollLeft;
    };
    body.addEventListener('scroll', onScroll, true);
    return () => body.removeEventListener('scroll', onScroll, true);
  }, [tableBodyEl]);
  const [treeKeyWidth, setTreeKeyWidth] = useState<number>(() => {
    const saved = Number(localStorage.getItem('mqlens-treekey-width'));
    return saved >= 140 && saved <= 800 ? saved : 320;
  });
  useEffect(() => { localStorage.setItem('mqlens-treekey-width', String(treeKeyWidth)); }, [treeKeyWidth]);

  const clampCol = (w: number, min = 80, max = 800) => Math.min(max, Math.max(min, w));
  const startColResize = (e: React.MouseEvent, startWidth: number, apply: (w: number) => void, min = 80) => {
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const move = (ev: MouseEvent) => apply(clampCol(startWidth + ev.clientX - startX, min));
    const up = () => {
      window.removeEventListener('mousemove', move);
      window.removeEventListener('mouseup', up);
    };
    window.addEventListener('mousemove', move);
    window.addEventListener('mouseup', up);
  };
  // Shared handle: drag or focus + arrow keys. A render helper (not a nested
  // component) so re-renders update the same DOM node instead of remounting.
  const renderColResizer = (label: string, width: number, apply: (w: number) => void, min = 80) => (
    <div
      className="absolute right-[-4px] top-0 z-[2] h-full w-2 cursor-col-resize hover:bg-primary/45 focus-visible:bg-primary/45 focus-visible:outline-none"
      role="separator"
      aria-orientation="vertical"
      aria-label={t('dataGrid.tooltips.resizeColumn', { label })}
      tabIndex={0}
      onMouseDown={(e) => startColResize(e, width, apply, min)}
      onKeyDown={(e) => {
        if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
        e.preventDefault();
        apply(clampCol(width + (e.key === 'ArrowRight' ? 16 : -16), min));
      }}
    />
  );
  const [copied, setCopied] = useState(false);
  const [queryCopied, setQueryCopied] = useState(false);

  // Query Code tab: generate runnable driver code in the selected language.
  const monacoTheme = useMonacoTheme();
  const monacoFontSize = useMonacoFontSize(12);
  const [codeLang, setCodeLang] = useState<CodeLanguage>(() => {
    const saved = localStorage.getItem('mqlens-codegen-lang') as CodeLanguage | null;
    return saved && (CODE_LANGUAGES as readonly string[]).includes(saved) ? saved : 'mongosh';
  });
  useEffect(() => { localStorage.setItem('mqlens-codegen-lang', codeLang); }, [codeLang]);
  const queryCode = useMemo(
    () => (querySpec ? generateQueryCode(codeLang, querySpec) : null),
    [querySpec, codeLang],
  );

  const handleCopyQueryCode = () => {
    if (!queryCode) return;
    navigator.clipboard.writeText(queryCode);
    setQueryCopied(true);
    setTimeout(() => setQueryCopied(false), 1500);
  };
  const [explainView, setExplainView] = useState<'visual' | 'json'>('visual');
  // Collapsed fold blocks in the JSON view, keyed by their generated fold id.
  const [collapsedFolds, setCollapsedFolds] = useState<Set<number>>(new Set());

  // ── Local find over the loaded results (#279) ────────────────────────────
  // Searches what is already on screen; the query filter above re-queries the
  // server and is a different job.
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [activeMatch, setActiveMatch] = useState(-1);
  // Bumped on every shortcut press so the bar refocuses even when already open.
  const [findFocusToken, setFindFocusToken] = useState(0);
  // The whole pane, toolbar included. Clicking a pane's view-mode or tab
  // controls is how a user selects it before searching, so those controls have
  // to be inside the element that routing tests against — a root starting at the
  // results body would leave such a click pointing at no pane at all.
  const paneRootRef = React.useRef<HTMLDivElement>(null);
  const jsonListRef = React.useRef<ListImperativeAPI | null>(null);
  const treeListRef = React.useRef<ListImperativeAPI | null>(null);
  const tableListRef = React.useRef<ListImperativeAPI | null>(null);

  // Several results panes can be mounted at once, so the shortcut is routed
  // rather than bound per instance — see resultsFindShortcut.
  //
  // Registered only while the results are actually showing: the find bar lives
  // in the results tab, so claiming the key from the explain or code tab would
  // swallow it and open a bar the user cannot see.
  // Registered for the pane's whole life, not only while its results are
  // showing. Being registered is what makes a click in this pane count as
  // selecting it, and that is true on every tab: a pane on the explain tab used
  // to vanish from the registry, so clicking it selected nothing and the copy
  // it was about went to whichever pane was still registered (#330 review).
  // Whether the find bar can open is asked separately, at the moment the key
  // is pressed.
  const effectiveTabRef = React.useRef(effectiveTab);
  effectiveTabRef.current = effectiveTab;
  useEffect(() => {
    return registerResultsFindTarget({
      element: () => paneRootRef.current,
      canOpenFind: () => effectiveTabRef.current === 'results',
      open: () => {
        setFindOpen(true);
        setFindFocusToken((token) => token + 1);
      },
    });
    // Registered once: re-registering on every tab change would mint a new id
    // and drop the record of this pane having been pointed at.
  }, []);

  const closeFind = React.useCallback(() => {
    setFindOpen(false);
    setFindQuery('');
    setActiveMatch(-1);
  }, []);

  // Leaving the results tab unmounts the bar, so drop the state with it rather
  // than coming back to a query the user can no longer see being applied.
  useEffect(() => {
    if (effectiveTab !== 'results') closeFind();
  }, [effectiveTab, closeFind]);
  // Collapsed rows in the tree-table view (separate id space from JSON folds).
  const [treeCollapsed, setTreeCollapsed] = useState<Set<number>>(new Set());

  // JSON folds are reset further down, once the lines they index are known.

  // Switch to the explain tab when a NEW plan arrives — not merely because one
  // exists.
  //
  // Without the mount guard this fired every time the grid remounted, which is
  // once per run. A plan is not cleared when a query re-runs, so after a single
  // visit to Explain every subsequent run reopened it and the Results tab had
  // to be clicked again each time (#281). The results effect below was already
  // guarded this way and so could not push back.
  // Both switches below compare against the previous value rather than counting
  // mounts.
  //
  // A one-shot flag looks equivalent and is not: StrictMode runs each effect
  // twice on mount, and the first setup spends the flag, so the replayed setup
  // sees a guard that is already gone and fires anyway. That put this bug
  // straight back for anyone running the app in development (#325 review).
  // Comparing values is idempotent — a replay is simply not a change — so the
  // guard survives however many times React chooses to run the effect.
  //
  // The seed carries the earlier decision. A controlled caller owns the tab, so
  // mount must not override the choice it just handed us; an uncontrolled one
  // has expressed no preference, and its long-standing contract is that a plan
  // passed at mount opens it.
  const lastExplainResult = React.useRef<string | null | undefined>(
    controlledActiveTab !== undefined ? explainResult : undefined
  );
  useEffect(() => {
    const previous = lastExplainResult.current;
    lastExplainResult.current = explainResult;
    if (previous === explainResult) return;
    if (explainResult) {
      setActiveTab('explain');
    }
  }, [explainResult]);

  // Switch to results when a new set of documents arrives — seeded with the
  // current set so arriving at one does not count as a change.
  const lastDocuments = React.useRef(documents);
  useEffect(() => {
    const previous = lastDocuments.current;
    lastDocuments.current = documents;
    if (previous === documents) return;
    setActiveTab('results');
  }, [documents]);

  const handleCopy = () => {
    if (!explainResult) return;
    navigator.clipboard.writeText(explainResult);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  const [dateTimezone, setDateTimezone] = useState<DateDisplayTimezone>(() => {
    try {
      return localStorage.getItem('mqlens.dateDisplayTimezone') === 'local' ? 'local' : 'utc';
    } catch {
      return 'utc';
    }
  });
  useEffect(() => {
    const syncDateTimezone = () => {
      try {
        setDateTimezone(localStorage.getItem('mqlens.dateDisplayTimezone') === 'local' ? 'local' : 'utc');
      } catch {
        setDateTimezone('utc');
      }
    };
    window.addEventListener('mqlens:date-timezone-changed', syncDateTimezone);
    return () => window.removeEventListener('mqlens:date-timezone-changed', syncDateTimezone);
  }, []);

  const bsonDisplayOptions = { dateTimezone };
  const toggleDateTimezone = () => {
    const next: DateDisplayTimezone = dateTimezone === 'utc' ? 'local' : 'utc';
    setDateTimezone(next);
    try {
      localStorage.setItem('mqlens.dateDisplayTimezone', next);
      window.dispatchEvent(new Event('mqlens:date-timezone-changed'));
    } catch {
      // Display preference is best-effort only.
    }
  };

  // Parse documents as rich BSON-typed objects once
  const parsedDocs = useMemo(() => {
    return documents.map(doc => {
      try {
        return EJSON.parse(JSON.stringify(doc));
      } catch (err) {
        console.error("Failed to parse extended JSON", err);
        return doc;
      }
    });
  }, [documents]);
  const hasPlaces = useMemo(() => geoFields(parsedDocs).length > 0, [parsedDocs]);

  const jsonDocs = useMemo(
    () => usePlainJson
      ? documents.map(plainDocument)
      : parsedDocs,
    [documents, parsedDocs, usePlainJson],
  );

  // Each column's name and the path to its value, in first-seen order. Top-level
  // keys, unless the table's "Embedded fields" is on: then sub-documents open
  // into dot-path columns. Arrays and typed values (`{ $date: … }`, `{ $oid: … }`)
  // stay one column. ponytail: a key that itself contains a dot can share a name
  // with an embedded path; the first one seen wins the column.
  const flattenEmbedded = embeddedFields && viewMode === 'table';
  const columnPaths = useMemo(() => {
    const paths = new Map<string, string[]>();
    const walk = (obj: Record<string, any>, prefix: string[]) => {
      for (const [k, v] of Object.entries(obj)) {
        const path = [...prefix, k];
        if (flattenEmbedded && isEmbeddedDoc(v)) walk(v, path);
        else if (!paths.has(path.join('.'))) paths.set(path.join('.'), path);
      }
    };
    documents?.forEach((doc) => walk(doc, []));
    return paths;
  }, [documents, flattenEmbedded]);
  const columns = useMemo(() => Array.from(columnPaths.keys()), [columnPaths]);

  // Table column order, hidden columns and sort. Lifted like the widths.
  const [uncontrolledColumnLayout, setUncontrolledColumnLayout] = useState<ColumnLayout>({});
  const columnLayout = controlledColumnLayout ?? uncontrolledColumnLayout;
  const setColumnLayout = (next: ColumnLayout) => {
    setUncontrolledColumnLayout(next);
    onColumnLayoutChange?.(next);
  };
  const [headerMenu, setHeaderMenu] = useState<{ x: number; y: number; col: string } | null>(null);
  // The columns the table shows, in the order it shows them.
  const tableColumns = useMemo(() => {
    const hidden = new Set(columnLayout.hidden);
    const first = (columnLayout.order ?? []).filter((c) => columnPaths.has(c));
    const ordered = [...first, ...columns.filter((c) => !first.includes(c))];
    const visible = ordered.filter((c) => !hidden.has(c));
    // A page holding only hidden columns shows them all: with no header left,
    // there would be nothing to right-click to bring them back.
    return visible.length > 0 ? visible : ordered;
  }, [columns, columnPaths, columnLayout]);
  const sortDirectionOf = (col: string) =>
    columnLayout.sort?.column === col ? columnLayout.sort.direction : undefined;
  const setSort = (column: string, direction?: 1 | -1) =>
    setColumnLayout({ ...columnLayout, sort: direction ? { column, direction } : undefined });
  // Header click: ascending, then descending, then unsorted.
  const cycleSort = (col: string) => {
    const dir = sortDirectionOf(col);
    setSort(col, dir === undefined ? 1 : dir === 1 ? -1 : undefined);
  };
  // Swap a column with its visible neighbour. The whole visible order is kept,
  // so a later column found on another page goes after it.
  const moveColumn = (col: string, step: -1 | 1) => {
    const order = [...tableColumns];
    const i = order.indexOf(col);
    const j = i + step;
    if (i < 0 || j < 0 || j >= order.length) return;
    [order[i], order[j]] = [order[j], order[i]];
    setColumnLayout({ ...columnLayout, order });
  };
  const buildHeaderMenuItems = (col: string): ContextMenuItem[] => {
    const position = tableColumns.indexOf(col);
    const hiddenCount = columnLayout.hidden?.filter((c) => columnPaths.has(c)).length ?? 0;
    return [
      { label: t('dataGrid.columnMenu.sortAscending'), icon: <ArrowUp size={12} />, onClick: () => setSort(col, 1) },
      { label: t('dataGrid.columnMenu.sortDescending'), icon: <ArrowDown size={12} />, onClick: () => setSort(col, -1) },
      ...(sortDirectionOf(col)
        ? [{ label: t('dataGrid.columnMenu.clearSort'), onClick: () => setSort(col) }]
        : []),
      { label: t('dataGrid.columnMenu.moveLeft'), icon: <ArrowLeft size={12} />, separatorBefore: true, disabled: position <= 0, onClick: () => moveColumn(col, -1) },
      { label: t('dataGrid.columnMenu.moveRight'), icon: <ArrowRight size={12} />, disabled: position >= tableColumns.length - 1, onClick: () => moveColumn(col, 1) },
      {
        label: t('dataGrid.columnMenu.hide'),
        icon: <EyeOff size={12} />,
        separatorBefore: true,
        // The last column stays: with none left there is no header to bring them back from.
        disabled: tableColumns.length <= 1,
        onClick: () =>
          setColumnLayout({
            ...columnLayout,
            hidden: [...(columnLayout.hidden ?? []), col],
            sort: sortDirectionOf(col) ? undefined : columnLayout.sort,
          }),
      },
      ...(hiddenCount > 0
        ? [{
            label: t('dataGrid.columnMenu.showAll', { count: hiddenCount }),
            icon: <Eye size={12} />,
            onClick: () => setColumnLayout({ ...columnLayout, hidden: [] }),
          }]
        : []),
    ];
  };
  // undefined when the document has no such field, which the table leaves blank.
  // Own fields only: a missing `constructor` is not a stored value. The row is
  // read directly (it is always a document, and checking it would enumerate
  // every field per cell); deeper steps go only into sub-documents, never
  // through an array's `length` or a typed value (#551 review).
  const cellValue = (doc: Record<string, any> | undefined, col: string): any => {
    const [first, ...rest] = columnPaths.get(col) ?? [col];
    let v = doc && Object.hasOwn(doc, first) ? doc[first] : undefined;
    for (const k of rest) v = isEmbeddedDoc(v) && Object.hasOwn(v, k) ? v[k] : undefined;
    return v;
  };

  // The table's rows as indices into `documents`, sorted when a column sort is
  // set. Compared on the parsed documents so dates, ObjectIds and BSON numbers
  // sort by value rather than by their EJSON text.
  const tableSort = viewMode === 'table' ? columnLayout.sort : undefined;
  const rowOrder = useMemo(() => {
    const order = documents.map((_, i) => i);
    if (!tableSort || !columnPaths.has(tableSort.column)) return order;
    const { column, direction } = tableSort;
    return order.sort((a, b) => direction * compareBsonValues(cellValue(parsedDocs[a], column), cellValue(parsedDocs[b], column)));
    // cellValue reads only columnPaths.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [documents, parsedDocs, columnPaths, tableSort?.column, tableSort?.direction]);

  // A value the grid gives a constructor call to. Delegates so this list cannot
  // fall behind bsonDisplay's.
  const isBsonObject = (val: any): boolean => isBsonInstance(val);

  // Paints the shared display descriptor. Only the colours live here; what the
  // text *is* comes from bsonDisplay, which local find reads too, so the two
  // cannot disagree about what is on screen.
  const renderBsonValueNode = (val: any): React.ReactNode => {
    if (val === null) return <span className="text-syntax-null">null</span>;
    if (typeof val === 'boolean') return <span className="text-syntax-boolean font-bold">{val ? 'true' : 'false'}</span>;
    if (typeof val === 'number') return <span className="text-syntax-number">{val}</span>;
    if (typeof val === 'string') {
      return <span className="text-syntax-string">{printableJsonString(val)}</span>;
    }

    const call = bsonCallOf(val, bsonDisplayOptions);
    if (call) {
      return (
        <span title={call.title}>
          <span className="text-syntax-boolean">{call.ctor}</span>(
          {call.args.map((arg, i) => (
            <React.Fragment key={i}>
              {i > 0 && ', '}
              <span className={arg.kind === 'number' ? 'text-syntax-number' : 'text-syntax-string'}>
                {arg.text}
              </span>
            </React.Fragment>
          ))}
          )
        </span>
      );
    }
    return <span>{String(val)}</span>;
  };

  // Colored Table cell — same syntax palette as the Tree/JSON views (strings,
  // numbers, booleans, BSON types) so the Table is visually consistent.
  const renderColoredCell = (val: any): React.ReactNode => {
    // A field set to null and a field that is missing are different things.
    if (val === null) {
      return (
        <span data-testid="table-null" className="rounded bg-muted px-1 text-[10px] italic text-syntax-null">
          null
        </span>
      );
    }
    if (val === undefined) return '';
    if (typeof val === 'string') return <span className="text-syntax-string">{val}</span>;
    if (typeof val === 'number') return <span className="text-syntax-number">{String(val)}</span>;
    if (typeof val === 'boolean') return <span className="text-syntax-boolean font-bold">{val ? 'true' : 'false'}</span>;
    if (typeof val === 'object') {
      if (isBsonInstance(val)) return renderBsonValueNode(val);
      const plain = plainBsonShape(val, bsonDisplayOptions);
      if (plain) {
        return (
          <span
            className={plain.kind === 'number' ? 'text-syntax-number' : 'text-syntax-string'}
            title={plain.title}
          >
            {plain.text}
          </span>
        );
      }
      return <span className="text-muted-foreground">{JSON.stringify(val)}</span>;
    }
    return <span>{String(val)}</span>;
  };

  // Flatten all documents into an editor-style list of lines with fold metadata,
  // so the JSON view can render a continuous, line-numbered, collapsible panel.
  // Approximate rendered character count of a scalar value (for horizontal width).
  const valueLen = (v: any): number => {
    // Containers get lines of their own, so only their bracket is on this one.
    if (v !== null && typeof v === 'object' && !isBsonObject(v)) return 12;
    // Exact rather than estimated: the displayed text is now available, so the
    // per-type guesses (40 for an ObjectId, 64 for any Binary) are gone.
    return bsonValueText(v, bsonDisplayOptions).length;
  };

  const { jsonLines, jsonMaxWidthPx } = useMemo<{ jsonLines: JsonLine[]; jsonMaxWidthPx: number }>(() => {
    const lines: JsonLine[] = [];
    let foldCounter = 0;
    let maxChars = 0;

    const track = (depth: number, chars: number) => {
      const total = depth * 2 + chars;
      if (total > maxChars) maxChars = total;
    };

    const walk = (
      value: any,
      keyName: string | null,
      depth: number,
      trailingComma: boolean,
      ancestors: number[],
      docIndex: number,
      isDocRoot: boolean,
      rawDoc?: Record<string, any>,
      queryPath: string | null = ''
    ) => {
      const keyChars = keyName !== null ? keyName.length + 5 : 0;
      const isArr = Array.isArray(value);
      const isObj = value !== null && typeof value === 'object' && !isBsonObject(value) && !isArr;

      if (!isObj && !isArr) {
        track(depth, keyChars + valueLen(value) + (trailingComma ? 1 : 0));
        lines.push({ num: lines.length + 1, depth, kind: 'scalar', keyName, value, queryPath: queryPath || undefined, hasComma: trailingComma, ancestors, docIndex });
        return;
      }

      const open = isArr ? '[' : '{';
      const close = isArr ? ']' : '}';
      const entries: [string, any][] = isArr
        ? (value as any[]).map((v, i) => [String(i), v])
        : Object.keys(value).map((k) => [k, value[k]]);

      if (entries.length === 0) {
        track(depth, keyChars + 2 + (trailingComma ? 1 : 0));
        lines.push({ num: lines.length + 1, depth, kind: 'empty', keyName, brackets: open + close, queryPath: queryPath || undefined, hasComma: trailingComma, ancestors, docIndex });
        return;
      }

      const foldId = foldCounter++;
      track(depth, keyChars + 1);
      lines.push({
        num: lines.length + 1,
        depth,
        kind: 'open',
        keyName,
        queryPath: queryPath || undefined,
        bracket: open,
        hasComma: trailingComma,
        ancestors,
        docIndex,
        foldId,
        closeChar: close,
        isDocRoot,
        doc: rawDoc,
      });

      const childAncestors = [...ancestors, foldId];
      entries.forEach(([k, v], idx) => {
        const last = idx === entries.length - 1;
        walk(v, isArr ? null : k, depth + 1, !last, childAncestors, docIndex, false, undefined, childQueryPath(queryPath, k, isArr, keyName === null && !isDocRoot));
      });

      track(depth, 2);
      lines.push({ num: lines.length + 1, depth, kind: 'close', keyName: null, bracket: close, hasComma: trailingComma, ancestors: childAncestors, docIndex });
    };

    jsonDocs.forEach((doc, di) => {
      walk(doc, null, 0, false, [], di, true, documents[di]);
    });
    // Gutter (~68px) + monospace char width (~7.2px); min keeps a sensible floor.
    const maxWidthPx = Math.max(320, 68 + Math.ceil(maxChars * 7.2));
    return { jsonLines: lines, jsonMaxWidthPx: maxWidthPx };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [jsonDocs, documents, dateTimezone]);

  // The result's identity: what was asked for — the query, the page — and the
  // shape of what came back: its documents in order, then every foldable
  // block in order with where it sits (document, depth, key). Fold ids are
  // positional, and this is what makes them meaningful again on a new array:
  // a re-run of the same query returns the same identity — the case where
  // losing every fold on every run was the complaint (#344) — while another
  // page, another query, or the same documents with their fields rearranged
  // do not. Neither half would do alone: an aggregation's documents may all
  // lack an _id, and a projection may drop it, so two pages can have the same
  // shape; and the same query may return new documents.
  //
  // Two things hang off it. Folds — JSON and tree — are kept across the same
  // identity and reset otherwise. The scroll position likewise: a refresh
  // keeps the user's place, a new page starts at its first row — now that the
  // grid stays mounted, nothing else would move it there.
  const resultShape = useMemo(() => {
    // One JSON serialization of everything that identifies the result, so no
    // field name can impersonate a delimiter: an unescaped separator let a key
    // like `x\u0001open/0/2/y` reproduce two fold-path parts and collide two
    // structurally different results (#344 review). `empty` lines count
    // alongside `open`: an empty container is not foldable in the JSON view but
    // still takes a fold id in the tree, so one shifts every id after it.
    const folds: Array<[string, number, number, string]> = [];
    for (const line of jsonLines) {
      if (line.kind === 'open' || line.kind === 'empty') {
        folds.push([line.kind, line.docIndex, line.depth, line.keyName ?? '']);
      }
    }
    return JSON.stringify([
      querySpec ?? null,
      skip ?? null,
      limit ?? null,
      documents.map(stableDocId),
      folds,
    ]);
  }, [querySpec, skip, limit, jsonLines, documents]);
  useEffect(() => {
    setCollapsedFolds(new Set());
    // A different result opens at the top-left, not wherever the last one was
    // left scrolled. `scrollToRow` resets only the vertical offset and throws
    // on an out-of-range index, so it is guarded.
    for (const list of [jsonListRef, treeListRef, tableListRef]) {
      if (documents.length > 0) list.current?.scrollToRow({ index: 0, align: 'start' });
    }
    // The JSON list is widened to `jsonMaxWidthPx`, so its overflow-auto wrapper
    // carries scrollLeft; the table's List scrolls both ways itself. The table
    // header mirrors the body and is reset with it. (The tree view is
    // full-width with no horizontal scroll.)
    for (const scroller of [jsonScrollRef.current, tableListRef.current?.element, tableHeaderRef.current]) {
      if (scroller) scroller.scrollLeft = 0;
    }
  }, [resultShape]);

  // Only the lines not hidden inside a collapsed fold are rendered/virtualized.
  const visibleJsonLines = useMemo(
    () => jsonLines.filter((line) => !line.ancestors.some((a) => collapsedFolds.has(a))),
    [jsonLines, collapsedFolds]
  );

  // Render the syntax-highlighted content for one line (lazily, per visible row).
  const renderJsonLineContent = (line: JsonLine): React.ReactNode => {
    const key = line.keyName !== null ? jsonKeyNode(line.keyName) : null;
    const comma = line.hasComma ? jsonPunct(',') : null;
    switch (line.kind) {
      case 'scalar':
        return (
          <>
            {key}
            {renderBsonValueNode(line.value)}
            {comma}
          </>
        );
      case 'open':
        return (
          <>
            {key}
            {jsonPunct(line.bracket || '{')}
          </>
        );
      case 'empty':
        return (
          <>
            {key}
            {jsonPunct(line.brackets || '{}')}
            {comma}
          </>
        );
      case 'close':
        return (
          <>
            {jsonPunct(line.bracket || '}')}
            {comma}
          </>
        );
    }
  };

  // The text of one JSON line, mirroring renderJsonLineContent above: the quoted
  // key, the separator, the value or bracket, and the trailing comma. Find
  // searches exactly what that renderer paints, so a visible `ObjectId(`, a
  // quote, or an escaped `\n` is matchable.
  const jsonLineText = (line: JsonLine): string => {
    const key = line.keyName !== null ? `${jsonStringLiteral(line.keyName)} : ` : '';
    const comma = line.hasComma ? ',' : '';
    switch (line.kind) {
      case 'scalar':
        return `${key}${bsonValueText(line.value, bsonDisplayOptions)}${comma}`;
      case 'open':
        return `${key}${line.bracket || '{'}`;
      case 'empty':
        return `${key}${line.brackets || '{}'}${comma}`;
      case 'close':
        return `${line.bracket || '}'}${comma}`;
    }
  };

  // ── Copying a selection that scrolled (#311) ──────────────────────────────
  //
  // The JSON view is virtualized, so dragging a selection downwards unmounts
  // the rows it started on. The browser's selection lives in the DOM, so those
  // rows are simply gone by the time Cmd+C runs and only the last screenful is
  // copied — silently, which is the worst part: the paste looks like a
  // successful copy of the wrong thing.
  //
  // The extent is therefore recorded as the drag happens, while both ends are
  // still mounted, and the copy is rebuilt from the line data rather than from
  // the DOM.
  const jsonViewRef = React.useRef<HTMLDivElement | null>(null);
  // These grids listen on `document` for copy and select-all, and answer for a
  // selection whose endpoints are inside their own container — which bypasses
  // the active-pane check on purpose (#330). A kept-alive tab (#240) stays
  // mounted with its selection intact, so a hidden grid would go on answering
  // Ctrl+C in the tab the user switched to, copying data they cannot see. Only
  // the grid on screen listens.
  const tabVisible = useTabVisible();
  // The two ends of the selection, each remembered independently at the last
  // row it was seen on. Modelling the ends rather than a min/max span is what
  // lets the range CONTRACT: during a drag the anchor is fixed and only the
  // focus moves, so a span that could only grow kept lines the user had dragged
  // back over and deselected, and then copied them (#319 review).
  const jsonSelectionRef = React.useRef<{
    anchor: JsonEndpoint | null;
    focus: JsonEndpoint | null;
  }>({ anchor: null, focus: null });

  /**
   * The row an endpoint sits on, plus how far into that row's text it falls.
   *
   * The offset is what lets a partial endpoint be trimmed later. Without it the
   * rebuild had only row numbers, so a drag starting mid-value and ending
   * mid-value put the leading key and trailing text of both endpoint lines on
   * the clipboard as well (#319 review).
   *
   * Counting characters across the row's text nodes works because a row's
   * rendered text is exactly `jsonLineText`: the gutter's line number is a
   * ::before pseudo-element and the fold control and row actions are icons, so
   * none of them contribute text.
   */
  const jsonEndpointOf = (node: Node | null, offset: number): JsonEndpoint | null => {
    const el = node instanceof Element ? node : (node?.parentElement ?? null);
    const row = el?.closest('[data-json-line]') ?? null;
    const index = Number(row?.getAttribute('data-json-line'));
    if (!row || !Number.isInteger(index)) return null;
    // Measure with a Range rather than counting text nodes by hand, because
    // `offset` means different things depending on what `node` is: characters
    // when it is a text node, but a CHILD INDEX when the boundary lands on an
    // element — which happens readily, e.g. clicking in the padding to the
    // right of a row's text. Range.setEnd applies each rule correctly, and the
    // text before that point is then just the range's length.
    //
    // Hand-counting had to guess at the element case and chose either the start
    // or the end of the line, so an endpoint there could drop the final line or
    // pull in a whole one nobody selected (#322 review).
    const range = document.createRange();
    range.selectNodeContents(row);
    try {
      range.setEnd(node!, offset);
    } catch {
      // Boundary outside this row, so nothing meaningful to measure.
      return { row: index, offset: 0 };
    }
    return { row: index, offset: range.toString().length };
  };

  /**
   * Both ends of the live selection, each resolved on its own.
   *
   * Resolving them independently is the crux of this mechanism rather than
   * defensive coding. Once the drag passes the first window, the row holding
   * the anchor is exactly what react-window unmounts — so requiring both to
   * resolve threw away every update from the moment tracking started to
   * matter, freezing the range at the first screenful (#319 review).
   */
  const selectedJsonEnds = (): {
    anchor: JsonEndpoint | null;
    focus: JsonEndpoint | null;
  } | null => {
    const selection = document.getSelection();
    const container = jsonViewRef.current;
    if (!selection || selection.isCollapsed || !container) return null;
    const endpoint = (node: Node | null, offset: number) =>
      node && container.contains(node) ? jsonEndpointOf(node, offset) : null;
    const ends = {
      anchor: endpoint(selection.anchorNode, selection.anchorOffset),
      focus: endpoint(selection.focusNode, selection.focusOffset),
    };
    if (ends.anchor || ends.focus) return ends;
    // Neither end sits on a row, which is what a select-all looks like: its
    // endpoints land on <body>, outside the view entirely. Only treat that as
    // "everything" once the selection is confirmed to ENCLOSE the view —
    // clamping any unresolvable endpoint to the view's bounds would claim rows
    // for selections that merely pass nearby, or that live somewhere else in
    // the UI altogether (#320).
    if (!enclosesJsonView(selection, container)) return ends;
    return {
      anchor: { row: 0, offset: 0 },
      // Past the end of any line; the copy clamps it to the real length.
      focus: { row: Math.max(visibleJsonLines.length - 1, 0), offset: Number.MAX_SAFE_INTEGER },
    };
  };

  /** Does the selection start at or before the view and end at or after it? */
  const enclosesJsonView = (selection: Selection, container: HTMLElement): boolean => {
    if (selection.rangeCount === 0) return false;
    const contents = document.createRange();
    contents.selectNodeContents(container);
    try {
      const range = selection.getRangeAt(0);
      return (
        range.compareBoundaryPoints(Range.START_TO_START, contents) <= 0 &&
        range.compareBoundaryPoints(Range.END_TO_END, contents) >= 0
      );
    } catch {
      // Ranges in different documents cannot be compared; treat as no match
      // rather than assuming the view is covered.
      return false;
    }
  };

  /** The two endpoints in document order, or null if neither resolved. */
  const jsonRangeOf = (ends: { anchor: JsonEndpoint | null; focus: JsonEndpoint | null }) => {
    const ordered = [ends.anchor, ends.focus]
      .filter((end): end is JsonEndpoint => end !== null)
      .sort((a, b) => a.row - b.row || a.offset - b.offset);
    return ordered.length ? { start: ordered[0], end: ordered[ordered.length - 1] } : null;
  };

  useEffect(() => {
    if (viewMode !== 'json') return;
    // Each end keeps the last place it was seen, so an end that scrolls out of
    // the DOM is remembered while the other stays free to move in either
    // direction — extending the selection or pulling it back.
    const onSelectionChange = () => {
      const ends = selectedJsonEnds();
      if (!ends) return;
      const seen = jsonSelectionRef.current;
      jsonSelectionRef.current = {
        anchor: ends.anchor ?? seen.anchor,
        focus: ends.focus ?? seen.focus,
      };
    };
    document.addEventListener('selectionchange', onSelectionChange);
    return () => document.removeEventListener('selectionchange', onSelectionChange);
    // The lines matter because a select-all is recorded as a row range, and its
    // far end is the last line there is. The view no longer remounts between
    // runs, so a listener left holding the previous result set would remember
    // a select-all that stops short of the rows now on screen.
  }, [viewMode, visibleJsonLines]);

  const handleJsonCopy = (e: ClipboardEvent) => {
    // Another JSON view has already answered this event. Two can be on screen in
    // a split, both listen on the document, and both would otherwise write to
    // the clipboard — the second silently replacing the first (#330 review).
    if (e.defaultPrevented) return;
    const container = jsonViewRef.current;
    if (!container) return;
    // Whose copy is this? A drag settles it by itself: its endpoints are inside
    // one view, and that view answers. A select-all leaves them on <body>,
    // enclosing every view equally, so the pane the user last clicked in
    // answers for it. With no click yet — a select-all into a fresh window —
    // nobody is preferred, and the guard above makes the first to arrive the
    // one that answers rather than the last.
    const selection = document.getSelection();
    const endpointsHere =
      !!selection &&
      ((!!selection.anchorNode && container.contains(selection.anchorNode)) ||
        (!!selection.focusNode && container.contains(selection.focusNode)));
    // Asked of the pane, not of this view. Selecting a pane includes clicking
    // its toolbar — switching to JSON is itself such a click — and a notion of
    // "active" that only counted clicks in the results body disagreed with the
    // one the app already uses for shortcut routing (#330 review). One answer,
    // one place: the pane holding focus, else the one last pointed at, else the
    // only one. With several panes and no signal it returns null, and the
    // `defaultPrevented` guard above makes the first view to arrive answer.
    const activePane = resultsPaneElementForEvent(e.target);
    const paneRoot = paneRootRef.current;
    if (!endpointsHere && activePane && paneRoot && activePane !== paneRoot) return;
    const tracked = jsonRangeOf(jsonSelectionRef.current);
    if (!tracked) return;
    // Stand aside only when the browser can be trusted to copy this exactly,
    // which takes both signals agreeing.
    //
    // The live selection still spanning everything tracked says nothing was
    // dragged out of range. That alone was the old test, and a select-all slips
    // straight through it: its span covers the tracked rows on paper while the
    // DOM holds only a screenful (#320).
    //
    // So the rows must also actually be there. react-window renders a
    // contiguous window, so finding both ends means everything between them is
    // present too.
    const ends = selectedJsonEnds();
    const live = ends && jsonRangeOf(ends);
    // Listening on the document means every copy in the app arrives here, so
    // this view has to say whether it owns one. A live range is exactly that
    // claim: `selectedJsonEnds` resolves an endpoint only for a selection that
    // touches these rows, or encloses the view outright. Without it the
    // remembered range would answer for a copy from the query editor.
    if (!live) return;
    const spansAll = live.start.row <= tracked.start.row && live.end.row >= tracked.end.row;
    const wanted = tracked.end.row - tracked.start.row + 1;
    const allMounted =
      container.querySelectorAll('[data-json-line]').length >= wanted &&
      !!container.querySelector(`[data-json-line="${tracked.start.row}"]`) &&
      !!container.querySelector(`[data-json-line="${tracked.end.row}"]`);
    // Standing aside says "the browser will copy exactly what this view holds",
    // and that is only knowable when the selection lives inside this view. An
    // enclosing selection covers the whole page, so leaving it to the browser
    // yields every other selectable thing on it — in a split with two small
    // panes, both panes' text, when the user asked for the one they clicked
    // (#330 review). Those are rebuilt however many rows are mounted.
    if (endpointsHere && spansAll && allMounted) return;
    const text = visibleJsonLines
      .slice(tracked.start.row, tracked.end.row + 1)
      .map((line, i) => {
        const folded = line.foldId !== undefined && collapsedFolds.has(line.foldId);
        const suffix = folded ? ` … ${line.closeChar ?? ''}${line.hasComma ? ',' : ''}` : '';
        const body = jsonLineText(line) + suffix;
        const first = i === 0;
        const last = tracked.start.row + i === tracked.end.row;
        const from = first ? Math.min(tracked.start.offset, body.length) : 0;
        const to = last ? Math.min(tracked.end.offset, body.length) : body.length;
        // Indentation is added for readability, not copied — on screen it is
        // padding, so no row's text contains it. That makes it a reasonable
        // aid for a line taken whole and an intrusion on a line the selection
        // only clipped, so a trimmed line goes without.
        const whole = from === 0 && to === body.length;
        return (whole ? '  '.repeat(line.depth) : '') + body.slice(from, to);
      })
      .join('\n');
    if (!text) return;
    if (!e.clipboardData) return;
    e.clipboardData.setData('text/plain', text);
    e.preventDefault();
  };

  // The browser, not us, decides where a copy event lands: it targets the
  // element holding the selection's focus, and a select-all leaves that on
  // <body>. That is an ancestor of the React root, so an `onCopy` on the view
  // is never reached and the copy fell through to the browser — which holds
  // only the mounted screenful, or in practice nothing at all (#328).
  //
  // Listening on the document puts the handler where every copy passes,
  // including the ones inside the view, which bubble here just the same. What
  // it costs is the containment the React tree used to grant for free, so
  // `handleJsonCopy` establishes that itself before it writes anything.
  // Make the select-all a selection the page can actually see (#328).
  //
  // The app sets `user-select: none` on `body` so its chrome does not select
  // like a web page. Under that, Chromium *paints* a select-all across the
  // rows — every one of them highlights — while reporting the selection to
  // script as collapsed and empty: `isCollapsed` true, `toString()` ''. So the
  // browser had nothing to copy and neither did we, and the clipboard was left
  // untouched. Not truncated: untouched, because there was nothing to truncate.
  //
  // Claiming the key and setting the range explicitly gives a real selection
  // that both the native copy and the rebuild below can read. It is the better
  // meaning of the shortcut too: in a results pane, select-all is about the
  // results, not about the whole application around them.
  useEffect(() => {
    if (viewMode !== 'json' || !tabVisible) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key !== 'a' && e.key !== 'A') return;
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
      // A query editor or a text field owns this key for its own content.
      if (isTextEntryContext(e.target)) return;
      const container = jsonViewRef.current;
      if (!container) return;
      // Same ownership question the copy asks, and the same answer: in a split,
      // the pane the user is working in is the one that responds.
      // Target-aware: an event from another region belongs to that region, and
      // only one from nothing in particular falls back to the pane last pointed
      // at. Reading focus alone let this pane answer for the whole app.
      const active = resultsPaneElementForEvent(e.target);
      if (active !== paneRootRef.current) return;
      const selection = document.getSelection();
      if (!selection) return;
      const range = document.createRange();
      range.selectNodeContents(container);
      selection.removeAllRanges();
      selection.addRange(range);
      e.preventDefault();
    };
    // Capture, for the same reason the find shortcut uses it: to be ahead of
    // any window-level handler that would otherwise claim the key first.
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, [viewMode, tabVisible]);

  const jsonCopyRef = React.useRef(handleJsonCopy);
  useEffect(() => {
    jsonCopyRef.current = handleJsonCopy;
  });
  useEffect(() => {
    if (viewMode !== 'json' || !tabVisible) return;
    const onCopy = (e: ClipboardEvent) => jsonCopyRef.current(e);
    document.addEventListener('copy', onCopy);
    // Nothing to unwind: ownership is the pane registry's, and a pane
    // unregisters itself there when it goes.
    return () => document.removeEventListener('copy', onCopy);
  }, [viewMode, tabVisible]);

  const toggleFold = (id: number) => {
    setCollapsedFolds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  // ── Tree-table view (Key | Value | Type) ──────────────────────────────────
  // The Type column. BSON instances are labelled from bsonDisplay's ordered
  // table — the same table that decides the value's constructor call — so the
  // two columns of one row cannot contradict each other. The rest is
  // JavaScript-level and belongs here.
  const bsonTypeLabel = (v: any): string => {
    if (v === null) return 'Null';
    const bson = bsonInstanceTypeLabel(v);
    if (bson) return bson;
    if (Array.isArray(v)) return 'Array';
    if (typeof v === 'object') return 'Object';
    if (typeof v === 'boolean') return 'Boolean';
    if (typeof v === 'number') return Number.isInteger(v) ? 'Int32' : 'Double';
    if (typeof v === 'string') return 'String';
    return 'Mixed';
  };

  const { treeRows, treeDefaultCollapsed } = useMemo(() => {
    const rows: TreeRow[] = [];
    const defaultCollapsed = new Set<number>();
    let foldCounter = 0;

    const walk = (
      value: any,
      keyName: string,
      path: string[],
      depth: number,
      ancestors: number[],
      docIndex: number,
      isDocRoot: boolean,
      rawDoc?: Record<string, any>,
      underArray = false,
      queryPath: string | null = '',
      isArrayElement = false
    ) => {
      const isArr = Array.isArray(value);
      const isObj = value !== null && typeof value === 'object' && !isBsonObject(value) && !isArr;

      if (!isObj && !isArr) {
        rows.push({
          num: rows.length + 1,
          depth,
          keyName,
          path,
          queryPath: queryPath || undefined,
          kind: 'scalar',
          value,
          childCount: 0,
          type: bsonTypeLabel(value),
          ancestors,
          docIndex,
          underArray,
        });
        return;
      }

      const entries: [string, any][] = isArr
        ? (value as any[]).map((v, i) => [String(i), v])
        : Object.keys(value).map((k) => [k, value[k]]);
      const foldId = foldCounter++;
      // Default: keep documents + their top-level fields open, collapse deeper nesting.
      if (depth >= 2) defaultCollapsed.add(foldId);

      rows.push({
        num: rows.length + 1,
        depth,
        keyName,
        path,
        queryPath: queryPath || undefined,
        kind: isArr ? 'array' : 'object',
        childCount: entries.length,
        type: isArr ? 'Array' : 'Object',
        ancestors,
        docIndex,
        foldId,
        isDocRoot,
        doc: rawDoc,
        // A sub-document or array that is itself an array element has no name
        // of its own to rename, add beside or remove.
        underArray,
      });

      const childAncestors = [...ancestors, foldId];
      entries.forEach(([k, v]) => walk(v, k, [...path, k], depth + 1, childAncestors, docIndex, false, undefined, underArray || isArr, childQueryPath(queryPath, k, isArr, isArrayElement), isArr));
    };

    parsedDocs.forEach((doc, di) => {
      walk(doc, String(di + 1), [], 0, [], di, true, documents[di]);
    });
    return { treeRows: rows, treeDefaultCollapsed: defaultCollapsed };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [parsedDocs, documents]);

  // Apply the default collapse set when the result changes — by identity, not
  // by array: a re-run of the same query rebuilds the rows and the defaults,
  // but the tree the user has opened up is the same tree, so it stays (#344).
  const treeShapeRef = React.useRef<string | null>(null);
  useEffect(() => {
    if (treeShapeRef.current === resultShape) return;
    treeShapeRef.current = resultShape;
    setTreeCollapsed(new Set(treeDefaultCollapsed));
  }, [resultShape, treeDefaultCollapsed]);

  // The text of one tree row: all three columns, since all three are on screen.
  // Container rows show their child count, so that label is searchable too.
  const treeRowText = (row: TreeRow): string => {
    const value =
      row.kind === 'scalar'
        ? bsonValueText(row.value, bsonDisplayOptions)
        : row.kind === 'array'
          ? t('dataGrid.labels.elements', { count: row.childCount })
          : t('dataGrid.labels.fields', { count: row.childCount });
    return `${row.keyName} ${value} ${row.type}`;
  };

  // Flatten the active view into searchable cells. Built from the *full* row
  // lists, not the visible ones: every view is virtualized and folds can hide a
  // row, so a match must be findable before it is rendered.
  const findCells = useMemo<FindCell[]>(() => {
    if (!findOpen) return [];
    if (viewMode === 'json') {
      // Every line, brackets included: they are rendered, so they are findable.
      return jsonLines.map((line) => ({
        rowIndex: line.num,
        text: jsonLineText(line),
        ancestors: line.ancestors,
      }));
    }
    if (viewMode === 'tree') {
      return treeRows.map((row) => ({
        rowIndex: row.num,
        text: treeRowText(row),
        ancestors: row.ancestors,
      }));
    }
    if (viewMode === 'table') {
      // Each column header once, then the cell values. A field name shown only
      // in the header has to be findable, but adding it to every cell's text
      // would report a match per row for text that appears a single time — so it
      // is indexed as the one thing it is, ahead of the rows it labels.
      //
      // The tree view's "Key"/"Value"/"Type" headings are deliberately not
      // indexed: those are fixed chrome, whereas a table heading is a field name
      // from the documents themselves.
      // Rows in the order the table shows them, so a match's row is the row
      // on screen after a column sort.
      const headers: FindCell[] = tableColumns.map((col) => ({
        rowIndex: TABLE_HEADER_ROW_INDEX,
        columnKey: col,
        text: col,
      }));
      return headers.concat(
        rowOrder.flatMap((docIndex, index) =>
          tableColumns.map((col) => ({
            rowIndex: index,
            columnKey: col,
            text: tableValueText(cellValue(documents[docIndex], col), bsonDisplayOptions),
          }))
        )
      );
    }
    // Chart has no text to search.
    return [];
    // jsonLineText/treeRowText are recreated each render but read only the rows
    // and the translator, both of which are already dependencies.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [findOpen, viewMode, jsonLines, treeRows, documents, tableColumns, rowOrder, t, dateTimezone]);

  const findMatchList = useMemo(() => findMatches(findCells, findQuery), [findCells, findQuery]);

  // A new match list starts from its first match. Done during render, not in an
  // effect: an effect resets one render too late, and in that render the reveal
  // effect below would take the *old* index into the *new* list and expand the
  // folds around a match that is not the selected one. Nothing collapses those
  // again, so they stayed open for the rest of the session.
  //
  // This is React's documented "adjusting state when props change" pattern — the
  // render output is discarded and immediately retried, so no effect ever
  // observes the stale index. Editing the query is the common way in, but a view
  // switch or a new result set changes the list the same way.
  const [matchListOfActive, setMatchListOfActive] = useState(findMatchList);
  if (matchListOfActive !== findMatchList) {
    setMatchListOfActive(findMatchList);
    setActiveMatch(findMatchList.length > 0 ? 0 : -1);
  }

  const activeFindMatch = activeMatch >= 0 ? findMatchList[activeMatch] : undefined;

  // Open whatever folds hide the active match. The two views keep separate
  // collapse state, so each is updated on its own.
  useEffect(() => {
    if (!activeFindMatch || activeFindMatch.ancestors.length === 0) return;
    const reveal = (prev: Set<number>) => {
      if (!activeFindMatch.ancestors.some((a) => prev.has(a))) return prev;
      const next = new Set(prev);
      for (const ancestor of activeFindMatch.ancestors) next.delete(ancestor);
      return next;
    };
    if (viewMode === 'json') setCollapsedFolds(reveal);
    else if (viewMode === 'tree') setTreeCollapsed(reveal);
  }, [activeFindMatch, viewMode]);

  const visibleTreeRows = useMemo(
    () => treeRows.filter((r) => !r.ancestors.some((a) => treeCollapsed.has(a))),
    [treeRows, treeCollapsed]
  );

  const toggleTreeFold = (id: number) => {
    setTreeCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  // Render the Value cell for a tree-table row.
  const renderTreeValue = (row: TreeRow): React.ReactNode => {
    if (row.kind === 'scalar') return renderBsonValueNode(row.value);
    if (row.kind === 'array')
      return <span className="text-muted-foreground">{t('dataGrid.labels.elements', { count: row.childCount })}</span>;
    return <span className="text-muted-foreground">{t('dataGrid.labels.fields', { count: row.childCount })}</span>;
  };

  // Every document now carries at least a copy control, so the actions
  // area is always present; edit/delete remain gated on their handlers.
  const hasRowActions = true;
  const rowActions: RowActionsContext = {
    t,
    onCopy: (doc) => writeClipboard(documentCopyText(doc)),
    onEditDocument,
    onDeleteDocument,
    isReadOnly,
  };

  const startCellEdit = onEditField && !isReadOnly && !cellSaving ? setCellEdit : undefined;
  // Saves the open cell. A value written as it was loaded is not a change and
  // closes without a write. Throws to keep the editor open with the reason.
  const commitCellEdit = async (text: string) => {
    if (!cellEdit || !onEditField) return;
    const doc = documents[cellEdit.docIndex];
    if (text === docToShell(valueAtPath(doc, cellEdit.path))) {
      setCellEdit(null);
      return;
    }
    let value: unknown;
    try {
      if (!text.trim()) throw new Error('empty');
      value = parseShellJson(text);
    } catch {
      throw new Error(t('dataGrid.inlineEdit.invalidValue'));
    }
    const edited = structuredClone(doc);
    const parent = valueAtPath(edited, cellEdit.path.slice(0, -1));
    parent[cellEdit.path[cellEdit.path.length - 1]] = value;
    setCellSaving(true);
    try {
      await onEditField(doc, edited);
    } finally {
      setCellSaving(false);
    }
    setCellEdit(null);
  };
  const renderCellEditor = () =>
    cellEdit && (
      <InlineCellEditor
        initial={docToShell(valueAtPath(documents[cellEdit.docIndex], cellEdit.path))}
        hint={t('dataGrid.inlineEdit.hint')}
        onCommit={commitCellEdit}
        onCancel={() => setCellEdit(null)}
      />
    );

  // Rename, add and remove one field from the Tree view. Each is written like an
  // in-place value edit: the document as loaded and as edited go to onEditField,
  // whose field-level update_document sends only the changed paths ($set and
  // $unset in one updateOne by _id), so a rename is a $set of the new name and
  // an $unset of the old one.
  const dialogs = useDialogsOptional();
  const writeField = async (doc: Record<string, any>, edited: Record<string, any>) => {
    setCellSaving(true);
    try {
      await onEditField!(doc, edited);
    } catch {
      // The caller has already said why the write failed.
    } finally {
      setCellSaving(false);
    }
  };
  const fieldNameMessage = (name: string, siblings: Record<string, any>) => {
    const error = fieldNameError(name, siblings);
    return error ? t(`dataGrid.fieldOps.nameErrors.${error}`) : null;
  };
  const renameFieldAt = async (doc: Record<string, any>, path: string[]) => {
    const old = path[path.length - 1];
    const siblings = valueAtPath(doc, path.slice(0, -1));
    const name = await dialogs!.prompt({
      title: t('dataGrid.fieldOps.renameTitle', { field: path.join('.') }),
      defaultValue: old,
      confirmLabel: t('dataGrid.fieldOps.rename'),
      validate: (n) => (n === old ? null : fieldNameMessage(n, siblings)),
    });
    if (name === null || name === old) return;
    await writeField(doc, renameField(doc, path, name));
  };
  const removeFieldAt = async (doc: Record<string, any>, path: string[]) => {
    const ok = await dialogs!.confirm({
      title: t('dataGrid.fieldOps.removeTitle'),
      message: t('dataGrid.fieldOps.removeMessage', { field: path.join('.') }),
      confirmLabel: t('dataGrid.fieldOps.remove'),
      destructive: true,
    });
    if (ok) await writeField(doc, removeField(doc, path));
  };
  const addFieldAt = async (doc: Record<string, any>, parentPath: string[]) => {
    const siblings = valueAtPath(doc, parentPath);
    const name = await dialogs!.prompt({
      title: t('dataGrid.fieldOps.addTitle'),
      message: parentPath.length ? t('dataGrid.fieldOps.addIn', { field: parentPath.join('.') }) : undefined,
      confirmLabel: t('dataGrid.fieldOps.next'),
      validate: (n) => fieldNameMessage(n, siblings),
    });
    if (name === null) return;
    const type = (await dialogs!.choose({
      title: t('dataGrid.fieldOps.typeTitle', { field: name }),
      choices: FIELD_TYPES.map((value) => ({ value, label: t(`dataGrid.fieldOps.types.${value}`) })),
    })) as FieldType | null;
    if (!type) return;
    let text: string | null = '';
    if (!VALUELESS_TYPES.includes(type)) {
      const typeLabel = t(`dataGrid.fieldOps.types.${type}`);
      text = await dialogs!.prompt({
        title: t('dataGrid.fieldOps.valueTitle', { field: name, type: typeLabel }),
        placeholder: FIELD_VALUE_EXAMPLES[type],
        // A string is stored as typed; spaces at either end can be part of it.
        keepWhitespace: type === 'string',
        confirmLabel: t('dataGrid.fieldOps.add'),
        validate: (v) => {
          try {
            fieldValue(type, v);
            return null;
          } catch {
            return t('dataGrid.fieldOps.invalidValue', { type: typeLabel });
          }
        },
      });
      if (text === null) return;
    }
    await writeField(doc, addField(doc, parentPath, name, fieldValue(type, text)));
  };
  // What a tree row offers. Nothing inside an array, which the backend writes
  // whole; no rename or remove of a document or its immutable _id.
  const fieldOps = (row: TreeRow) => {
    if (!onEditField || !dialogs || row.underArray) return null;
    const doc = documents[row.docIndex];
    const named = !row.isDocRoot && isEditablePath(row.path);
    const parentPath = row.kind === 'object' ? row.path : row.path.slice(0, -1);
    return {
      rename: named ? () => void renameFieldAt(doc, row.path) : undefined,
      remove: named ? () => void removeFieldAt(doc, row.path) : undefined,
      add: parentPath[0] !== '_id' ? () => void addFieldAt(doc, parentPath) : undefined,
    };
  };
  const onTreeFieldKey = (e: React.KeyboardEvent, row: TreeRow) => {
    const ops = isReadOnly || cellSaving ? null : fieldOps(row);
    const op = e.key === 'F2' && e.shiftKey ? ops?.rename
      : (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k' ? ops?.add
      : e.key === 'Delete' ? ops?.remove
      : undefined;
    if (!op) return;
    // Ctrl+K is also the command palette, which must not open over the dialog.
    e.preventDefault();
    e.stopPropagation();
    op();
  };

  // Bring the matched column into view as well as the matched row. The table
  // scrolls in both directions once resized columns overflow, so a vertical jump
  // alone can leave the highlighted cell off the side of the viewport while the
  // counter says it is active.
  // The virtualized List is the one box that scrolls, both ways.
  const scrollTableColumnIntoView = React.useCallback(
    (columnKey: string) => {
      const scroller = tableListRef.current?.element;
      if (!scroller) return;

      const columnIndex = tableColumns.indexOf(columnKey);
      if (columnIndex < 0) return;
      // The row-number gutter is `w-12`, ahead of the first column.
      const left =
        TABLE_ROW_NUMBER_WIDTH_PX +
        tableColumns.slice(0, columnIndex).reduce((sum, col) => sum + colWidth(col), 0);
      const right = left + colWidth(columnKey);

      // Only move when the cell is actually outside the visible band, so
      // stepping between matches in already-visible columns doesn't jiggle.
      if (left < scroller.scrollLeft) scroller.scrollLeft = left;
      else if (right > scroller.scrollLeft + scroller.clientWidth) {
        scroller.scrollLeft = right - scroller.clientWidth;
      }
    },
    [tableColumns, colWidths]
  );

  // Scroll after the visible lists recompute, so revealing a fold and jumping to
  // the row happen in the right order. `scrollToRow` throws on an out-of-range
  // index, so the row is looked up rather than assumed present.
  useEffect(() => {
    if (!activeFindMatch) return;
    if (viewMode === 'table') {
      if (
        activeFindMatch.rowIndex >= 0 &&
        activeFindMatch.rowIndex < documents.length
      ) {
        tableListRef.current?.scrollToRow({ index: activeFindMatch.rowIndex, align: 'smart' });
      }
      if (activeFindMatch.columnKey) scrollTableColumnIntoView(activeFindMatch.columnKey);
      return;
    }
    const rows = viewMode === 'json' ? visibleJsonLines : viewMode === 'tree' ? visibleTreeRows : [];
    const index = rows.findIndex((row) => row.num === activeFindMatch.rowIndex);
    if (index < 0) return;
    const list = viewMode === 'json' ? jsonListRef : treeListRef;
    list.current?.scrollToRow({ index, align: 'smart' });
  }, [
    activeFindMatch,
    viewMode,
    visibleJsonLines,
    visibleTreeRows,
    documents.length,
    scrollTableColumnIntoView,
  ]);

  // Row-level highlighting: every view renders its values through its own
  // coloured spans, so marking the containing row or cell keeps one mechanism
  // across all three instead of threading a text range through each renderer.
  const findMatchedRows = useMemo(
    () => new Set(findMatchList.filter((m) => !m.columnKey).map((m) => m.rowIndex)),
    [findMatchList]
  );
  const findMatchedCells = useMemo(
    () =>
      new Set(
        findMatchList.filter((m) => m.columnKey).map((m) => `${m.rowIndex}:${m.columnKey}`)
      ),
    [findMatchList]
  );
  const findHighlightClass = (rowId: number, columnKey?: string): string | undefined => {
    if (!findOpen || findQuery.trim() === '') return undefined;
    const matched = columnKey
      ? findMatchedCells.has(`${rowId}:${columnKey}`)
      : findMatchedRows.has(rowId);
    if (!matched) return undefined;
    return isMatchAt(activeFindMatch, rowId, columnKey)
      ? 'bg-warning/40 ring-1 ring-inset ring-warning'
      : 'bg-warning/15';
  };

  // Row height depends on viewMode and density
  const getRowHeight = () => {
    if (viewMode === 'json') {
      if (density === 'roomy') return getScaledRowHeight(24, density);
      if (density === 'compact') return getScaledRowHeight(17, density);
      return getScaledRowHeight(20, density);
    }
    if (viewMode === 'tree') {
      if (density === 'roomy') return getScaledRowHeight(28, density);
      if (density === 'compact') return getScaledRowHeight(20, density);
      return getScaledRowHeight(24, density);
    }
    if (density === 'roomy') return getScaledRowHeight(32, density);
    if (density === 'compact') return getScaledRowHeight(20, density);
    return getScaledRowHeight(24, density);
  };

  return (
    <>
      {/* The accessible announcement of a run in flight, kept OUTSIDE the inert
          root below. `inert` removes its whole subtree from the accessibility
          tree, so a live region rendered inside it would be silent to a screen
          reader (#344 review). */}
      {loading && (
        <div role="status" className="sr-only">
          {t('documents:dataGrid.labels.streamingDocuments')}
        </div>
      )}
    <div
      ref={paneRootRef}
      className="relative flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-background"
      aria-busy={loading || undefined}
      // Everything under it — row actions, paging, the write buttons — is
      // unreachable while a run is in flight, by pointer and by keyboard alike.
      // The overlay below is decorative (aria-hidden); its accessible
      // counterpart is the live region above, outside this inert subtree.
      inert={loading || undefined}
    >
      {/* A run in flight. Over the previous results, not in their place: the
          grid stays mounted, so nothing it holds is lost, and the last result
          stays readable until the next one lands (#344). */}
      {loading && (
        <div
          aria-hidden
          data-testid="results-loading"
          className="absolute inset-0 z-50 flex items-center justify-center bg-background/60 text-muted-foreground"
        >
          <div className="flex select-none flex-col items-center gap-2">
            <div className="h-5 w-5 animate-spin rounded-full border-b-2 border-primary" />
            <span className="text-xs">{t('documents:dataGrid.labels.streamingDocuments')}</span>
          </div>
        </div>
      )}
      {/* Control Bar — omitted for a chromeless render, where none of these
          controls have anything to act on. */}
      {!chromeless && (
      <div
        className="relative z-30 flex h-9 select-none items-center justify-between overflow-visible border-b border-border bg-sidebar px-3"
      >

        <div className="flex items-center gap-0.5 rounded-lg bg-muted/50 p-0.5">
          <button
            onClick={() => setActiveTab('results')}
            className={cn(
              'rounded-md px-2.5 py-1 text-xs font-medium transition-all',
              activeTab === 'results' ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'
            )}
          >
            {t('dataGrid.tabs.results')}
          </button>
          <button
            disabled={blockedCommands?.includes('explain_mql_query')}
            onClick={() => {
              setActiveTab('explain');
              if (docViewerContext && !docViewerContext.explainLoading) {
                docViewerContext.handleExplain();
              }
            }}
            className={cn(
              'rounded-md px-2.5 py-1 text-xs font-medium transition-all',
              activeTab === 'explain' ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'
            )}
            data-testid="explain-plan-tab"
          >
            {t('dataGrid.tabs.explainPlan')}
          </button>
          {queryCode && (
            <button
              onClick={() => setActiveTab('query')}
              className={cn(
                'rounded-md px-2.5 py-1 text-xs font-medium transition-all',
                activeTab === 'query' ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'
              )}
              data-testid="query-code-tab"
            >
              {t('dataGrid.tabs.queryCode')}
            </button>
          )}
        </div>

        {/* Right Side Controls */}
        <div className="flex items-center gap-2">
          {activeTab === 'results' && onInsertDocument && (
            <Button
              variant="outline"
              size="sm"
              onClick={onInsertDocument}
              disabled={isReadOnly}
              className="h-7 gap-1.5 text-[11px]"
              title={isReadOnly ? t('dataGrid.tooltips.readOnly') : t('dataGrid.tooltips.insert')}
              data-testid="insert-doc-btn"
            >
              <Plus size={12} />
              {t('dataGrid.actions.insert')}
            </Button>
          )}
          {activeTab === 'results' && onAnalyzeSchema && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={onAnalyzeSchema}
              className="h-7 gap-1.5 text-[11px]"
              title={t('dataGrid.tooltips.analyzeSchema')}
              data-testid="analyze-schema-btn"
            >
              <Table2 size={12} />
              {t('dataGrid.actions.schema')}
            </Button>
          )}
          {activeTab === 'results' && (onUpdateMany || onDeleteMany) && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={isReadOnly}
                  className="h-7 gap-1.5 text-[11px]"
                  title={isReadOnly ? t('dataGrid.tooltips.readOnly') : undefined}
                  data-testid="bulk-write-menu-btn"
                >
                  <Edit size={12} />
                  {t('dataGrid.actions.updateOrDelete')}
                  <ChevronDown size={11} />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start">
                {onUpdateMany && (
                  <DropdownMenuItem onSelect={onUpdateMany} data-testid="update-many-btn">
                    <Edit />
                    {t('dataGrid.actions.updateMany')}
                  </DropdownMenuItem>
                )}
                {onDeleteMany && (
                  <DropdownMenuItem
                    onSelect={onDeleteMany}
                    className="text-destructive focus:text-destructive"
                    data-testid="delete-many-btn"
                  >
                    <Trash2 />
                    {t('dataGrid.actions.deleteMany')}
                  </DropdownMenuItem>
                )}
              </DropdownMenuContent>
            </DropdownMenu>
          )}
          {activeTab === 'results' ? (
            <>
            <button
              type="button"
              onClick={toggleDateTimezone}
              className="rounded-md border border-border bg-background px-2 py-1 text-[11px] font-medium text-muted-foreground hover:text-foreground"
              title={t('dataGrid.tooltips.dateTimezone')}
              data-testid="date-timezone-toggle"
            >
              {dateTimezone === 'utc' ? t('dataGrid.labels.utc') : t('dataGrid.labels.local')}
            </button>
            {viewMode === 'json' && (
              <label className="flex items-center gap-2 text-[11px] text-muted-foreground" title={t('dataGrid.labels.plainJsonWarning')}>
                <input type="checkbox" aria-label={t('dataGrid.labels.plainJson')} checked={plainJson} onChange={e => setPlainJson(e.target.checked)} />
                {t('dataGrid.labels.plainJson')}
                {plainJson && <AlertTriangle size={12} role="img" aria-label={t('dataGrid.labels.plainJsonWarning')} />}
              </label>
            )}
            {viewMode === 'table' && (
              <label className="flex items-center gap-2 text-[11px] text-muted-foreground" title={t('dataGrid.labels.embeddedFieldsHint')}>
                <input type="checkbox" aria-label={t('dataGrid.labels.embeddedFields')} checked={embeddedFields} onChange={e => setEmbeddedFields(e.target.checked)} />
                {t('dataGrid.labels.embeddedFields')}
              </label>
            )}
            <div className="flex items-center rounded-md border border-border bg-background p-0.5">
              <button
                role="button"
                aria-label={t('dataGrid.viewModes.table')}
                onClick={() => setViewMode('table')}
                className={cn(
                  'flex cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-[11px] font-medium transition-all',
                  viewMode === 'table' ? 'bg-accent text-primary' : 'text-muted-foreground hover:text-foreground'
                )}
              >
                <Table size={12} />
                <span>{t('dataGrid.viewModes.table')}</span>
              </button>

              <button
                role="button"
                aria-label={t('dataGrid.viewModes.tree')}
                onClick={() => setViewMode('tree')}
                className={cn(
                  'flex cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-[11px] font-medium transition-all',
                  viewMode === 'tree' ? 'bg-accent text-primary' : 'text-muted-foreground hover:text-foreground'
                )}
              >
                <ChevronRight size={12} />
                <span>{t('dataGrid.viewModes.tree')}</span>
              </button>

              <button
                role="button"
                aria-label={t('dataGrid.viewModes.json')}
                onClick={() => setViewMode('json')}
                className={cn(
                  'flex cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-[11px] font-medium transition-all',
                  viewMode === 'json' ? 'bg-accent text-primary' : 'text-muted-foreground hover:text-foreground'
                )}
              >
                <Braces size={12} />
                <span>{t('dataGrid.viewModes.json')}</span>
              </button>

              <button
                role="button"
                aria-label={t('dataGrid.viewModes.chart')}
                onClick={() => setViewMode('chart')}
                className={cn(
                  'flex cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-[11px] font-medium transition-all',
                  viewMode === 'chart' ? 'bg-accent text-primary' : 'text-muted-foreground hover:text-foreground'
                )}
              >
                <BarChart3 size={12} />
                <span>{t('dataGrid.viewModes.chart')}</span>
              </button>

              <button
                role="button"
                aria-label={t('dataGrid.viewModes.map')}
                onClick={() => setViewMode('map')}
                disabled={!hasPlaces && viewMode !== 'map'}
                title={hasPlaces ? undefined : t('mapView.empty')}
                className={cn(
                  'flex cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-[11px] font-medium transition-all disabled:cursor-not-allowed disabled:opacity-50',
                  viewMode === 'map' ? 'bg-accent text-primary' : 'text-muted-foreground hover:text-foreground'
                )}
              >
                <MapPin size={12} />
                <span>{t('dataGrid.viewModes.map')}</span>
              </button>
            </div>
            </>
          ) : activeTab === 'explain' ? (
            explainResult && (
              <Button
                variant="outline"
                size="sm"
                onClick={handleCopy}
                className="h-7 gap-1.5 text-[11px] font-semibold"
                title={t('dataGrid.tooltips.copyExplainPlan')}
              >
                {copied ? <Check size={12} className="text-success" /> : <Copy size={12} />}
                <span>{copied ? t('dataGrid.actions.copied') : t('dataGrid.actions.copyPlan')}</span>
              </Button>
            )
          ) : (
            queryCode && (
              <>
                <select
                  value={codeLang}
                  onChange={(e) => setCodeLang(e.target.value as CodeLanguage)}
                  className="h-7 rounded-md border border-border bg-background px-2 text-[11px] text-foreground"
                  aria-label={t('dataGrid.tooltips.codeLanguage')}
                  data-testid="query-code-lang"
                >
                  {CODE_LANGUAGES.map((lang) => (
                    <option key={lang} value={lang}>{lang}</option>
                  ))}
                </select>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={handleCopyQueryCode}
                  className="h-7 gap-1.5 text-[11px] font-semibold"
                  title={t('dataGrid.tooltips.copyQueryCode')}
                  data-testid="copy-query-code-btn"
                >
                  {queryCopied ? <Check size={12} className="text-success" /> : <Copy size={12} />}
                  <span>{queryCopied ? t('dataGrid.actions.copied') : t('dataGrid.actions.copy')}</span>
                </Button>
              </>
            )
          )}
        </div>
      </div>
      )}

      {effectiveTab === 'results' ? (
        <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {findOpen && (
          <ResultsFindBar
            query={findQuery}
            onQueryChange={setFindQuery}
            matchCount={findMatchList.length}
            activeIndex={activeMatch}
            onNext={() => setActiveMatch((i) => stepMatch(findMatchList.length, i, 1))}
            onPrevious={() => setActiveMatch((i) => stepMatch(findMatchList.length, i, -1))}
            onClose={closeFind}
            focusToken={findFocusToken}
          />
        )}
        {!documents || documents.length === 0 ? (
          <div className="flex flex-1 flex-col items-center justify-center p-8 text-muted-foreground">
            <ListFilter size={24} className="mb-2 text-muted-foreground" />
            <div>{t('dataGrid.empty.noDocuments')}</div>
          </div>
        ) : viewMode === 'json' ? (
          <div
            ref={jsonViewRef}
            // A fresh drag starts fresh tracking. Primary button only: a
            // right-click opens a menu over an existing selection rather than
            // replacing it, so resetting there threw away the recorded range
            // just before the copy that needed it (#319 review).
            onMouseDown={(e) => {
              if (e.button === 0) jsonSelectionRef.current = { anchor: null, focus: null };
            }}
            className="flex min-h-0 min-w-0 flex-1 flex-col bg-background font-mono text-xs leading-relaxed"
            data-testid="json-view"
          >
            <div
              ref={jsonScrollRef}
              data-testid="json-scroll"
              className="min-h-0 flex-1 min-w-0 overflow-auto"
            >
              <List<JsonRowExtra>
                rowCount={visibleJsonLines.length}
                listRef={jsonListRef}
                rowHeight={getRowHeight()}
                rowComponent={JsonRow}
                rowProps={{
                  lines: visibleJsonLines,
                  collapsedFolds,
                  findHighlightClass,
                  toggleFold,
                  documents,
                  openCtxMenu,
                  renderContent: renderJsonLineContent,
                  hasRowActions,
                  rowActions,
                  t,
                }}
                style={{ height: '100%', width: `${jsonMaxWidthPx}px`, minWidth: '100%' }}
              />
            </div>
          </div>
        ) : viewMode === 'tree' ? (
          <div
            className="flex min-h-0 min-w-0 flex-1 flex-col bg-background font-mono text-[11.5px]"
            data-testid="tree-view"
            style={{ '--treetable-keyw': `${treeKeyWidth}px` } as React.CSSProperties}
          >
            <div className="flex h-6 shrink-0 select-none items-center border-b border-border bg-sidebar text-[10px] font-bold uppercase tracking-wider text-muted-foreground">
              <div className="relative border-r border-border" style={{ width: treeKeyWidth, paddingLeft: 6 }}>
                {t('dataGrid.labels.key')}
                {renderColResizer('key', treeKeyWidth, setTreeKeyWidth, 140)}
              </div>
              <div className="flex-1 border-r border-border px-3">{t('dataGrid.labels.value')}</div>
              <div className="w-28 shrink-0 px-3">{t('dataGrid.labels.type')}</div>
            </div>
            <div className="min-h-0 flex-1 min-w-0 overflow-hidden">
              <List<TreeRowExtra>
                rowCount={visibleTreeRows.length}
                listRef={treeListRef}
                rowHeight={getRowHeight()}
                rowComponent={TreeRowComponent}
                rowProps={{
                  rows: visibleTreeRows,
                  collapsedFolds: treeCollapsed,
                  findHighlightClass,
                  toggleFold: toggleTreeFold,
                  documents,
                  openCtxMenu,
                  keyWidth: treeKeyWidth,
                  renderValue: renderTreeValue,
                  cellEdit,
                  startCellEdit,
                  renderCellEditor,
                  hasRowActions,
                  rowActions,
                  t,
                  onFieldKey: onEditField && dialogs ? onTreeFieldKey : undefined,
                }}
                style={{ height: '100%', width: '100%' }}
              />
            </div>
          </div>
        ) : viewMode === 'chart' ? (
          <ChartView documents={parsedDocs} columns={columns} density={density} />
        ) : viewMode === 'map' ? (
          // A save needs the document as it was returned, with its `$oid` and the like.
          <MapView documents={parsedDocs} onEditDocument={isReadOnly || !onEditDocument ? undefined : (index) => onEditDocument(documents[index])} />
        ) : (
          <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
            {viewMode === 'table' && (
              /* Table Headers */
              <div
                ref={tableHeaderRef}
                data-testid="table-header"
                role="row"
                // overflow-hidden makes this a scroll container so its scrollLeft
                // can be driven by the body; scrollbar-gutter keeps its usable
                // width equal to the body's, so the two stay aligned at the far
                // right too (where the body's vertical scrollbar eats space).
                className="flex h-6 shrink-0 select-none items-center overflow-hidden border-b border-border bg-sidebar text-ui-2xs font-bold uppercase tracking-wider text-muted-foreground"
                style={{ scrollbarGutter: 'stable' }}
              >
                <div
                  className="flex items-center justify-center border-r border-border flex-shrink-0"
                  style={{ width: `${TABLE_ROW_NUMBER_WIDTH_PX}px` }}
                >
                  #
                </div>
                {tableColumns.map((col) => (
                  <div
                    key={col}
                    data-column={col}
                    role="columnheader"
                    aria-sort={sortDirectionOf(col) === 1 ? 'ascending' : sortDirectionOf(col) === -1 ? 'descending' : 'none'}
                    className={cn(
                      'px-3 border-r border-border flex items-center truncate relative',
                      findHighlightClass(TABLE_HEADER_ROW_INDEX, col)
                    )}
                    style={{ width: `${colWidth(col)}px`, flexShrink: 0 }}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      setHeaderMenu({ x: e.clientX, y: e.clientY, col });
                    }}
                  >
                    {/* A button rather than a click on the cell: a resize drag
                        that ends over the label then cannot read as a click. */}
                    <button
                      type="button"
                      className="flex min-w-0 cursor-pointer items-center gap-1 truncate uppercase hover:text-foreground"
                      title={t('dataGrid.tooltips.sortColumn')}
                      onClick={() => cycleSort(col)}
                    >
                      <span className="truncate">{col}</span>
                      {sortDirectionOf(col) === 1 && <ArrowUp size={10} className="shrink-0" aria-hidden />}
                      {sortDirectionOf(col) === -1 && <ArrowDown size={10} className="shrink-0" aria-hidden />}
                    </button>
                    {renderColResizer(col, colWidth(col), (w) => setColWidths((p) => ({ ...p, [col]: w })))}
                  </div>
                ))}
                {hasRowActions && (
                  <div className="px-2 flex items-center justify-center" style={{ width: '72px', flexShrink: 0 }}>
                    {t('dataGrid.labels.actions')}
                  </div>
                )}
              </div>
            )}

            {/* Virtualized list: the List itself is the one box that scrolls,
                both ways, so its vertical bar sits at the visible right edge.
                Its stable gutter matches the header's, keeping the two the
                same usable width. */}
            <div
              ref={attachTableBody}
              data-testid="table-body-scroll"
              className="min-h-0 flex-1 min-w-0 overflow-hidden"
            >
              <List<TableRowExtra>
                rowCount={documents.length}
                listRef={tableListRef}
                rowHeight={getRowHeight()}
                rowComponent={TableRow}
                rowProps={{
                  documents,
                  rowOrder,
                  columns: tableColumns,
                  colWidth,
                  findHighlightClass,
                  openCtxMenu,
                  renderCell: renderColoredCell,
                  cellValue,
                  cellPath: (col) => columnPaths.get(col) ?? [col],
                  cellEdit,
                  startCellEdit,
                  renderCellEditor,
                  hasRowActions,
                  rowActions,
                  rowWidthPx: tableColumns.reduce((s, c) => s + colWidth(c), 0) + TABLE_ROW_NUMBER_WIDTH_PX + (hasRowActions ? 72 : 0),
                }}
                style={{ height: '100%', width: '100%', overflowX: 'auto', scrollbarGutter: 'stable' }}
              />
            </div>
          </div>
        )}
        </div>
      ) : activeTab === 'explain' ? (
        /* Explain Plan Workspace */
        <div className="flex-1 flex flex-col min-w-0 min-h-0 overflow-hidden" data-testid="explain-panel">
          {docViewerContext?.explainLoading ? (
            <div className="flex flex-1 flex-col items-center justify-center bg-background p-6 text-muted-foreground select-none" data-testid="explain-loading">
              <div className="flex flex-col items-center gap-2 select-none">
                <div className="h-5 w-5 animate-spin rounded-full border-b-2 border-primary"></div>
                <span className="text-xs">{t('dataGrid.labels.generatingQueryPlan')}</span>
              </div>
            </div>
          ) : explainResult ? (
            <>
              <div className="flex h-8 shrink-0 select-none items-center justify-between border-b border-border bg-sidebar px-3">
                <div className="flex items-center gap-2">
                  <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-success"></span>
                  <span className="text-[10px] font-bold uppercase tracking-wider text-muted-foreground">{t('dataGrid.labels.queryPlanGenerated')}</span>
                </div>

                <div className="flex items-center rounded-md border border-border bg-background p-0.5">
                  <button
                    onClick={() => setExplainView('visual')}
                    className={cn(
                      'flex cursor-pointer items-center gap-1.5 rounded px-2 py-0.5 text-[10px] font-semibold transition-all',
                      explainView === 'visual' ? 'bg-accent text-primary' : 'text-muted-foreground hover:text-foreground'
                    )}
                  >
                    <Table size={11} />
                    <span>{t('dataGrid.viewModes.visualTree')}</span>
                  </button>

                  <button
                    onClick={() => setExplainView('json')}
                    className={cn(
                      'flex cursor-pointer items-center gap-1.5 rounded px-2 py-0.5 text-[10px] font-semibold transition-all',
                      explainView === 'json' ? 'bg-accent text-primary' : 'text-muted-foreground hover:text-foreground'
                    )}
                  >
                    <Braces size={11} />
                    <span>{t('dataGrid.viewModes.rawJson')}</span>
                  </button>
                </div>
              </div>

              {indexSuggestion && (
                <div
                  className="mx-3 mt-3 flex shrink-0 items-start gap-2.5 rounded-lg border border-warning/30 bg-warning/10 px-3 py-2.5"
                  data-testid="index-suggestion-banner"
                >
                  <Lightbulb size={16} className="mt-0.5 shrink-0 text-warning" />
                  <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                    <p className="text-xs leading-relaxed text-foreground">{indexSuggestion.reason}</p>
                    <code className="w-fit rounded bg-background/60 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">
                      {JSON.stringify(indexSuggestion.keys)}
                    </code>
                  </div>
                  <Button
                    size="sm"
                    className="h-7 shrink-0 gap-1.5 text-[11px] font-semibold"
                    onClick={() => onCreateSuggestedIndex?.(indexSuggestion)}
                    disabled={isReadOnly}
                    title={isReadOnly ? t('dataGrid.tooltips.readOnly') : undefined}
                    data-testid="create-suggested-index-btn"
                  >
                    {t('dataGrid.actions.createIndex')}
                  </Button>
                </div>
              )}

              {explainView === 'visual' ? (
                <div
                  className="flex flex-1 flex-col items-center gap-5 overflow-auto bg-background px-8 py-6"
                  style={{
                    backgroundImage: 'radial-gradient(hsl(var(--border)) 1.2px, transparent 0)',
                    backgroundSize: '16px 16px',
                  }}
                >
                  <div className="flex w-full max-w-[640px] flex-col items-center">
                    <RenderTreeNode node={getExplainTree(explainResult, t)} />
                  </div>
                </div>
              ) : (
                <div className="flex-1 overflow-auto bg-background p-4 select-text">
                  <pre className="whitespace-pre-wrap font-mono text-[11px] leading-relaxed text-syntax-key select-text">
                    {explainResult}
                  </pre>
                </div>
              )}
            </>
          ) : (
            <div className="flex flex-1 flex-col items-center justify-center bg-background p-6 text-muted-foreground select-none">
              <span className="mb-2 text-xs italic text-muted-foreground">{t('dataGrid.empty.noExplainPlan')}</span>
              <span className="max-w-sm text-center text-[11px] leading-relaxed text-muted-foreground">
                <Trans i18nKey="dataGrid.empty.explainHint" t={t}>
                  To generate one, open the <strong>Run</strong> dropdown split menu in the query editor toolbar and select <strong>Run Explain</strong>.
                </Trans>
              </span>
            </div>
          )}
        </div>
      ) : (
        /* Query Code Workspace */
        <div className="flex-1 flex flex-col min-w-0 min-h-0 overflow-hidden" data-testid="query-code-panel">
          {queryCode ? (
            <div className="min-h-0 flex-1 bg-background">
              <Editor
                height="100%"
                language={CODE_LANGUAGE_MONACO_IDS[codeLang]}
                value={queryCode}
                theme={monacoTheme}
                wrapperProps={{ 'data-testid': 'query-code-content' }}
                options={{
                  readOnly: true,
                  domReadOnly: true,
                  minimap: { enabled: false },
                  lineNumbers: 'on',
                  lineNumbersMinChars: 3,
                  scrollBeyondLastLine: false,
                  wordWrap: 'on',
                  fontSize: monacoFontSize,
                  fontFamily: 'JetBrains Mono, SF Mono, Consolas, monospace',
                  renderLineHighlight: 'none',
                  automaticLayout: true,
                  contextmenu: false,
                  padding: { top: 10 },
                }}
              />
            </div>
          ) : (
            <div className="flex flex-1 flex-col items-center justify-center bg-background p-6 text-muted-foreground select-none">
              <span className="text-xs italic text-muted-foreground">{t('dataGrid.empty.noQueryRun')}</span>
            </div>
          )}
        </div>
      )}
      {onPageChange && onPageSizeChange && typeof limit === 'number' && (() => {
        const lim = limit || 50;
        const sk = skip || 0;
        const page = Math.floor(sk / lim) + 1;
        const totalPages = typeof totalCount === 'number' ? Math.max(1, Math.ceil(totalCount / lim)) : undefined;
        const from = documents.length === 0 ? 0 : sk + 1;
        const to = sk + documents.length;
        const prevDisabled = page <= 1;
        const nextDisabled = totalPages !== undefined ? page >= totalPages : documents.length < lim;
        return (
          <div className="flex shrink-0 select-none items-center justify-between border-t border-border bg-sidebar px-3 py-1.5 text-[11px] text-muted-foreground" data-testid="pager">
            <div className="flex items-center gap-3">
              <span>
                {documents.length
                  ? t('dataGrid.labels.showingRange', { from, to })
                  : t('dataGrid.labels.showingEmpty', { from })}
              </span>
              <span className="font-semibold text-foreground" data-testid="pager-page">
                {totalPages !== undefined
                  ? t('dataGrid.labels.pageOf', { page, totalPages })
                  : t('dataGrid.labels.page', { page })}
              </span>
              <span data-testid="pager-total">
                {countLoading
                  ? '…'
                  : typeof totalCount === 'number'
                    ? estimated
                      ? t('dataGrid.labels.docsCountEstimated', { count: totalCount })
                      : t('dataGrid.labels.docsCountExact', { count: totalCount })
                    : '…'}
              </span>
            </div>
            <div className="flex items-center gap-1.5">
              <select
                data-testid="pager-size"
                value={lim}
                onChange={(e) => onPageSizeChange(Number(e.target.value))}
                className="h-7 rounded-md border border-border bg-background px-2 text-[11px] text-foreground"
              >
                {PAGE_SIZE_OPTIONS.map((s) => (
                  <option key={s} value={s}>{t('dataGrid.labels.perPageOption', { size: s })}</option>
                ))}
              </select>
              <Button type="button" variant="outline" size="sm" className="h-7 px-2 text-[11px]" data-testid="pager-prev" disabled={prevDisabled} onClick={() => onPageChange(Math.max(0, sk - lim))}>
                &lsaquo; {t('dataGrid.actions.prev')}
              </Button>
              <Button type="button" variant="outline" size="sm" className="h-7 px-2 text-[11px]" data-testid="pager-next" disabled={nextDisabled} onClick={() => onPageChange(sk + lim)}>
                {t('dataGrid.actions.next')} &rsaquo;
              </Button>
            </div>
          </div>
        );
      })()}
      {diffPair && (
        <DocumentDiffModal
          isOpen
          left={diffPair.a}
          right={diffPair.b}
          onClose={() => setDiffPair(null)}
        />
      )}
      {headerMenu && (
        <ContextMenu
          x={headerMenu.x}
          y={headerMenu.y}
          items={buildHeaderMenuItems(headerMenu.col)}
          onClose={() => setHeaderMenu(null)}
        />
      )}
      {ctxMenu && (
        <ContextMenu
          x={ctxMenu.x}
          y={ctxMenu.y}
          items={buildCtxItems(ctxMenu)}
          onClose={() => setCtxMenu(null)}
        />
      )}
    </div>
    </>
  );
};
